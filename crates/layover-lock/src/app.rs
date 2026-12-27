//! The lock itself: one lock surface per output for as long as the session
//! is locked, the keyboard, and the password check on a thread of its own.
//!
//! Wayland callbacks only note what happened. [`App::act`] does the work
//! between them, where the event loop's own locks are free.

use crate::draw::{self, BufferSize, Detail, View};
use crate::notify::Notifier;
use crate::pam::{self, Login, PamEvent, Verdict};
use crate::prompt::{self, Key, Prompt};
use crate::say;
use anyhow::{Context, Result, anyhow, ensure};
use layover_core::paths;
use layover_core::session_lock::{self, LockFile};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop,
            channel::{self, Event as ChannelEvent},
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
        SessionLockSurfaceConfigure,
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::fs::File;
use std::io::Write;
use std::os::fd::FromRawFd;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};
use zeroize::Zeroize;

/// How long a locker that is starting or ending may hold the lock file
/// before this one gives way to it anyway.
const FILE_WAIT: Duration = Duration::from_secs(3);
/// An output that hasn't asked for another frame in this long is drawn on
/// again anyway: one that is off asks for none, and must not miss the last.
const FRAME_WAIT: Duration = Duration::from_millis(250);
/// The longest the loop sleeps. The clock is looked at this often, since a
/// suspended machine's timers stand still.
const NAP: Duration = Duration::from_secs(5);

/// The pipe the daemon waits on for the word that the session is locked.
struct StatusPipe(Option<File>);

impl StatusPipe {
    /// Takes the descriptor the environment names. Call it before any
    /// thread starts, and once.
    fn from_env() -> StatusPipe {
        let fd = std::env::var(session_lock::STATUS_FD)
            .ok()
            .and_then(|v| session_lock::parse_status_fd(&v));
        // SAFETY: no other thread runs yet.
        unsafe { std::env::remove_var(session_lock::STATUS_FD) };
        let Some(fd) = fd else { return StatusPipe(None) };
        // A descriptor nobody opened is not ours to close, and what PAM
        // runs must not keep this one open.
        // SAFETY: fcntl on a number; one that isn't open fails.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return StatusPipe(None);
        }
        // SAFETY: it is open, and was handed to this process to own.
        StatusPipe(Some(unsafe { File::from_raw_fd(fd) }))
    }

    /// Say the session is locked, and close it.
    fn ready(&mut self) {
        if let Some(mut f) = self.0.take()
            && let Err(e) = f.write_all(session_lock::READY.as_bytes())
        {
            say(&format!("telling the daemon it locked: {e}"));
        }
    }
}

/// Keep the password out of core dumps and other programs' reach, and the
/// lock alive when the terminal it was started from closes.
fn harden() {
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: plain calls with constants and one struct of our own.
    unsafe {
        if libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) != 0 {
            say("could not turn core dumps off");
        }
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        // A warning about a font must not end the lock.
        std::env::remove_var("G_DEBUG");
    }
}

enum Turn {
    /// This locker's, with the file held, or without where it can't be had:
    /// locking matters more than the file.
    Ours(Option<LockFile>),
    /// Another `layover-lock` already locks the session.
    Theirs,
}

/// Take the lock file, or find who has it. It may be held for a moment by a
/// probe, or by a locker that is just ending: that one doesn't lock the
/// session, so this one waits its turn.
fn take_turn() -> Turn {
    let path = paths::lock_file();
    let by = Instant::now() + FILE_WAIT;
    loop {
        match LockFile::take(&path) {
            Ok(Some(file)) => return Turn::Ours(Some(file)),
            Ok(None) => {}
            Err(e) => {
                say(&format!("{}: {e}; locking without it", path.display()));
                return Turn::Ours(None);
            }
        }
        match session_lock::running_holder(&path) {
            Some(h) if h.locked => return Turn::Theirs,
            Some(_) if Instant::now() >= by => return Turn::Theirs,
            None if Instant::now() >= by => {
                say(&format!("{} is held by something else; locking without it", path.display()));
                return Turn::Ours(None);
            }
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

struct Out {
    output: wl_output::WlOutput,
    surface: SessionLockSurface,
    /// Logical pixels, once the compositor said.
    size: Option<(u32, u32)>,
    /// The scale the compositor asked for on this surface, once it did.
    scale: Option<u32>,
    dirty: bool,
    /// When the frame the compositor hasn't answered yet was sent.
    waiting: Option<Instant>,
}

struct App {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    conn: Connection,
    qh: QueueHandle<App>,

    lock: Option<SessionLock>,
    outs: Vec<Out>,
    keyboards: Vec<(wl_seat::WlSeat, wl_keyboard::WlKeyboard)>,
    pointers: Vec<(wl_seat::WlSeat, wl_pointer::WlPointer)>,

    prompt: Prompt,
    modifiers: Modifiers,
    /// Backspace repeats while held; this is its key, and when it is next.
    repeat: Option<(u32, Instant)>,
    repeat_every: Option<(Duration, Duration)>,

    login: Login,
    pam: channel::Sender<PamEvent>,
    verdict: Option<Verdict>,
    /// PAM took the password.
    let_in: bool,

    file: Option<LockFile>,
    status: StatusPipe,
    notifier: Notifier,
    /// The compositor said the session is locked, and the others know.
    locked: bool,
    told: bool,
    /// The compositor ended the lock, or never granted it.
    finished: bool,

    detail: Detail,
    /// What the outputs show.
    shown: View,
}

/// Locks the session and returns the exit code once it is unlocked: 0 when
/// the password was right (or another `layover-lock` has the session), 1
/// when the compositor denied or ended the lock.
pub fn run() -> Result<i32> {
    harden();
    let status = StatusPipe::from_env();
    let file = match take_turn() {
        Turn::Ours(file) => file,
        Turn::Theirs => return Ok(0),
    };

    // Everything that can fail does so here, before the session locks.
    let login = Login::find()?;
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<App>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();
    let shm = Shm::bind(&globals, &qh).context("the compositor has no wl_shm")?;
    let pool = SlotPool::new(4096, &shm).context("shared memory")?;
    let locker = SessionLockState::new(&globals, &qh);
    let (pam, pam_rx) = channel::channel();
    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)
            .context("the compositor has no wl_compositor")?,
        shm,
        pool,
        conn: conn.clone(),
        qh: qh.clone(),
        lock: None,
        outs: Vec::new(),
        keyboards: Vec::new(),
        pointers: Vec::new(),
        prompt: Prompt::new(),
        modifiers: Modifiers::default(),
        repeat: None,
        repeat_every: Some((Duration::from_millis(500), Duration::from_millis(40))),
        login,
        pam,
        verdict: None,
        let_in: false,
        file,
        status,
        notifier: Notifier::start(),
        locked: false,
        told: false,
        finished: false,
        detail: Detail::Black,
        shown: look(&Prompt::new()),
    };
    // The outputs' sizes and scales, and the seats.
    queue.roundtrip(&mut app).context("talking to the compositor")?;
    queue.roundtrip(&mut app).context("talking to the compositor")?;
    let mut events: EventLoop<App> = EventLoop::try_new().context("creating the event loop")?;
    WaylandSource::new(conn.clone(), queue)
        .insert(events.handle())
        .map_err(|e| anyhow!("watching the Wayland socket: {e}"))?;
    events
        .handle()
        .insert_source(pam_rx, |ev, _, app: &mut App| match ev {
            // `act` sees the new note and draws it.
            ChannelEvent::Msg(PamEvent::Message(text)) => app.prompt.heard(&text),
            ChannelEvent::Msg(PamEvent::Done(v)) => app.verdict = Some(v),
            ChannelEvent::Closed => {}
        })
        .map_err(|e| anyhow!("watching the password check: {e}"))?;

    let lock = locker
        .lock(&qh)
        .map_err(|_| anyhow!("the compositor has no ext-session-lock-v1, so it can't be locked"))?;
    app.lock = Some(lock);
    let outputs: Vec<_> = app.outputs.outputs().collect();
    for output in outputs {
        app.cover(output);
    }
    ensure!(conn.flush().is_ok(), "the compositor went away");

    loop {
        if let Some(code) = app.act() {
            app.prompt.password.clear();
            // Dropping the lock would ask the compositor to destroy it,
            // which it calls an error for one that was locked. The process
            // ends right here, and that is all it needs.
            std::mem::forget(app);
            return Ok(code);
        }
        let nap = app.nap();
        if let Err(e) = events.dispatch(Some(nap), &mut app) {
            // Gone for good, or only a hiccup? Leaving would strand the
            // session, so leave only when the compositor is gone.
            if conn.roundtrip().is_err() {
                return Err(anyhow!("lost the compositor: {e}"));
            }
            say(&format!("event loop: {e}"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// What there is to show now.
fn look(prompt: &Prompt) -> View {
    const DAYS: [&str; 7] =
        ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    // SAFETY: time and localtime_r write only into our own struct.
    let (now, tm) = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        (now, tm)
    };
    let name = |list: &[&'static str], i: i32| {
        usize::try_from(i).ok().and_then(|i| list.get(i).copied()).unwrap_or_default()
    };
    View {
        time: (tm.tm_hour.max(0) as u32, tm.tm_min.max(0) as u32),
        date: format!("{} {} {}", name(&DAYS, tm.tm_wday), tm.tm_mday, name(&MONTHS, tm.tm_mon)),
        minute: now.max(0) as u64 / 60,
        typed: prompt.password.chars(),
        status: prompt.status,
        caps: prompt.caps,
        note: prompt.note.clone(),
    }
}

impl App {
    /// Do what the events since the last call ask for. Some with the exit
    /// code when the lock is over.
    fn act(&mut self) -> Option<i32> {
        if self.finished {
            return Some(self.ended());
        }
        if self.locked && !self.told {
            self.told = true;
            if let Some(f) = &mut self.file
                && let Err(e) = f.set_locked()
            {
                say(&format!("writing the lock file: {e}"));
            }
            self.status.ready();
            self.notifier.locked();
            // The first frames are out; now fonts may take their time.
            self.detail = match catch_unwind(draw::has_fonts) {
                Ok(true) => Detail::Full,
                _ => {
                    say("no font to draw with; showing shapes only");
                    Detail::Shapes
                }
            };
            self.redraw();
        }
        match self.verdict.take() {
            Some(Verdict::Right) => self.let_in = true,
            Some(Verdict::Wrong(why)) => self.prompt.failed(why),
            None => {}
        }
        // A password can be right before the compositor has said "locked";
        // the lock can only be undone after.
        if self.let_in && self.locked {
            return Some(self.unlock());
        }
        if let Some((_, at)) = self.repeat
            && Instant::now() >= at
        {
            self.press(Key::Backspace, "");
            self.repeat = self
                .repeat
                .zip(self.repeat_every)
                .map(|((k, _), (_, gap))| (k, Instant::now() + gap));
        }
        let look = look(&self.prompt);
        if look != self.shown {
            self.shown = look;
            self.redraw();
        }
        self.draw();
        None
    }

    /// Undo the lock. Called from one place only: PAM took the password.
    fn unlock(&mut self) -> i32 {
        let Some(lock) = &self.lock else { return 1 };
        lock.unlock();
        // The compositor must have it before the connection closes.
        if let Err(e) = self.conn.roundtrip() {
            say(&format!("unlocking: {e}"));
            return 1;
        }
        self.over();
        0
    }

    /// The compositor denied the lock, or ended it by itself. Nothing is
    /// undone here: if it still holds the session, it stays locked.
    fn ended(&mut self) -> i32 {
        say(if self.told {
            "the compositor ended the lock"
        } else {
            "the compositor denied the lock (another lock screen may have it)"
        });
        if self.told {
            self.over();
        }
        1
    }

    /// This program locks the session no more: say so everywhere. The file
    /// is let go when the process ends, right after.
    fn over(&mut self) {
        if let Some(f) = &mut self.file {
            let _ = f.clear();
        }
        self.notifier.unlocked();
    }

    /// How long nothing happens unless an event does.
    fn nap(&self) -> Duration {
        let now = Instant::now();
        let mut until = now + NAP;
        if let Some((_, at)) = self.repeat {
            until = until.min(at);
        }
        for o in self.outs.iter().filter(|o| o.dirty) {
            if let Some(sent) = o.waiting {
                until = until.min(sent + FRAME_WAIT);
            }
        }
        // To the next minute, for the clock.
        let past = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64 % 60_000)
            .unwrap_or(0);
        until = until.min(now + Duration::from_millis(60_001 - past));
        until.saturating_duration_since(now)
    }

    /// Put a lock surface on an output that has none.
    fn cover(&mut self, output: wl_output::WlOutput) {
        let Some(lock) = &self.lock else { return };
        if self.finished || self.outs.iter().any(|o| o.output == output) {
            return;
        }
        let surface = self.compositor.create_surface(&self.qh);
        let surface = lock.create_lock_surface(surface, &output, &self.qh);
        self.outs.push(Out {
            output,
            surface,
            size: None,
            scale: None,
            dirty: false,
            waiting: None,
        });
    }

    fn press(&mut self, key: Key, text: &str) {
        let Some(password) = self.prompt.press(key, text) else { return };
        let (login, events) = (self.login.clone(), self.pam.clone());
        let checking = std::thread::Builder::new().name("pam".into()).spawn(move || {
            let live = events.clone();
            let verdict = catch_unwind(AssertUnwindSafe(|| pam::check(&login, password, live)))
                .unwrap_or_else(|_| Verdict::Wrong("The password check failed".into()));
            let _ = events.send(PamEvent::Done(verdict));
        });
        if let Err(e) = checking {
            self.prompt.failed(format!("The password can't be checked: {e}"));
        }
    }

    fn redraw(&mut self) {
        for o in &mut self.outs {
            o.dirty = true;
        }
    }

    /// Draw every output that needs it and is ready for another frame.
    fn draw(&mut self) {
        let now = Instant::now();
        for i in 0..self.outs.len() {
            let ready = self.outs.get(i).is_some_and(|o| {
                o.dirty
                    && o.size.is_some()
                    && o.waiting.is_none_or(|sent| now.duration_since(sent) >= FRAME_WAIT)
            });
            if ready && let Err(e) = self.draw_one(i) {
                say(&format!("drawing: {e:#}"));
                // Not again until something changes, or it would spin.
                if let Some(o) = self.outs.get_mut(i) {
                    o.dirty = false;
                }
            }
        }
        let _ = self.conn.flush();
    }

    fn draw_one(&mut self, i: usize) -> Result<()> {
        let Some(out) = self.outs.get_mut(i) else { return Ok(()) };
        let Some((w, h)) = out.size.filter(|(w, h)| *w > 0 && *h > 0) else { return Ok(()) };
        let surface = out.surface.wl_surface();
        let outputs = &self.outputs;
        let scale = if surface.version() >= 3 {
            out.scale
                .or_else(|| outputs.info(&out.output).map(|i| i.scale_factor.clamp(1, 8) as u32))
                .unwrap_or(1)
        } else {
            1
        };
        let size = BufferSize::of((w, h), scale).context("the output is too large")?;
        if !draw::pool_takes(self.pool.len(), size.bytes) {
            // Buffers on screen outlive the pool they came from.
            self.pool = SlotPool::new(size.bytes.next_multiple_of(64), &self.shm)
                .context("shared memory")?;
        }
        let (buffer, canvas) = self
            .pool
            .create_buffer(size.width, size.height, size.stride, wl_shm::Format::Xrgb8888)
            .context("a buffer")?;
        // Whatever goes wrong with the picture, the output gets a frame.
        while let Err(e) = catch_unwind(AssertUnwindSafe(|| {
            draw::draw(canvas, (w, h), scale, &self.shown, self.detail)
        }))
        .unwrap_or_else(|_| Err(anyhow!("it panicked")))
        {
            say(&format!("drawing ({:?}): {e:#}", self.detail));
            self.detail = match self.detail {
                Detail::Full => Detail::Shapes,
                _ => Detail::Black,
            };
        }
        if surface.version() >= 3 {
            surface.set_buffer_scale(scale as i32);
        }
        if surface.version() >= 4 {
            surface.damage_buffer(0, 0, size.width, size.height);
        } else {
            surface.damage(0, 0, i32::MAX, i32::MAX);
        }
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        buffer.attach_to(surface).context("a buffer")?;
        surface.commit();
        out.dirty = false;
        out.waiting = Some(Instant::now());
        Ok(())
    }
}

impl SessionLockHandler for App {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.locked = true;
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.finished = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _serial: u32,
    ) {
        let of = surface.wl_surface();
        if let Some(o) = self.outs.iter_mut().find(|o| o.surface.wl_surface() == of) {
            o.size = Some(configure.new_size);
            o.dirty = true;
            o.waiting = None;
        }
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    // An output that appears while locked, one that comes back included:
    // the compositor shows nothing there until it is covered.
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.cover(output);
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(o) = self.outs.iter_mut().find(|o| o.output == output) {
            o.dirty = true;
        }
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.outs.retain(|o| o.output != output);
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        if let Some(o) = self.outs.iter_mut().find(|o| o.surface.wl_surface() == surface) {
            o.scale = Some(new_factor.clamp(1, 8) as u32);
            o.dirty = true;
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if let Some(o) = self.outs.iter_mut().find(|o| o.surface.wl_surface() == surface) {
            o.waiting = None;
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        match cap {
            Capability::Keyboard if !self.keyboards.iter().any(|(s, _)| *s == seat) => {
                // Without the toolkit's own repeat, which keeps a copy of
                // the last character typed.
                match self.seats.get_keyboard(qh, &seat, None) {
                    Ok(k) => self.keyboards.push((seat, k)),
                    Err(e) => say(&format!("a keyboard can't be used: {e}")),
                }
            }
            Capability::Pointer if !self.pointers.iter().any(|(s, _)| *s == seat) => {
                if let Ok(p) = self.seats.get_pointer(qh, &seat) {
                    self.pointers.push((seat, p));
                }
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        cap: Capability,
    ) {
        match cap {
            Capability::Keyboard => {
                self.repeat = None;
                self.keyboards.retain(|(s, k)| {
                    if *s == seat && k.version() >= 3 {
                        k.release();
                    }
                    *s != seat
                });
            }
            Capability::Pointer => self.pointers.retain(|(s, p)| {
                if *s == seat && p.version() >= 3 {
                    p.release();
                }
                *s != seat
            }),
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.keyboards.retain(|(s, _)| *s != seat);
        self.pointers.retain(|(s, _)| *s != seat);
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.repeat = None;
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        let m = self.modifiers;
        let key = prompt::key(event.keysym, m.ctrl, m.alt || m.logo);
        let mut text = event.utf8.unwrap_or_default();
        self.press(key, &text);
        text.zeroize();
        self.repeat = match (key, self.repeat_every) {
            (Key::Backspace, Some((delay, _))) => Some((event.raw_code, Instant::now() + delay)),
            _ => None,
        };
    }

    // From a compositor that repeats keys itself.
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        mut event: KeyEvent,
    ) {
        event.utf8.zeroize();
        if event.keysym == Keysym::BackSpace && !self.modifiers.ctrl {
            self.press(Key::Backspace, "");
        }
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self.repeat.is_some_and(|(k, _)| k == event.raw_code) {
            self.repeat = None;
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
        self.prompt.caps = modifiers.caps_lock;
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat_every = match info {
            RepeatInfo::Repeat { rate, delay } => Some((
                Duration::from_millis(delay.into()),
                Duration::from_secs(1) / rate.get().min(1000),
            )),
            RepeatInfo::Disable => None,
        };
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if let PointerEventKind::Enter { serial } = event.kind {
                // Hide the cursor: it would sit still on the panel.
                pointer.set_cursor(serial, None, 0, 0);
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);
