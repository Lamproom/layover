//! The lock session: one `ext-session-lock-v1` surface per output rendered
//! through shared `layover-ui` (matching `layover-greeter` identically, minus
//! the session picker), with a fault-isolated `layover backdrop` child worker
//! and direct `libpam` auth on a dedicated thread.

use crate::backdrop_client::BackdropWorker;
use crate::notify::Notifier;
use crate::pam::{self, Login, PamEvent, Verdict};
use crate::say;
use anyhow::{Context, Result, anyhow, ensure};
use layover_core::config::Config;
use layover_core::greeter::BackdropMode;
use layover_core::paths;
use layover_core::session_lock::{self, LockFile};
use layover_core::span::Span;
use layover_ui::plate::BackdropImage;
use layover_ui::power::{GuardOutcome, PowerAction, PowerGuard};
use layover_ui::prompt::{self, AuthState, Key, Prompt};
use layover_ui::render::{
    self, BufferSize, Detail, DrawerMode, HitTarget, IdleStage, LayoutHits, RenderInput,
};
use layover_ui::telemetry::RailState;
use layover_ui::theme::UiTheme;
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
use std::path::Path;
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, Shape},
    wp_cursor_shape_manager_v1,
};
use zeroize::{Zeroize, Zeroizing};

const FILE_WAIT: Duration = Duration::from_secs(3);
const FRAME_WAIT: Duration = Duration::from_millis(250);
const NAP: Duration = Duration::from_secs(5);
const RAIL_REFRESH: Duration = Duration::from_secs(5);
const CURSOR_HIDE_AFTER: Duration = Duration::from_secs(3);

/// Headless screenshot helper (`layover-lock --shot <out.png> [--state <name>]`).
pub fn shot_cmd(args: &[String]) -> i32 {
    let Some(out_path) = args.first() else {
        say(
            "usage: layover-lock --shot <out.png> [--state idle|touch|checking|failed|lockout|dimmed|power]",
        );
        return 2;
    };
    let mut state_name = "idle";
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--state"
            && let Some(val) = args.get(i + 1)
        {
            state_name = val.as_str();
            i += 2;
            continue;
        }
        i += 1;
    }
    let (cfg, _) = Config::load_or_salvage(&paths::config_file());
    let theme = UiTheme::load(bar_anchor::palette::theme_json_path().as_deref());
    let now = Instant::now();
    let mut prompt = Prompt::new();
    let mut drawer = DrawerMode::None;
    let mut idle_stage = IdleStage::Active;
    let mut power_confirm = None;
    match state_name {
        "touch" => prompt.begin_touch_key("Please touch the YubiKey device."),
        "checking" => prompt.set_checking("Checking..."),
        "failed" => {
            prompt.password.insert("secretpw");
            prompt.caps = true;
            prompt.failed("Wrong password (2 tries left before lockout)", now);
        }
        "lockout" => {
            prompt.failed("The account is locked due to 3 failed logins. (10 minutes left)", now)
        }
        "dimmed" => idle_stage = IdleStage::Dimmed,
        "power" => {
            drawer = DrawerMode::Power;
            power_confirm = Some((PowerAction::Reboot, 5));
        }
        _ => prompt.password.insert("1234567890"),
    }
    let rail = RailState::sample(Some(&paths::greeter_dir().join("signal-rail.json")));
    let plate = (cfg.lock.backdrop == BackdropMode::Daypress)
        .then(|| {
            BackdropImage::load_png(
                &paths::daypress_current_png(),
                0.38,
                cfg.care.max_drive.min(0.55),
            )
            .ok()
        })
        .flatten();
    let host = hostname();
    let user = current_username();
    let (time, date, minute) = render::local_clock();
    let pv = prompt.view();
    let mode_tag = mode_label(&cfg.lock.backdrop, &cfg.lock.hack);
    let input = RenderInput {
        is_primary: true,
        transparent_bg: false,
        backdrop: plate.as_ref(),
        backdrop_crop: None,
        theme: &theme,
        host: &host,
        user: &user,
        can_switch_user: false,
        mode_tag: &mode_tag,
        time,
        date: &date,
        minute,
        now,
        prompt: &pv,
        idle_stage,
        rail: cfg.lock.show_rail.then_some(&rail),
        show_sessions: false,
        sessions: &[],
        selected_session: 0,
        allow_power: cfg.lock.allow_power,
        drawer,
        power_confirm,
        yubikey_available: cfg.lock.yubikey,
        hover: None,
        wake_hint: "Press any key or move pointer to unlock",
    };
    match render::render_to_png(Path::new(out_path), (1280, 720), &input) {
        Ok(()) => 0,
        Err(e) => {
            say(&format!("shot failed: {e:#}"));
            1
        }
    }
}

struct StatusPipe(Option<File>);

impl StatusPipe {
    fn from_env() -> StatusPipe {
        let fd = std::env::var(session_lock::STATUS_FD)
            .ok()
            .and_then(|v| session_lock::parse_status_fd(&v));
        // SAFETY: called before any threads start.
        unsafe { std::env::remove_var(session_lock::STATUS_FD) };
        let Some(fd) = fd else { return StatusPipe(None) };
        // SAFETY: fcntl on numeric fd; invalid fd returns -1.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return StatusPipe(None);
        }
        // SAFETY: fd was passed exclusively to this process.
        StatusPipe(Some(unsafe { File::from_raw_fd(fd) }))
    }

    fn ready(&mut self) {
        if let Some(mut f) = self.0.take()
            && let Err(e) = f.write_all(session_lock::READY.as_bytes())
        {
            say(&format!("telling the daemon it locked: {e}"));
        }
    }
}

fn harden() {
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: plain libc calls with constants and a stack struct.
    unsafe {
        if libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) != 0 {
            say("could not turn core dumps off");
        }
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        std::env::remove_var("G_DEBUG");
    }
}

enum Turn {
    Ours(Option<LockFile>),
    Theirs,
}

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
    size: Option<(u32, u32)>,
    scale: Option<u32>,
    dirty: bool,
    waiting: Option<Instant>,
    hits: LayoutHits,
    logical: [i32; 4],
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
    pointers: Vec<(
        wl_seat::WlSeat,
        wl_pointer::WlPointer,
        Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    )>,
    cursor_shape_mgr: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,

    cfg: Config,
    theme: UiTheme,
    host: String,
    user: String,
    mode_tag: String,
    plate: Option<BackdropImage>,
    backdrop: Option<BackdropWorker>,
    bg_tx: channel::Sender<()>,
    rail: RailState,
    last_rail: Instant,

    prompt: Prompt,
    modifiers: Modifiers,
    repeat: Option<(u32, Instant)>,
    repeat_every: Option<(Duration, Duration)>,
    drawer: DrawerMode,
    power_guard: PowerGuard,
    hover: Option<HitTarget>,
    pointer_pos: Option<(f64, f64)>,
    pointer_moved_at: Option<Instant>,
    pointer_enter_serial: Option<u32>,
    pointer_on_primary: bool,
    cursor_hidden: bool,
    last_activity: Instant,
    idle_stage: IdleStage,

    login: Login,
    pam: channel::Sender<(u64, PamEvent)>,
    active_attempt: u64,
    auth_in_flight: bool,
    pending_pw_tx: Option<std::sync::mpsc::Sender<Option<Zeroizing<Vec<u8>>>>>,
    verdict: Option<Verdict>,
    let_in: bool,

    file: Option<LockFile>,
    status: StatusPipe,
    notifier: Notifier,
    locked: bool,
    told: bool,
    finished: bool,
    detail: Detail,
    last_minute: u64,
    last_lockout_sec: Option<u64>,
    last_power_sec: Option<u64>,
    dirty_all: bool,
}

pub fn run() -> Result<i32> {
    harden();
    let status = StatusPipe::from_env();
    let file = match take_turn() {
        Turn::Ours(file) => file,
        Turn::Theirs => return Ok(0),
    };

    // Everything that can fail does so here, before the session locks.
    let login = Login::find()?;
    let (cfg, _) = Config::load_or_salvage(&paths::config_file());
    let theme = UiTheme::load(bar_anchor::palette::theme_json_path().as_deref());
    let plate = match cfg.lock.backdrop {
        BackdropMode::Daypress => BackdropImage::load_png(
            &paths::daypress_current_png(),
            0.38,
            cfg.care.max_drive.min(0.55),
        )
        .ok(),
        _ => None,
    };
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<App>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();
    let shm = Shm::bind(&globals, &qh).context("the compositor has no wl_shm")?;
    let pool = SlotPool::new(4096, &shm).context("shared memory")?;
    let locker = SessionLockState::new(&globals, &qh);
    let cursor_shape_mgr = globals
        .bind::<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let (pam, pam_rx) = channel::channel();
    let (bg_tx, bg_rx) = channel::channel();

    let now = Instant::now();
    let (_, _, minute) = render::local_clock();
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
        cursor_shape_mgr,
        host: hostname(),
        user: current_username(),
        mode_tag: mode_label(&cfg.lock.backdrop, &cfg.lock.hack),
        rail: RailState::sample(Some(&paths::greeter_dir().join("signal-rail.json"))),
        last_rail: now,
        cfg,
        theme,
        plate,
        backdrop: None,
        bg_tx,
        prompt: Prompt::new(),
        modifiers: Modifiers::default(),
        repeat: None,
        repeat_every: Some((Duration::from_millis(500), Duration::from_millis(40))),
        drawer: DrawerMode::None,
        power_guard: PowerGuard::default(),
        hover: None,
        pointer_pos: None,
        pointer_moved_at: None,
        pointer_enter_serial: None,
        pointer_on_primary: false,
        cursor_hidden: false,
        last_activity: now,
        idle_stage: IdleStage::Active,
        login,
        pam,
        active_attempt: 0,
        auth_in_flight: false,
        pending_pw_tx: None,
        verdict: None,
        let_in: false,
        file,
        status,
        notifier: Notifier::start(),
        locked: false,
        told: false,
        finished: false,
        detail: Detail::Black,
        last_minute: minute,
        last_lockout_sec: None,
        last_power_sec: None,
        dirty_all: true,
    };

    queue.roundtrip(&mut app).context("talking to the compositor")?;
    queue.roundtrip(&mut app).context("talking to the compositor")?;
    let mut events: EventLoop<App> = EventLoop::try_new().context("creating the event loop")?;
    WaylandSource::new(conn.clone(), queue)
        .insert(events.handle())
        .map_err(|e| anyhow!("watching the Wayland socket: {e}"))?;
    events
        .handle()
        .insert_source(pam_rx, |ev, _, app: &mut App| match ev {
            ChannelEvent::Msg((attempt, msg)) => {
                if attempt != app.active_attempt {
                    return;
                }
                match msg {
                    PamEvent::Message(text) => {
                        app.prompt.heard_info(&text);
                        app.dirty_all = true;
                    }
                    PamEvent::NeedPassword(text) => {
                        app.prompt.need_password(text);
                        app.dirty_all = true;
                    }
                    PamEvent::Done(v) => {
                        app.auth_in_flight = false;
                        app.pending_pw_tx = None;
                        app.verdict = Some(v);
                        app.dirty_all = true;
                    }
                }
            }
            ChannelEvent::Closed => {}
        })
        .map_err(|e| anyhow!("watching PAM: {e}"))?;
    events
        .handle()
        .insert_source(bg_rx, |ev, _, app: &mut App| {
            if matches!(ev, ChannelEvent::Msg(())) {
                app.dirty_all = true;
            }
        })
        .map_err(|e| anyhow!("watching backdrop: {e}"))?;

    let lock = locker
        .lock(&qh)
        .map_err(|_| anyhow!("the compositor has no ext-session-lock-v1, so it can't be locked"))?;
    app.lock = Some(lock);
    let outputs: Vec<_> = app.outputs.outputs().collect();
    for output in outputs {
        app.cover(output);
    }
    app.start_backdrop();
    ensure!(conn.flush().is_ok(), "the compositor went away");

    loop {
        if let Some(code) = app.act() {
            app.prompt.password.clear();
            drop(app.backdrop.take());
            std::mem::forget(app);
            return Ok(code);
        }
        let nap = app.nap();
        if let Err(e) = events.dispatch(Some(nap), &mut app) {
            if conn.roundtrip().is_err() {
                return Err(anyhow!("lost the compositor: {e}"));
            }
            say(&format!("event loop: {e}"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl App {
    fn act(&mut self) -> Option<i32> {
        let now = Instant::now();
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
            self.detail = match catch_unwind(render::has_fonts) {
                Ok(true) => Detail::Full,
                _ => {
                    say("no font to draw with; showing shapes only");
                    Detail::Shapes
                }
            };
            self.dirty_all = true;
        }
        match self.verdict.take() {
            Some(Verdict::Right) => self.let_in = true,
            Some(Verdict::Wrong(why)) => {
                self.prompt.failed(&why, now);
                self.idle_stage = IdleStage::Active;
                self.last_activity = now;
                self.dirty_all = true;
            }
            None => {}
        }
        if self.let_in && self.locked {
            return Some(self.unlock());
        }
        if let Some((_, at)) = self.repeat
            && now >= at
        {
            self.handle_key(Key::Backspace, "", now);
            self.repeat =
                self.repeat.zip(self.repeat_every).map(|((k, _), (_, gap))| (k, now + gap));
        }
        if let Span::After(dim_after) = self.cfg.lock.idle_dim
            && self.idle_stage == IdleStage::Active
            && !self.prompt.state.is_busy()
            && (!self.auth_in_flight || self.pending_pw_tx.is_some())
            && now.saturating_duration_since(self.last_activity) >= dim_after
        {
            self.idle_stage = IdleStage::Dimmed;
            self.drawer = DrawerMode::None;
            self.power_guard.cancel();
            self.backdrop = None;
            self.dirty_all = true;
        }
        if self.cursor_shape_mgr.is_some()
            && !self.cursor_hidden
            && self
                .pointer_moved_at
                .is_none_or(|t| now.saturating_duration_since(t) >= CURSOR_HIDE_AFTER)
        {
            self.hide_cursor();
        }
        // The dimmed screen shows no rail; `last_rail` stays behind, so
        // waking reads it at once.
        if self.idle_stage == IdleStage::Active
            && now.saturating_duration_since(self.last_rail) >= RAIL_REFRESH
        {
            self.last_rail = now;
            if self.cfg.lock.show_rail {
                let rail = RailState::sample(Some(&paths::greeter_dir().join("signal-rail.json")));
                self.dirty_all |= !rail.looks_like(&self.rail);
                self.rail = rail;
            }
        }
        let (_, _, minute) = render::local_clock();
        if minute != self.last_minute {
            self.last_minute = minute;
            self.dirty_all = true;
        }
        let lockout_sec = self.prompt.state.lockout_remaining(now).filter(|s| *s > 0);
        let power_sec = self.power_guard.pending_status(now).map(|(_, s)| s);
        if self.prompt.state.is_shaking(now)
            || matches!(self.prompt.state, AuthState::TouchKey { .. })
            || lockout_sec != self.last_lockout_sec
            || power_sec != self.last_power_sec
        {
            self.dirty_all = true;
        }
        self.last_lockout_sec = lockout_sec;
        self.last_power_sec = power_sec;
        if self.dirty_all {
            for o in &mut self.outs {
                o.dirty = true;
            }
            self.dirty_all = false;
        }
        self.draw(now);
        None
    }

    fn unlock(&mut self) -> i32 {
        let Some(lock) = &self.lock else { return 1 };
        lock.unlock();
        if let Err(e) = self.conn.roundtrip() {
            say(&format!("unlocking: {e}"));
            return 1;
        }
        self.over();
        0
    }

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

    fn over(&mut self) {
        if let Some(f) = &mut self.file {
            let _ = f.clear();
        }
        self.notifier.unlocked();
    }

    fn nap(&self) -> Duration {
        let now = Instant::now();
        let mut until = now + NAP;
        if self.prompt.state.is_shaking(now) {
            until = until.min(now + Duration::from_millis(16));
        } else if matches!(self.prompt.state, AuthState::TouchKey { .. }) {
            until = until.min(now + Duration::from_millis(50));
        } else if self.prompt.state.lockout_remaining(now).is_some_and(|s| s > 0)
            || self.power_guard.has_pending()
        {
            until = until.min(now + Duration::from_millis(500));
        }
        if let Some((_, at)) = self.repeat {
            until = until.min(at);
        }
        if let Span::After(dim_after) = self.cfg.lock.idle_dim
            && self.idle_stage == IdleStage::Active
        {
            let dim_at = self.last_activity + dim_after;
            if dim_at > now {
                until = until.min(dim_at);
            }
        }
        if self.backdrop.is_some() && self.idle_stage == IdleStage::Active {
            // Each picture wakes the loop; this only notices them stopping.
            until = until.min(now + Duration::from_millis(500));
        }
        for o in self.outs.iter().filter(|o| o.dirty) {
            if let Some(sent) = o.waiting {
                until = until.min(sent + FRAME_WAIT);
            }
        }
        until.saturating_duration_since(now)
    }

    fn cover(&mut self, output: wl_output::WlOutput) {
        let Some(lock) = &self.lock else { return };
        if self.finished || self.outs.iter().any(|o| o.output == output) {
            return;
        }
        let logical = self
            .outputs
            .info(&output)
            .map(|i| {
                let pos = i.logical_position.unwrap_or(i.location);
                let sz = i.logical_size.unwrap_or_else(|| {
                    let m = i
                        .modes
                        .iter()
                        .find(|m| m.current)
                        .map(|m| m.dimensions)
                        .unwrap_or((1920, 1080));
                    (m.0 / i.scale_factor.max(1), m.1 / i.scale_factor.max(1))
                });
                [pos.0, pos.1, sz.0, sz.1]
            })
            .unwrap_or([0, 0, 1920, 1080]);
        let surface = self.compositor.create_surface(&self.qh);
        let surface = lock.create_lock_surface(surface, &output, &self.qh);
        self.outs.push(Out {
            output,
            surface,
            size: None,
            scale: None,
            dirty: false,
            waiting: None,
            hits: LayoutHits::default(),
            logical,
        });
    }

    fn primary_index(&self) -> usize {
        self.outs
            .iter()
            .enumerate()
            .min_by_key(|(_, o)| (o.logical[0], o.logical[1]))
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn canvas_crop(&self, out: &Out) -> Option<(f64, f64, f64, f64)> {
        if self.outs.len() <= 1 {
            return None;
        }
        let min_x = self.outs.iter().map(|o| o.logical[0]).min()?;
        let min_y = self.outs.iter().map(|o| o.logical[1]).min()?;
        let max_x = self.outs.iter().map(|o| o.logical[0] + o.logical[2]).max()?;
        let max_y = self.outs.iter().map(|o| o.logical[1] + o.logical[3]).max()?;
        let tw = (max_x - min_x).max(1) as f64;
        let th = (max_y - min_y).max(1) as f64;
        Some((
            (out.logical[0] - min_x) as f64 / tw,
            (out.logical[1] - min_y) as f64 / th,
            out.logical[2].max(1) as f64 / tw,
            out.logical[3].max(1) as f64 / th,
        ))
    }

    fn backdrop_dims(&self) -> (u32, u32) {
        let min_x = self.outs.iter().map(|o| o.logical[0]).min().unwrap_or(0);
        let min_y = self.outs.iter().map(|o| o.logical[1]).min().unwrap_or(0);
        let max_x = self.outs.iter().map(|o| o.logical[0] + o.logical[2]).max().unwrap_or(1920);
        let max_y = self.outs.iter().map(|o| o.logical[1] + o.logical[3]).max().unwrap_or(1080);
        let tw = (max_x - min_x).max(1) as f64;
        let th = (max_y - min_y).max(1) as f64;
        let scale = (1280.0 / tw).min(540.0 / th).min(1.0);
        let w = (tw * scale).round().clamp(160.0, 1920.0) as u32;
        let h = (th * scale).round().clamp(90.0, 540.0) as u32;
        (w, h)
    }

    fn start_backdrop(&mut self) {
        if self.cfg.lock.backdrop != BackdropMode::Hack
            || self.idle_stage != IdleStage::Active
            || self.outs.is_empty()
        {
            return;
        }
        let (w, h) = self.backdrop_dims();
        if self.backdrop.as_ref().is_some_and(|b| b.dims == (w, h)) {
            return;
        }
        self.backdrop =
            Some(BackdropWorker::start(self.cfg.lock.hack.clone(), w, h, self.bg_tx.clone()));
    }

    fn wake_active(&mut self) {
        if self.idle_stage == IdleStage::Dimmed {
            self.idle_stage = IdleStage::Active;
            self.start_backdrop();
            self.dirty_all = true;
        }
    }

    fn hide_cursor(&mut self) {
        let Some(serial) = self.pointer_enter_serial else { return };
        for (_, p, _) in &self.pointers {
            p.set_cursor(serial, None, 0, 0);
        }
        self.cursor_hidden = true;
    }

    fn update_cursor_shape(&mut self, serial: u32, shape: Shape) {
        for (_, _, dev) in &self.pointers {
            if let Some(d) = dev {
                d.set_shape(serial, shape);
            }
        }
        self.cursor_hidden = false;
    }

    fn handle_key(&mut self, key: Key, text: &str, now: Instant) {
        self.last_activity = now;
        if self.idle_stage == IdleStage::Dimmed {
            self.wake_active();
            if matches!(key, Key::Clear | Key::Nothing) {
                return;
            }
        }
        match key {
            Key::TogglePower if self.cfg.lock.allow_power => {
                self.drawer = if self.drawer == DrawerMode::Power {
                    self.power_guard.cancel();
                    DrawerMode::None
                } else {
                    DrawerMode::Power
                };
                self.dirty_all = true;
                return;
            }
            Key::TouchKey
                if self.cfg.lock.yubikey
                    && self.login.has_u2f()
                    && !self.auth_in_flight
                    && !self.prompt.state.is_busy() =>
            {
                self.drawer = DrawerMode::None;
                self.spawn_pam(Zeroizing::new(Vec::new()), true);
                return;
            }
            Key::Clear if self.drawer != DrawerMode::None => {
                self.drawer = DrawerMode::None;
                self.power_guard.cancel();
                self.dirty_all = true;
                return;
            }
            _ => {}
        }
        if self.drawer == DrawerMode::Power && self.cfg.lock.allow_power {
            self.handle_power_key(key, now);
            self.dirty_all = true;
            return;
        }
        if self.drawer != DrawerMode::None {
            return;
        }
        let Some(password) = self.prompt.press(key, text, now) else {
            self.dirty_all = true;
            return;
        };
        self.dirty_all = true;
        if let Some(tx) = self.pending_pw_tx.take() {
            if tx.send(Some(password)).is_ok() {
                return;
            }
            self.auth_in_flight = false;
            self.prompt.reset_idle();
            self.dirty_all = true;
            return;
        }
        if self.auth_in_flight {
            return;
        }
        self.spawn_pam(password, false);
    }

    fn handle_power_key(&mut self, key: Key, now: Instant) {
        let cur = self.hover.and_then(|h| match h {
            HitTarget::PowerBtn(a) => PowerAction::ALL.iter().position(|x| *x == a),
            _ => None,
        });
        match key {
            Key::NavUp => {
                let next = cur.map_or(PowerAction::ALL.len() - 1, |i| {
                    (i + PowerAction::ALL.len() - 1) % PowerAction::ALL.len()
                });
                self.hover = Some(HitTarget::PowerBtn(PowerAction::ALL[next]));
            }
            Key::NavDown => {
                let next = cur.map_or(0, |i| (i + 1) % PowerAction::ALL.len());
                self.hover = Some(HitTarget::PowerBtn(PowerAction::ALL[next]));
            }
            Key::PickIndex(idx) if idx < PowerAction::ALL.len() => {
                let action = PowerAction::ALL[idx];
                self.hover = Some(HitTarget::PowerBtn(action));
                self.trigger_power(action, now);
            }
            Key::Submit => {
                if let Some(idx) = cur {
                    self.trigger_power(PowerAction::ALL[idx], now);
                }
            }
            _ => {}
        }
    }

    fn trigger_power(&mut self, action: PowerAction, now: Instant) {
        match self.power_guard.request(action, &self.rail.signal, true, now) {
            GuardOutcome::Confirm { .. } => self.dirty_all = true,
            GuardOutcome::Proceed(act) => {
                self.drawer = DrawerMode::None;
                self.dirty_all = true;
                let _ = std::thread::spawn(move || {
                    if let Err(e) = layover_ui::power::execute(act) {
                        say(&format!("power action failed: {e:#}"));
                    }
                });
            }
        }
    }

    fn spawn_pam(&mut self, password: Zeroizing<Vec<u8>>, touch_only: bool) {
        if self.auth_in_flight {
            return;
        }
        self.active_attempt = self.active_attempt.wrapping_add(1);
        let attempt = self.active_attempt;
        self.auth_in_flight = true;
        let pw_rx = if touch_only {
            self.prompt.begin_touch_key("Touch your security key...");
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending_pw_tx = Some(tx);
            Some(rx)
        } else {
            self.pending_pw_tx = None;
            None
        };
        let (login, events) = (self.login.clone(), self.pam.clone());
        let checking = std::thread::Builder::new().name("pam".into()).spawn(move || {
            let live = events.clone();
            let verdict = catch_unwind(AssertUnwindSafe(|| {
                pam::check(&login, attempt, password, touch_only, pw_rx, live)
            }))
            .unwrap_or_else(|_| Verdict::Wrong("The password check failed".into()));
            let _ = events.send((attempt, PamEvent::Done(verdict)));
        });
        if let Err(e) = checking {
            self.auth_in_flight = false;
            self.pending_pw_tx = None;
            self.prompt.failed(&format!("The password can't be checked: {e}"), Instant::now());
        }
        self.dirty_all = true;
    }

    fn handle_click(&mut self, px: f64, py: f64, now: Instant) {
        self.last_activity = now;
        if self.idle_stage == IdleStage::Dimmed {
            self.wake_active();
            return;
        }
        let idx = self.primary_index();
        let target = self.outs.get(idx).and_then(|o| o.hits.hit_test(px, py));
        match target {
            Some(HitTarget::TouchKey)
                if self.cfg.lock.yubikey
                    && self.login.has_u2f()
                    && !self.auth_in_flight
                    && !self.prompt.state.is_busy() =>
            {
                self.spawn_pam(Zeroizing::new(Vec::new()), true);
            }
            Some(HitTarget::PowerToggle) if self.cfg.lock.allow_power => {
                self.drawer = if self.drawer == DrawerMode::Power {
                    self.power_guard.cancel();
                    DrawerMode::None
                } else {
                    DrawerMode::Power
                };
                self.dirty_all = true;
            }
            Some(HitTarget::PowerBtn(action)) if self.cfg.lock.allow_power => {
                self.trigger_power(action, now);
            }
            Some(HitTarget::OutsideDrawer) if self.drawer != DrawerMode::None => {
                self.drawer = DrawerMode::None;
                self.power_guard.cancel();
                self.dirty_all = true;
            }
            _ => {}
        }
    }

    fn draw(&mut self, now: Instant) {
        let primary = self.primary_index();
        let live_bg = self.backdrop.as_ref().and_then(BackdropWorker::latest);
        let power_confirm = self.power_guard.pending_status(now);
        let (time, date, minute) = render::local_clock();
        let pv = self.prompt.view();

        for i in 0..self.outs.len() {
            let ready = self.outs.get(i).is_some_and(|o| {
                o.dirty
                    && o.size.is_some()
                    && o.waiting.is_none_or(|sent| now.duration_since(sent) >= FRAME_WAIT)
            });
            if !ready {
                continue;
            }
            let crop = self.outs.get(i).and_then(|o| self.canvas_crop(o));
            let res = self.draw_one(
                i,
                i == primary,
                live_bg.as_deref(),
                crop,
                time,
                &date,
                minute,
                now,
                &pv,
                power_confirm,
            );
            if let Err(e) = res {
                say(&format!("drawing: {e:#}"));
                if let Some(o) = self.outs.get_mut(i) {
                    o.dirty = false;
                }
            }
        }
        let _ = self.conn.flush();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_one(
        &mut self,
        i: usize,
        is_primary: bool,
        backdrop: Option<&BackdropImage>,
        backdrop_crop: Option<(f64, f64, f64, f64)>,
        time: (u32, u32),
        date: &str,
        minute: u64,
        now: Instant,
        pv: &layover_ui::prompt::PromptView,
        power_confirm: Option<(PowerAction, u64)>,
    ) -> Result<()> {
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
        let size = BufferSize::of((w, h), scale).context("output too large")?;
        if !render::pool_takes(self.pool.len(), size.bytes) {
            self.pool = SlotPool::new(size.bytes.next_multiple_of(64), &self.shm)
                .context("shared memory")?;
        }
        let (buffer, canvas) = self
            .pool
            .create_buffer(size.width, size.height, size.stride, wl_shm::Format::Xrgb8888)
            .context("allocating wl_shm buffer")?;
        let input = RenderInput {
            is_primary,
            transparent_bg: false,
            backdrop: backdrop.or(self.plate.as_ref()),
            backdrop_crop,
            theme: &self.theme,
            host: &self.host,
            user: &self.user,
            can_switch_user: false,
            mode_tag: &self.mode_tag,
            time,
            date,
            minute,
            now,
            prompt: pv,
            idle_stage: self.idle_stage,
            rail: self.cfg.lock.show_rail.then_some(&self.rail),
            show_sessions: false,
            sessions: &[],
            selected_session: 0,
            allow_power: self.cfg.lock.allow_power,
            drawer: self.drawer,
            power_confirm,
            yubikey_available: self.cfg.lock.yubikey && self.login.has_u2f(),
            hover: self.hover,
            wake_hint: "Press any key or move pointer to unlock",
        };
        let mut drawn_hits = LayoutHits::default();
        while let Err(e) = catch_unwind(AssertUnwindSafe(|| {
            render::draw(canvas, (w, h), scale, &input, self.detail)
        }))
        .unwrap_or_else(|_| Err(anyhow!("cairo draw panicked")))
        .map(|h| drawn_hits = h)
        {
            say(&format!("drawing ({:?}): {e:#}", self.detail));
            self.detail = match self.detail {
                Detail::Full => Detail::Shapes,
                _ => Detail::Black,
            };
        }
        out.hits = drawn_hits;
        if surface.version() >= 3 {
            surface.set_buffer_scale(scale as i32);
        }
        if surface.version() >= 4 {
            surface.damage_buffer(0, 0, size.width, size.height);
        } else {
            surface.damage(0, 0, i32::MAX, i32::MAX);
        }
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        buffer.attach_to(surface).context("attaching buffer")?;
        surface.commit();
        out.dirty = false;
        out.waiting = Some(now);
        Ok(())
    }
}

fn mode_label(mode: &BackdropMode, hack: &str) -> String {
    match mode {
        BackdropMode::Hack => hack.replace('-', " ").to_ascii_uppercase(),
        BackdropMode::Daypress => "DAYPRESS".into(),
        BackdropMode::Black => "OLED BLACK".into(),
    }
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LAMPROOM".into())
}

fn current_username() -> String {
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut found = std::ptr::null_mut();
    // SAFETY: getpwuid_r writes only into our stack struct and buffer.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let r = libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut found);
        if r == 0 && !found.is_null() && !pw.pw_name.is_null() {
            return std::ffi::CStr::from_ptr(pw.pw_name).to_string_lossy().into_owned();
        }
    }
    "user".into()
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

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.cover(output);
        self.start_backdrop();
    }

    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        if let Some(o) = self.outs.iter_mut().find(|o| o.output == output) {
            if let Some(info) = self.outputs.info(&output) {
                let pos = info.logical_position.unwrap_or(info.location);
                let sz = info.logical_size.unwrap_or((o.logical[2], o.logical[3]));
                o.logical = [pos.0, pos.1, sz.0, sz.1];
            }
            o.dirty = true;
        }
        self.start_backdrop();
    }

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.outs.retain(|o| o.output != output);
        self.start_backdrop();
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
                if let Ok(k) = self.seats.get_keyboard(qh, &seat, None) {
                    self.keyboards.push((seat, k));
                }
            }
            Capability::Pointer if !self.pointers.iter().any(|(s, _, _)| *s == seat) => {
                if let Ok(p) = self.seats.get_pointer(qh, &seat) {
                    let shape = self.cursor_shape_mgr.as_ref().map(|m| m.get_pointer(&p, qh, ()));
                    self.pointers.push((seat, p, shape));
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
            Capability::Pointer => self.pointers.retain(|(s, p, d)| {
                if *s == seat {
                    if let Some(dev) = d {
                        dev.destroy();
                    }
                    if p.version() >= 3 {
                        p.release();
                    }
                }
                *s != seat
            }),
            _ => {}
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.keyboards.retain(|(s, _)| *s != seat);
        self.pointers.retain(|(s, p, d)| {
            if *s == seat {
                if let Some(dev) = d {
                    dev.destroy();
                }
                if p.version() >= 3 {
                    p.release();
                }
            }
            *s != seat
        });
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
        let key = prompt::map_keysym(
            event.keysym,
            m.ctrl,
            m.alt || m.logo,
            self.drawer != DrawerMode::None,
        );
        let mut text = event.utf8.unwrap_or_default();
        self.handle_key(key, &text, Instant::now());
        text.zeroize();
        self.repeat = match (key, self.repeat_every) {
            (Key::Backspace, Some((delay, _))) => Some((event.raw_code, Instant::now() + delay)),
            _ => None,
        };
    }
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
            self.handle_key(Key::Backspace, "", Instant::now());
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
        self.dirty_all = true;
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
        let now = Instant::now();
        let primary_idx = self.primary_index();
        for ev in events {
            let on_primary =
                self.outs.get(primary_idx).is_some_and(|o| o.surface.wl_surface() == &ev.surface);
            match ev.kind {
                PointerEventKind::Enter { serial, .. } => {
                    self.pointer_enter_serial = Some(serial);
                    self.pointer_on_primary = on_primary;
                    if !on_primary {
                        self.pointer_pos = None;
                        if self.hover.take().is_some() {
                            self.dirty_all = true;
                        }
                    }
                    if self.cursor_shape_mgr.is_some()
                        && self
                            .pointer_moved_at
                            .is_none_or(|t| now.saturating_duration_since(t) >= CURSOR_HIDE_AFTER)
                    {
                        pointer.set_cursor(serial, None, 0, 0);
                        self.cursor_hidden = true;
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if on_primary {
                        self.pointer_on_primary = false;
                        self.pointer_pos = None;
                        if self.hover.take().is_some() {
                            self.dirty_all = true;
                        }
                    }
                }
                PointerEventKind::Motion { .. } => {
                    self.pointer_moved_at = Some(now);
                    self.last_activity = now;
                    self.pointer_on_primary = on_primary;
                    self.wake_active();
                    if on_primary {
                        self.pointer_pos = Some(ev.position);
                        let next_hover = self
                            .outs
                            .get(primary_idx)
                            .and_then(|o| o.hits.hit_test(ev.position.0, ev.position.1));
                        if next_hover != self.hover {
                            self.hover = next_hover;
                            self.dirty_all = true;
                        }
                        if let Some(serial) = self.pointer_enter_serial {
                            let shape =
                                if self.hover.is_some() { Shape::Pointer } else { Shape::Default };
                            self.update_cursor_shape(serial, shape);
                        }
                    } else {
                        self.pointer_pos = None;
                        if self.hover.take().is_some() {
                            self.dirty_all = true;
                        }
                        if let Some(serial) = self.pointer_enter_serial {
                            self.update_cursor_shape(serial, Shape::Default);
                        }
                    }
                }
                PointerEventKind::Press { button: 0x110, .. } if on_primary => {
                    let (px, py) = self.pointer_pos.unwrap_or(ev.position);
                    self.handle_click(px, py, now);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        _: wp_cursor_shape_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &wp_cursor_shape_device_v1::WpCursorShapeDeviceV1,
        _: wp_cursor_shape_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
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
