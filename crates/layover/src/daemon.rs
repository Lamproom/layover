//! `layover daemon`: the I/O around `layover_core::state::Model`. It turns
//! idle notifications, socket requests and child exits into events, gathers
//! holds when a station is reached, and carries out the effects. Rules about
//! what happens when belong in the model, with a test.

use crate::dark;
use crate::greeter_sync;
use crate::log::log;
use crate::looker::{self, LockPids, Look};
use crate::wayland::{self, Screens};
use anyhow::{Context, Result, bail};
use layover_core::board::{BoardEvent, HackView};
use layover_core::config::{Config, DarkWith, Weight};
use layover_core::config_edit;
use layover_core::feeds::{self, Desk, Feed, LineUpdate, Reading};
use layover_core::holds::HoldSnapshot;
use layover_core::lamp::Lamp;
use layover_core::paths;
use layover_core::protocol::{Reply, Request};
use layover_core::session_lock;
use layover_core::span::MAX_DELAY;
use layover_core::state::{Effect, Event, Model, Phase, Station};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub(crate) use crate::desk::command_output;

pub enum Msg {
    Idled(Station),
    /// The idle probe fired: no input for `wayland::PROBE_SECS`.
    IdleProbe,
    Resumed,
    /// The compositor's own idle began or ended ([`Event::Quiet`]).
    Quiet(bool),
    /// Something asked for the screen to stay on (its name), or its
    /// connection closed (None), by connection.
    Inhibit(u64, Option<String>),
    WaylandGone(String),
    Request(Request, Sender<Reply>),
    /// A lamp subscriber, with an id for when it goes.
    Watch(u64, Sender<String>),
    /// A drawer subscribed, with an id for when it goes.
    Board(u64, Sender<String>),
    /// A drawer's socket closed.
    BoardGone(u64),
    /// A drawer opened (true) or closed (false).
    BoardVisible(u64, bool),
    SaverExited {
        pid: u32,
        status: String,
    },
    /// A tool's reading, or None when its feed ended, plus whether it came from Gantry.
    Feed(Feed, Option<Reading>, bool),
    /// Whether Gantry's `subscribe_lamps` stream is active (false means fallback mode).
    GantryMode(bool),
    /// The saver subscribed to the line.
    LineWatch(u64, Sender<String>),
    /// A lamp or line subscriber's socket closed.
    SubscriberGone(u64),
    /// Audition started (true) or its connection closed (false).
    Audition(bool),
    /// Whether the picture folder has pictures, from the thread that looks.
    Pictures(bool),
    /// What the looker read, for what and when it was asked.
    Looked {
        generation: u64,
        look: Look,
        holds: Option<HoldSnapshot>,
        locked: bool,
    },
    /// The lock came up, failed (and why), or ended because someone unlocked.
    LockUp,
    LockFailed(String),
    Unlocked,
    /// logind asked for the lock (`loginctl lock-session`).
    LockAsked,
    /// The machine is going to sleep, and waits for an answer.
    Sleep(Sender<()>),
    /// An output appeared.
    OutputAdded,
    /// The compositor refused to change an output's power.
    PowerFailed,
    /// An output's gamma ramp size arrived: the night light can tint it.
    GammaReady,
    /// An output refused the night light (by global name).
    GammaRefused(u32),
    /// Lineside's color picker opened (true) or closed.
    Picking(bool),
    /// How setting the monitors' brightness is going.
    Ddc(crate::brightness::Report),
}

const TICK: Duration = Duration::from_secs(5);
/// How often the holds are read while a drawer is connected.
const HOLDS_EVERY: Duration = Duration::from_secs(30);

/// How often the picture source is looked at while healthy or unconfigured.
const PICTURES_EVERY: Duration = Duration::from_secs(30 * 60);

/// How often the log is trimmed and the greeter's copy looked over.
const CHORES_EVERY: Duration = Duration::from_secs(30);

/// How long a saver told to stop gets before it is killed.
const STOP_WAIT: Duration = Duration::from_secs(3);

/// A subscriber that doesn't read for this long is dropped.
const WRITE_WAIT: Duration = Duration::from_secs(5);

/// The exit status when another daemon holds the socket (EX_TEMPFAIL).
pub const ALREADY_RUNNING: i32 = 75;

struct Daemon {
    cfg: Config,
    /// `layover.toml` as last read, and as last seen while it settles.
    cfg_read: Stamp,
    cfg_seen: Stamp,
    model: Model,
    screens: Screens,
    /// The compositor offers gamma control.
    gamma: bool,
    /// Lineside's picker is being watched for.
    picker_watched: bool,
    /// Who asked for the screen to stay on, by connection.
    inhibits: BTreeMap<u64, String>,
    greeter: Sender<greeter_sync::Sync>,
    /// Seconds since boot when the daemon started, suspend included.
    started: u64,
    exe: SelfExe,
    /// Asks the looker what holds the line.
    ask: Sender<(u64, Look)>,
    /// Goes up whenever input comes back: answers from before are stale.
    generation: u64,
    /// A board look is on its way.
    board_look: bool,
    lock: LockPids,
    /// `layover dark`, while it waits to darken the screens.
    dark_wait: Option<dark::Wait>,
    /// The sleep waiting for the lock.
    sleeping: Option<Sender<()>>,
    saver_pid: Option<u32>,
    /// When a saver told to stop is killed.
    stop_by: Option<Instant>,
    /// A saver was asked for while the last one was still stopping.
    start_wanted: bool,
    retry_at: Option<u64>,
    watchers: Vec<(u64, Sender<String>)>,
    last_lamp: Option<Lamp>,
    tx: Sender<Msg>,
    /// Layover turned the outputs off (standby, or a black that fell back
    /// to it), or found them off at start: waking must turn them on.
    powered_off: bool,
    /// The black dark fell back to standby once, and the log said why.
    warned_no_black: bool,
    /// Drawers subscribed to snapshots (one, normally).
    boards: Vec<(u64, Sender<String>)>,
    last_snapshot: String,
    /// A show waiting for a drawer that is starting.
    pending_board: Option<String>,
    board_started: Option<Instant>,
    saver_started: Option<Instant>,
    /// Unix seconds when the daemon started, for the history's clock.
    started_wall: u64,
    rotation: Vec<&'static layover_hacks::Hack>,
    /// Whether the picture folder had pictures when it was last looked at.
    pictures: bool,
    /// The `[saver]` the thread that looks works from.
    pictures_cfg: Sender<layover_core::config::Saver>,
    /// Each hack's wear key under this config: a wear test of another shader,
    /// renderer or care is stale.
    wear_keys: BTreeMap<&'static str, String>,
    /// Cached static hack metadata for board snapshots (rebuilt on weight changes).
    hack_views: Vec<HackView>,
    /// Gantry lamp subscriber or lazy fallback `<app> bar` child manager.
    feeds: crate::feeds::Manager,
    /// Where in the rotation the next run starts.
    next_at: usize,
    /// A hack you asked to start the next run.
    pinned: Option<&'static layover_hacks::Hack>,
    /// The order the running saver was given.
    run: Vec<&'static layover_hacks::Hack>,
    /// When the holds were last read for an open drawer.
    holds_read: Option<Instant>,
    /// Drawers that are open on screen: the holds are read only for them.
    boards_open: std::collections::HashSet<u64>,
    /// What each tool's lamp says, and all of it put together.
    readings: BTreeMap<Feed, Reading>,
    desk: Desk,
    /// Savers subscribed to the line, and the last update they got.
    line_watchers: Vec<(u64, Sender<String>)>,
    last_line: String,
    warm: crate::nightlight::NightLight,
    dimmer: crate::brightness::Dimmer,
}

/// Seconds since boot, suspend included, so a time kept through a sleep
/// still tells the hour it happened.
fn boot_secs() -> u64 {
    // SAFETY: clock_gettime writes only into our own struct.
    unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts);
        ts.tv_sec as u64
    }
}

/// When a file was last changed and how long it is; None without one.
type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(path: &std::path::Path) -> Stamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn wall_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// As much of the config as can be used, and what can't: a typo must not
/// cost the saver, the lock and the dark.
fn load_config() -> (Config, Vec<String>) {
    let (mut cfg, mut problems) = Config::load_or_salvage(&paths::config_file());
    if let Err(e) = layover_hacks::run_order(&cfg.saver) {
        problems.push(format!("[saver] {e}"));
        cfg.saver = Default::default();
    }
    (cfg, problems)
}

/// Says in the log what this config and this compositor mean together.
fn log_config(cfg: &Config, problems: &[String], idle: wayland::Idle, gamma: bool, power: bool) {
    for p in problems {
        log(&format!("config: {p}; that setting is not used"));
    }
    match idle {
        wayland::Idle::Input => {}
        wayland::Idle::OldProtocol => log(
            "the compositor has ext-idle-notify version 1 only: every idle inhibitor holds the line, holds.ignore can't apply",
        ),
        wayland::Idle::Unseen => log(
            "no Roadbed or Hyprland socket to read idle inhibitors from: every idle inhibitor holds the line, holds.ignore can't apply",
        ),
    }
    let black = cfg.line.dark_with == DarkWith::Black;
    let roadbed = dark::roadbed_here();
    if black && !gamma && !roadbed {
        log(
            "line.dark_with is \"black\" but the compositor has no wlr-gamma-control: the dark turns the screens off instead",
        );
    }
    if !power && !(black && gamma) {
        if !cfg.line.dark_command.is_empty() {
            log("no wlr-output-power-management: using line.dark_command and line.wake_command");
        } else if roadbed {
            log(
                "no wlr-output-power-management: asking Roadbed for atomic KMS solid-black OLED blanking",
            );
        } else if !black && dark::niri_here() {
            log("no wlr-output-power-management: asking niri to turn the screens off");
        } else {
            log(
                "the compositor has no wlr-output-power-management and line.dark_command is empty: Layover can't turn the screens off",
            );
        }
    }
    if cfg.warm.enabled && !gamma {
        log("the compositor has no wlr-gamma-control: the night light can't warm the screens");
    }
    for l in cfg.loosened() {
        log(&format!("looser than shipped: {l}"));
    }
    for n in cfg.notes().into_iter().chain(layover_hacks::unknown_ids(&cfg.saver)) {
        log(&format!("note: {n}"));
    }
}

/// The lamp's line about a config that is only partly used.
fn config_trouble(problems: &[String]) -> Option<String> {
    let first = problems.first()?;
    let more = match problems.len() {
        1 => String::new(),
        n => format!(" (and {} more)", n - 1),
    };
    Some(format!("Part of layover.toml is not used: {first}{more}. `layover check` lists it."))
}

/// This program, as it was when it started. An upgrade replaces the file
/// under a running daemon; what it starts must still be there, and be the
/// same build.
struct SelfExe {
    path: PathBuf,
    id: Option<(u64, u64)>,
}

impl SelfExe {
    fn new() -> Result<SelfExe> {
        let path = std::env::current_exe().context("finding my own binary")?;
        let id = std::fs::metadata(&path).ok().map(|m| (m.dev(), m.ino()));
        Ok(SelfExe { path, id })
    }

    /// The binary to run: the file, or the running image when the file has
    /// been replaced.
    fn program(&self) -> PathBuf {
        let now = std::fs::metadata(&self.path).ok().map(|m| (m.dev(), m.ino()));
        if now.is_some() && now == self.id { self.path.clone() } else { "/proc/self/exe".into() }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(self.program());
        c.arg0("layover");
        c
    }

    /// `layover-board` next to this binary, else by name.
    fn board(&self) -> PathBuf {
        self.path
            .parent()
            .map(|d| d.join("layover-board"))
            .filter(|p| p.exists())
            .unwrap_or_else(|| "layover-board".into())
    }
}

/// Runs the daemon.
pub fn run() -> Result<()> {
    let cfg_read = stamp(&paths::config_file());
    let (cfg, problems) = load_config();
    let socket = paths::socket();
    if let Some(dir) = socket.parent() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating {}", dir.display()))?;
    }
    if UnixStream::connect(&socket).is_ok() {
        // 75: one daemon is running, so this is not a failure to restart.
        eprintln!("layover: a daemon is already running ({})", socket.display());
        std::process::exit(ALREADY_RUNNING);
    }
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)
        .with_context(|| format!("listening on {}", socket.display()))?;

    let (tx, rx) = mpsc::channel();
    let (screens, offer) = wayland::start(&cfg, tx.clone())?;

    log(&format!("started: {} · {}", crate::VERSION, cfg.summary()));
    log_config(&cfg, &problems, offer.idle, offer.gamma, offer.output_power);

    spawn_listener(listener, tx.clone());
    let feeds = crate::feeds::Manager::start(&cfg.feeds, &tx);
    crate::logind::start(tx.clone());
    let lock = LockPids::default();
    let ask = looker::start(&cfg, lock.clone(), tx.clone());
    let rotation =
        layover_hacks::run_order_with(&cfg.saver, false).map_err(|e| anyhow::anyhow!(e))?;
    let pictures_cfg = watch_pictures(cfg.saver.clone(), tx.clone());
    let warm = crate::nightlight::NightLight::new(&cfg.warm, offer.gamma);
    let dimmer = crate::brightness::Dimmer::new(&cfg.brightness, &cfg.warm, tx.clone());
    let picker_watched = cfg.warm.enabled && offer.gamma;
    if picker_watched {
        crate::nightlight::watch_picker(tx.clone());
    }
    let wear_keys = wear_keys(&cfg.care);
    let hack_views = build_hack_views(&cfg.saver, &wear_keys);
    let mut d = Daemon {
        wear_keys,
        hack_views,
        feeds,
        model: Model::new(&cfg),
        cfg,
        cfg_read,
        cfg_seen: cfg_read,
        screens,
        gamma: offer.gamma,
        picker_watched,
        inhibits: BTreeMap::new(),
        greeter: greeter_sync::start(),
        started: boot_secs(),
        exe: SelfExe::new()?,
        ask,
        generation: 0,
        board_look: false,
        lock,
        dark_wait: None,
        sleeping: None,
        saver_pid: None,
        stop_by: None,
        start_wanted: false,
        retry_at: None,
        watchers: Vec::new(),
        last_lamp: None,
        tx,
        powered_off: offer.all_off,
        warned_no_black: false,
        boards: Vec::new(),
        last_snapshot: String::new(),
        pending_board: None,
        board_started: None,
        saver_started: None,
        started_wall: wall_secs(),
        rotation,
        pictures: false,
        pictures_cfg,
        next_at: 0,
        pinned: None,
        run: Vec::new(),
        holds_read: None,
        boards_open: Default::default(),
        readings: BTreeMap::new(),
        desk: Desk::default(),
        line_watchers: Vec::new(),
        last_line: String::new(),
        warm,
        dimmer,
    };
    d.model.set_unseen(offer.idle == wayland::Idle::Unseen);
    d.model.set_trouble("config", config_trouble(&problems));
    if offer.all_off {
        log("the screens were off when Layover started");
        d.step(Event::FoundDark);
    }
    d.look(Look::Lock);
    d.sync_greeter();
    d.serve(rx)
}

impl Daemon {
    fn now(&self) -> u64 {
        boot_secs().saturating_sub(self.started)
    }

    /// Ask the looker; the answer comes back as [`Msg::Looked`].
    fn look(&mut self, look: Look) {
        if matches!(look, Look::Board) {
            if self.board_look {
                return;
            }
            self.board_look = true;
        }
        let _ = self.ask.send((self.generation, look));
    }

    fn looked(&mut self, fresh: bool, look: Look, holds: Option<HoldSnapshot>, locked: bool) {
        let holds = holds.map(|mut h| {
            if self.cfg.holds.inhibitors {
                for app in self.inhibits.values() {
                    if !self.cfg.holds.ignore.contains(app) && !h.inhibitors.contains(app) {
                        h.inhibitors.push(app.clone());
                    }
                }
            }
            h.on_air = self.desk.on_air;
            h.meeting_soon = self.desk.meeting_soon;
            h
        });
        match (look, holds) {
            (Look::Station(station), Some(holds)) if fresh => {
                log(&format!("idle: {station:?} reached{}", describe_holds(&holds, locked)));
                self.step(Event::Reached { station, holds, locked });
            }
            (Look::Retry, Some(holds)) if fresh => self.step(Event::Retry { holds, locked }),
            (Look::Board, Some(holds)) => {
                self.board_look = false;
                self.holds_read = Some(Instant::now());
                self.step(Event::Holds { holds });
                self.step(Event::LockSeen { locked });
            }
            (Look::Lock, _) => self.step(Event::LockSeen { locked }),
            (Look::Now(reply), _) => {
                self.step(Event::LockSeen { locked });
                self.step(Event::Now);
                let refused = match self.model.phase() {
                    Phase::Saver => None,
                    Phase::Dark => Some("the screens are off"),
                    Phase::Active if self.model.locked() => Some("the session is locked"),
                    Phase::Active => Some("the saver could not start (see the daemon log)"),
                };
                let _ = reply.send(match refused {
                    None => Reply::Lamp(self.model.lamp()),
                    Some(why) => Reply::Error { error: why.into() },
                });
            }
            // Input came back since: what it was asked for is off.
            _ => {}
        }
    }

    fn serve(&mut self, rx: Receiver<Msg>) -> Result<()> {
        let mut next_tick = Instant::now() + TICK;
        let mut next_chores = Instant::now() + CHORES_EVERY;
        // Before the first wait, which can last a whole tick: at night the
        // screens are clear until this is sent.
        self.step_warm();
        self.dimmer.step(self.model.phase() == Phase::Dark);
        loop {
            let mut wait = next_tick.saturating_duration_since(Instant::now());
            if self.warm.moving() {
                wait = wait.min(Duration::from_millis(50));
            }
            if let Some(w) = &self.dark_wait {
                wait = wait.min(w.next().saturating_duration_since(Instant::now()));
            }
            match rx.recv_timeout(wait) {
                Ok(msg) => self.handle(msg)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("every sender is gone"),
            }
            match self.dark_wait.as_mut().map(|w| w.due(Instant::now())) {
                Some(dark::Due::Listen) => self.screens.listen_for_wake(),
                Some(dark::Due::Dark { listen }) => {
                    self.dark_wait = None;
                    // Before the dark, so no input falls between them.
                    if listen {
                        self.screens.listen_for_wake();
                    }
                    self.step(Event::Dark);
                }
                Some(dark::Due::Nothing) | None => {}
            }
            if Instant::now() >= next_tick {
                next_tick = Instant::now() + TICK;
                self.step(Event::Tick);
                if !self.boards_open.is_empty()
                    && self.holds_read.is_none_or(|t| t.elapsed() >= HOLDS_EVERY)
                {
                    self.look(Look::Board);
                }
                if let Some(at) = self.retry_at
                    && self.now() >= at
                {
                    self.retry_at = None;
                    self.look(Look::Retry);
                }
                if let Some(pid) = self.saver_pid
                    && self.stop_by.is_some_and(|by| Instant::now() >= by)
                {
                    self.stop_by = None;
                    log("the saver didn't stop when asked; killing it");
                    // SAFETY: plain signal to our own child.
                    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                }
                self.set_clock();
                self.watch_config();
                if Instant::now() >= next_chores {
                    next_chores = Instant::now() + CHORES_EVERY;
                    self.sync_greeter();
                    crate::log::trim();
                }
            }
            self.step_warm();
            self.dimmer.step(self.model.phase() == Phase::Dark);
            self.publish();
        }
    }

    /// The clock can jump (time sync after boot, a wrong clock put right):
    /// keep the history's hours on the wall's.
    fn set_clock(&mut self) {
        let started = wall_secs().saturating_sub(self.now());
        if started.abs_diff(self.started_wall) > 2 {
            self.started_wall = started;
        }
    }

    fn yard(&self) -> Option<Reading> {
        self.readings.get(&Feed::Switchyard).filter(|_| self.reads(Feed::Switchyard)).cloned()
    }

    fn sync_greeter(&self) {
        let _ = self.greeter.send(greeter_sync::Sync::All(Box::new(self.cfg.clone()), self.yard()));
    }

    /// Take a changed `layover.toml` once it has stopped changing and
    /// someone is at the desk: nothing that runs is pulled away.
    fn watch_config(&mut self) {
        let now = stamp(&paths::config_file());
        let settled = std::mem::replace(&mut self.cfg_seen, now) == now;
        if now == self.cfg_read
            || !settled
            || self.model.phase() != Phase::Active
            || self.model.locked()
            || self.model.locking()
            || self.saver_pid.is_some()
        {
            return;
        }
        self.cfg_read = now;
        let (cfg, problems) = load_config();
        self.model.set_trouble("config", config_trouble(&problems));
        if cfg == self.cfg {
            for p in &problems {
                log(&format!("config: {p}; that setting is not used"));
            }
            return;
        }
        self.take_config(cfg, &problems);
    }

    fn take_config(&mut self, cfg: Config, problems: &[String]) {
        log(&format!("layover.toml changed: {}", cfg.summary()));
        let old = std::mem::replace(&mut self.cfg, cfg);
        let cfg = &self.cfg;
        self.model.set_config(cfg);
        let idle = self.screens.arm(cfg);
        self.model.set_unseen(idle == wayland::Idle::Unseen);
        log_config(cfg, problems, idle, self.gamma, self.screens.has_power());
        self.warned_no_black = false;
        if cfg.holds != old.holds || cfg.line.lock_command != old.line.lock_command {
            // The old one ends once it has answered what it was asked.
            self.ask = looker::start(cfg, self.lock.clone(), self.tx.clone());
        }
        if cfg.feeds != old.feeds {
            self.feeds.set_config(&cfg.feeds);
        }
        if cfg.warm != old.warm {
            if self.warm.set_config(&cfg.warm) {
                self.screens.tint(None);
            }
            if cfg.warm.enabled && self.gamma && !self.picker_watched {
                self.picker_watched = true;
                crate::nightlight::watch_picker(self.tx.clone());
            }
        }
        if cfg.brightness != old.brightness || cfg.warm != old.warm {
            self.dimmer.set_config(&cfg.brightness, &cfg.warm);
        }
        if cfg.care != old.care {
            self.wear_keys = wear_keys(&cfg.care);
        }
        if cfg.saver != old.saver {
            let _ = self.pictures_cfg.send(cfg.saver.clone());
        }
        self.hack_views = build_hack_views(&self.cfg.saver, &self.wear_keys);
        self.refresh_rotation();
        self.recompute_desk();
        self.sync_greeter();
    }

    /// Whether the config wants `feed` read.
    fn reads(&self, feed: Feed) -> bool {
        !self.cfg.feeds.command(feed).is_empty()
    }

    /// Move the night light along and send the screens' color when it
    /// changed.
    fn step_warm(&mut self) {
        if let Some(tint) = self.warm.step()
            && !self.screens.tint(tint)
        {
            self.warm.refused();
        }
    }

    fn handle(&mut self, msg: Msg) -> Result<()> {
        match msg {
            Msg::Idled(station) => self.look(Look::Station(station)),
            Msg::Looked { generation, look, holds, locked } => {
                self.looked(generation == self.generation, look, holds, locked);
            }
            Msg::Resumed => {
                self.generation += 1;
                if self.dark_wait.take().is_some() {
                    log("input came back before the dark you asked for");
                }
                self.step(Event::Resumed);
                // Another notification may have heard this input first; left
                // alone, the wake would report a later one as a return.
                self.screens.cancel_wake();
                // Whoever came back may have unlocked the session since.
                if self.model.locked() {
                    self.look(Look::Lock);
                }
            }
            Msg::LockUp => self.locked(),
            Msg::LockFailed(why) => {
                log(&format!("the lock failed: {why}"));
                self.step(Event::LockFailed { why });
            }
            Msg::Unlocked => self.step(Event::LockSeen { locked: false }),
            Msg::LockAsked if !crate::logind::answers_lock(&self.cfg) => {}
            Msg::LockAsked => {
                log("logind asked for the lock");
                self.recheck_lock();
                self.step(Event::LockAsked { by: "logind" });
            }
            Msg::Sleep(done) if !crate::logind::locks_sleep(&self.cfg) => {
                let _ = done.send(());
            }
            Msg::Sleep(done) => {
                log("the machine is going to sleep");
                self.sleeping = Some(done);
                self.recheck_lock();
                self.step(Event::Sleep);
            }
            Msg::OutputAdded => {
                self.warm.resend(true);
                self.dimmer.output_added();
                self.screens.retry_tint();
                // An output that came back during a black dark goes black
                // as soon as its ramp size arrives.
                if self.screens.is_black() {
                    self.screens.send_gamma();
                }
                self.step(Event::OutputAdded);
            }
            Msg::GammaReady => {
                self.warm.resend(false);
                if self.screens.is_black() {
                    self.screens.send_gamma();
                }
            }
            Msg::GammaRefused(name) => {
                self.screens.drop_tint(name);
                self.warm.refused();
                // That output would stay lit through the dark.
                if self.screens.is_black() && !self.powered_off {
                    self.black_fell_back(
                        "an output refused the black (another program holds its gamma)",
                    );
                    let done = self.standby(false);
                    self.darkened(done);
                }
            }
            Msg::Quiet(on) => self.step(Event::Quiet { on }),
            Msg::Inhibit(id, app) => {
                let what = app.as_deref().or(self.inhibits.get(&id).map(String::as_str));
                log(&format!(
                    "{} {} the screen on",
                    what.unwrap_or("an app"),
                    if app.is_some() { "keeps" } else { "no longer keeps" }
                ));
                match app {
                    Some(app) => self.inhibits.insert(id, app),
                    None => self.inhibits.remove(&id),
                };
                // A station that waited for it needn't wait for the next look.
                if self.retry_at.is_some() {
                    self.retry_at = Some(self.now());
                }
                if !self.boards_open.is_empty() {
                    self.look(Look::Board);
                }
            }
            Msg::Picking(on) => self.warm.set_picking(on),
            Msg::Ddc(report) => self.dimmer.reported(report),
            Msg::PowerFailed => {
                log("the compositor refused to change an output's power");
                self.step(Event::OutputAdded);
            }
            Msg::IdleProbe => {
                let since = self.now().saturating_sub(crate::wayland::PROBE_SECS);
                self.step(Event::Idle { since });
            }
            Msg::WaylandGone(e) => bail!("lost the Wayland connection: {e}"),
            Msg::Pictures(any) => {
                if any != self.pictures {
                    log(if any {
                        "the picture folder has pictures: the picture hacks join the rotation"
                    } else {
                        "no pictures in the picture folder: the picture hacks sit out"
                    });
                    self.pictures = any;
                    self.refresh_rotation();
                }
            }
            Msg::Request(req, reply) => {
                let req = match req {
                    Request::Now => {
                        log("asked: Now");
                        self.look(Look::Now(reply));
                        return Ok(());
                    }
                    Request::Version => {
                        let version = crate::VERSION.to_string();
                        let _ = reply.send(Reply::Version { version });
                        return Ok(());
                    }
                    Request::Brightness { level, until_morning, auto } => {
                        let answer = match self.dimmer.ask(level, until_morning, auto) {
                            Ok(brightness) => Reply::Brightness { brightness },
                            Err(error) => Reply::Error { error },
                        };
                        let _ = reply.send(answer);
                        return Ok(());
                    }
                    other => other,
                };
                let done = match &req {
                    Request::Rotation { hack, weight } => Some(self.set_weight(hack, *weight)),
                    Request::Next { hack } => Some(self.set_next(hack.as_deref())),
                    Request::Dark { delay_ms } => {
                        log(&format!("asked: Dark in {delay_ms}ms"));
                        let delay = Duration::from_millis(*delay_ms).min(MAX_DELAY);
                        // The wait this replaces may listen already, and
                        // would hear this shortcut's keys being let go. In
                        // the dark it is what turns the screens back on.
                        if self.model.phase() != Phase::Dark {
                            self.screens.cancel_wake();
                        }
                        self.dark_wait = Some(dark::Wait::new(Instant::now(), delay));
                        Some(Ok(()))
                    }
                    Request::Lock => Some(self.lock_by_hand()),
                    Request::LockState { locked, pid } => {
                        self.lock_state(*locked, *pid);
                        Some(Ok(()))
                    }
                    Request::Picking { on } => {
                        self.warm.ask_picking(*on);
                        // Before the answer: the picker reads the screen next.
                        self.step_warm();
                        Some(Ok(()))
                    }
                    Request::Warm { on } => {
                        if self.warm.enabled() {
                            self.warm.set_off(!on);
                            Some(Ok(()))
                        } else {
                            Some(Err(anyhow::anyhow!(
                                "the night light is off in layover.toml (warm.enabled)"
                            )))
                        }
                    }
                    _ => None,
                };
                if let Some(result) = done {
                    let answer = match result {
                        Ok(()) => Reply::Lamp(self.model.lamp()),
                        Err(e) => Reply::Error { error: format!("{e:#}") },
                    };
                    let _ = reply.send(answer);
                    return Ok(());
                }
                let event = match req {
                    Request::Status
                    | Request::Version
                    | Request::Now
                    | Request::Brightness { .. }
                    | Request::Watch
                    | Request::Board
                    | Request::Line
                    | Request::Inhibit { .. }
                    | Request::Audition => None,
                    Request::Rotation { .. }
                    | Request::Next { .. }
                    | Request::Warm { .. }
                    | Request::Dark { .. }
                    | Request::Lock
                    | Request::LockState { .. }
                    | Request::Picking { .. } => None,
                    Request::Hold { secs } => Some(Event::Hold { secs }),
                    Request::Extend { secs } => Some(Event::Extend { secs }),
                    Request::Release => Some(Event::Release),
                    Request::Stop => Some(Event::Stop),
                    Request::Toggle { anchor } => {
                        self.look(Look::Board);
                        self.send_board(BoardEvent::Toggle { anchor });
                        None
                    }
                    Request::Show { anchor } => {
                        self.look(Look::Board);
                        self.send_board(BoardEvent::Show { anchor });
                        None
                    }
                    Request::Menu { anchor } => {
                        self.send_board(BoardEvent::Menu { anchor });
                        None
                    }
                };
                if let Some(e) = event {
                    log(&format!("asked: {e:?}"));
                    self.step(e);
                }
                let _ = reply.send(Reply::Lamp(self.model.lamp()));
            }
            Msg::Watch(id, sender) => {
                if sender.send(self.model.lamp().to_line()).is_ok() {
                    self.watchers.push((id, sender));
                }
            }
            Msg::SubscriberGone(id) => {
                self.watchers.retain(|(w, _)| *w != id);
                self.line_watchers.retain(|(w, _)| *w != id);
            }
            Msg::Board(id, sender) => {
                let snap = self.snapshot_line();
                let mut ok = sender.send(snap.clone()).is_ok();
                if let Some(p) = self.pending_board.take() {
                    ok &= sender.send(p).is_ok();
                }
                if ok {
                    self.last_snapshot = snap;
                    self.boards.push((id, sender));
                }
            }
            Msg::BoardGone(id) => {
                self.boards.retain(|(b, _)| *b != id);
                self.boards_open.remove(&id);
            }
            Msg::BoardVisible(id, open) => {
                if open {
                    if !self.boards.iter().any(|(b, _)| *b == id) {
                        return Ok(());
                    }
                    let snap = self.snapshot_line();
                    if let Some((_, tx)) = self.boards.iter().find(|(b, _)| *b == id) {
                        if tx.send(snap.clone()).is_ok() {
                            self.boards_open.insert(id);
                            self.last_snapshot = snap;
                            self.look(Look::Board);
                        } else {
                            self.boards.retain(|(b, _)| *b != id);
                            self.boards_open.remove(&id);
                        }
                    }
                } else {
                    self.boards_open.remove(&id);
                }
            }
            Msg::GantryMode(active) => {
                self.feeds.set_fallback(!active);
                self.readings.clear();
                self.recompute_desk();
            }
            Msg::Feed(feed, reading, from_gantry) => {
                if from_gantry != self.feeds.is_gantry() {
                    return Ok(());
                }
                if self.readings.get(&feed) == reading.as_ref() {
                    return Ok(());
                }
                match reading {
                    Some(r) => {
                        self.readings.insert(feed, r);
                    }
                    None => {
                        self.readings.remove(&feed);
                    }
                }
                if feed == Feed::Switchyard {
                    let _ = self.greeter.send(greeter_sync::Sync::Rail(self.yard()));
                }
                self.recompute_desk();
            }
            Msg::Audition(on) => {
                log(if on { "audition started" } else { "audition ended" });
                self.step(Event::Audition { on });
            }
            Msg::LineWatch(id, sender) => {
                if sender.send(self.line_update()).is_ok() {
                    self.line_watchers.push((id, sender));
                }
            }
            Msg::SaverExited { pid, status } => {
                if self.saver_pid == Some(pid) {
                    self.saver_pid = None;
                    if let Some(t) = self.saver_started.take() {
                        self.finish_run(t.elapsed().as_secs_f32());
                    }
                    self.stop_by = None;
                    log(&format!("saver exited: {status}"));
                    if std::mem::take(&mut self.start_wanted) {
                        self.start_saver();
                    } else {
                        self.feeds.set_saver_active(false);
                        self.step(Event::SaverExited);
                    }
                }
            }
        }
        Ok(())
    }

    /// The lock is up.
    fn locked(&mut self) {
        // The locker's pipe and its own word can both say so.
        if !self.model.locked() {
            log("the session is locked");
        }
        self.step(Event::LockConfirmed);
    }

    /// A lock that ended unseen must not keep the next one from starting:
    /// asking again costs nothing, `layover-lock` gives way to a running one.
    fn recheck_lock(&mut self) {
        if self.model.locked()
            && session_lock::is_own(&self.cfg.line.lock_command)
            && !looker::own_locked(&self.lock)
        {
            self.step(Event::LockSeen { locked: false });
        }
    }

    /// `layover lock`.
    fn lock_by_hand(&mut self) -> Result<()> {
        if self.cfg.line.lock_command.is_empty() {
            bail!("line.lock_command is empty, so there is nothing to lock with");
        }
        log("asked: Lock");
        self.recheck_lock();
        self.step(Event::LockAsked { by: "you" });
        Ok(())
    }

    /// `layover-lock` says it locked the session or let go of it, whoever
    /// started it.
    fn lock_state(&mut self, locked: bool, pid: u32) {
        let told = &self.lock.told;
        if locked {
            if !session_lock::is_running(pid) {
                return log(&format!("pid {pid} says it locked, but it is not layover-lock"));
            }
            told.store(pid, Ordering::Relaxed);
            self.locked();
        } else if told.compare_exchange(pid, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
            log("the session is unlocked");
            self.step(Event::LockSeen { locked: false });
        } else if told.load(Ordering::Relaxed) == 0 && self.model.locked() {
            // This daemon started under a locked session, so that locker
            // never told it that it locked. Its word alone could be wrong
            // (another lock may have the session): look.
            self.recheck_lock();
            if self.model.locked() {
                self.look(Look::Lock);
            } else {
                log("the session is unlocked");
            }
        }
    }

    /// Writes how often `id` comes up into the config and takes the new
    /// rotation. A change that would leave no hack in the rotation is
    /// refused before anything is written.
    fn set_weight(&mut self, id: &str, weight: Weight) -> Result<()> {
        if layover_hacks::find(id).is_none() {
            bail!("no hack called `{id}` (`layover hacks` lists them)");
        }
        let path = paths::config_file();
        let (text, cfg) = config_edit::plan_weight(&path, id, weight)?;
        let rotation = layover_hacks::run_order_with(&cfg.saver, self.pictures)
            .map_err(|e| anyhow::anyhow!(e))?;
        config_edit::write(&path, &text)?;
        log(&format!("rotation: {id} {}", weight.as_str()));
        let _ = self.pictures_cfg.send(cfg.saver.clone());
        self.cfg.saver = cfg.saver;
        self.hack_views = build_hack_views(&self.cfg.saver, &self.wear_keys);
        self.next_at %= rotation.len().max(1);
        self.rotation = rotation;
        Ok(())
    }

    /// Take the rotation for what the picture folder has now, keeping the
    /// hack that comes next. Waits for a run to end: the run's order is
    /// counted against the rotation it started from.
    fn refresh_rotation(&mut self) {
        if !self.run.is_empty() {
            return;
        }
        let Ok(rotation) = layover_hacks::run_order_with(&self.cfg.saver, self.pictures) else {
            return;
        };
        if rotation.iter().map(|h| h.id).eq(self.rotation.iter().map(|h| h.id)) {
            return;
        }
        // The next hack that is still in, from where the rotation stood.
        let n = self.rotation.len();
        let next = (0..n)
            .map(|i| self.rotation[(self.next_at + i) % n].id)
            .find_map(|id| rotation.iter().position(|h| h.id == id));
        self.next_at = next.unwrap_or(0);
        self.rotation = rotation;
    }

    /// The order of the next run: the hack you pinned, then the rotation
    /// from where the last run stopped.
    fn upcoming(&self) -> Vec<&'static layover_hacks::Hack> {
        let n = self.rotation.len();
        let mut out: Vec<_> = self.pinned.into_iter().collect();
        out.extend((0..n).map(|i| self.rotation[(self.next_at + i) % n]));
        out
    }

    /// A run ended `elapsed` seconds in: the next one starts after the last
    /// hack it showed, so every hack gets its turn across short runs.
    fn finish_run(&mut self, elapsed: f32) {
        let mut shown = layover_hacks::turns(&self.run, &self.cfg.care, elapsed);
        if !self.run.is_empty() {
            let mut ids: Vec<String> = Vec::new();
            for i in 0..shown {
                let id = self.run[i % self.run.len()].id;
                if ids.last().map(String::as_str) != Some(id) && ids.len() < 12 {
                    ids.push(id.into());
                }
            }
            self.model.attach_run(ids, elapsed as u64);
        }
        if self.pinned.take().is_some() {
            shown = shown.saturating_sub(1);
        }
        if !self.rotation.is_empty() {
            self.next_at = (self.next_at + shown) % self.rotation.len();
        }
        self.run.clear();
        self.refresh_rotation();
    }

    /// Pin `id` to start the next run, or with None skip the hack that
    /// would come next.
    fn set_next(&mut self, id: Option<&str>) -> Result<()> {
        match id {
            Some(id) => {
                let h = layover_hacks::find(id).ok_or_else(|| {
                    anyhow::anyhow!("no hack called `{id}` (`layover hacks` lists them)")
                })?;
                self.pinned = Some(h);
                log(&format!("next run starts with {id}"));
            }
            None => {
                if self.pinned.take().is_none() && !self.rotation.is_empty() {
                    self.next_at = (self.next_at + 1) % self.rotation.len();
                }
            }
        }
        Ok(())
    }

    fn recompute_desk(&mut self) {
        // Kept for every feed, so one turned on later shows at once: Gantry
        // only sends what changes.
        let read: BTreeMap<_, _> = self
            .readings
            .iter()
            .filter(|(f, _)| self.reads(**f))
            .map(|(f, r)| (*f, r.clone()))
            .collect();
        let desk = feeds::desk(&read, self.cfg.feeds.cheap);
        if desk.cheap != self.desk.cheap {
            log(&match &desk.cheap {
                Some(why) => format!("cheap mode: {why}"),
                None => "full rate again".into(),
            });
            self.step(Event::Cheap { why: desk.cheap.clone() });
        }
        self.desk = desk;
    }

    fn step(&mut self, event: Event) {
        let prev_phase = self.model.phase();
        let now = self.now();
        for effect in self.model.step(now, event) {
            self.apply(effect);
        }
        let new_phase = self.model.phase();
        // Keep hidden drawers informed when entering saver or dark so they yield thumbnails.
        if new_phase != prev_phase
            && matches!(new_phase, Phase::Saver | Phase::Dark)
            && !self.boards.is_empty()
        {
            self.push_boards();
        }
        // The lock is up, failed, or was never wanted: the sleep may go on.
        if !self.model.locking()
            && let Some(done) = self.sleeping.take()
        {
            let _ = done.send(());
        }
    }

    fn apply(&mut self, effect: Effect) {
        match effect {
            Effect::StartSaver => self.start_saver(),
            Effect::StopSaver => {
                self.start_wanted = false;
                if let Some(pid) = self.saver_pid {
                    // SAFETY: plain signal to our own child.
                    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
                    self.stop_by.get_or_insert_with(|| Instant::now() + STOP_WAIT);
                }
            }
            Effect::Lock => {
                log("locking");
                crate::locker::start(&self.cfg.line.lock_command, &self.lock.started, &self.tx);
            }
            Effect::ScreensOff => {
                log(if self.cfg.line.dark_with == DarkWith::Black {
                    "screens black"
                } else {
                    "screens off"
                });
                let done = self.power(false);
                self.darkened(done);
            }
            Effect::ScreensOn => {
                log("screens on");
                if let Err(why) = self.power(true) {
                    log(&format!("can't turn the screens on: {why}"));
                }
            }
            Effect::Retry { after } => self.retry_at = Some(self.now() + after),
        }
    }

    /// Tell the model how a dark went: one that failed must not count as dark.
    fn darkened(&mut self, done: Result<(), String>) {
        match done {
            Ok(()) => self.model.set_trouble("power", None),
            Err(why) => {
                log(&format!("the screens stay lit: {why}"));
                self.step(Event::DarkFailed { why });
            }
        }
    }

    /// Darken or wake the screens the way `line.dark_with` says, or say why
    /// nothing can.
    fn power(&mut self, on: bool) -> Result<(), String> {
        if self.cfg.line.dark_with == DarkWith::Black {
            if self.screens.black(!on) {
                // A standby from before (a fallback, or the screens found
                // off at start) still needs the outputs turned back on.
                if on && self.powered_off {
                    return self.standby(true);
                }
                return Ok(());
            }
            if !on && !dark::roadbed_here() {
                self.black_fell_back("the compositor has no wlr-gamma-control");
            }
        }
        self.standby(on)
    }

    /// Log, once per daemon, that a black dark turned the screens off.
    fn black_fell_back(&mut self, why: &str) {
        if !self.warned_no_black {
            log(&format!("{why}: the dark turns the screens off instead of showing black"));
            self.warned_no_black = true;
        }
    }

    /// Turn every output's power off or on, or run the dark or wake command,
    /// or ask Roadbed for atomic KMS solid-black OLED blanking, or ask niri
    /// (never where the dark is black: that says the monitor must not go to
    /// standby).
    fn standby(&mut self, on: bool) -> Result<(), String> {
        // Whatever stays lit has nothing to be woken from.
        let was_off = std::mem::replace(&mut self.powered_off, false);
        let line = &self.cfg.line;
        if !self.screens.set(on) {
            let (cmd, what) = if on {
                (&line.wake_command, "wake_command")
            } else {
                (&line.dark_command, "dark_command")
            };
            if !cmd.is_empty() {
                spawn_detached(cmd)
                    .map_err(|e| format!("line.{what} (`{}`) can't run: {e}", cmd[0]))?;
            } else if dark::roadbed_here() {
                dark::roadbed_power(on).map_err(|e| format!("roadbed can't be asked: {e:#}"))?;
            } else if line.dark_with != DarkWith::Black && dark::niri_here() {
                dark::niri_power(on).map_err(|e| format!("niri can't be asked: {e}"))?;
            } else if !on {
                return Err("the compositor has no output power management and \
                            line.dark_command is empty"
                    .into());
            } else if was_off {
                return Err("line.wake_command is empty".into());
            }
        }
        self.powered_off = !on;
        Ok(())
    }

    fn start_saver(&mut self) {
        if self.saver_pid.is_some() {
            // The last one is still stopping; its exit starts the next.
            self.start_wanted = true;
            return;
        }
        let (out, err) = crate::log::child_output();
        self.run = self.upcoming();
        let mut cmd = self.exe.command();
        cmd.arg("saver").stdin(Stdio::null()).stdout(out).stderr(err);
        for h in &self.run {
            cmd.args(["--hack", h.id]);
        }
        // SAFETY: prctl only; the saver dies with the daemon.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        match cmd.spawn() {
            Ok(mut child) => {
                let pid = child.id();
                log(&format!("saver started (pid {pid})"));
                self.saver_pid = Some(pid);
                self.saver_started = Some(Instant::now());
                self.feeds.set_saver_active(true);
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let status = match child.wait() {
                        Ok(s) => s.to_string(),
                        Err(e) => e.to_string(),
                    };
                    let _ = tx.send(Msg::SaverExited { pid, status });
                });
            }
            Err(e) => {
                log(&format!("can't start the saver: {e}"));
                self.feeds.set_saver_active(false);
                self.step(Event::SaverExited);
            }
        }
    }

    fn line_update(&self) -> String {
        let update =
            LineUpdate { rows: self.desk.rows.clone(), cheap: self.model.cheap().is_some() };
        serde_json::to_string(&update).expect("a line update is plain data")
    }

    fn publish(&mut self) {
        if !self.line_watchers.is_empty() {
            let line = self.line_update();
            if line != self.last_line {
                self.line_watchers.retain(|(_, w)| w.send(line.clone()).is_ok());
                self.last_line = line;
            }
        }
        let lamp = self.model.lamp();
        if self.last_lamp.as_ref() != Some(&lamp) {
            let line = lamp.to_line();
            self.watchers.retain(|(_, w)| w.send(line.clone()).is_ok());
            self.last_lamp = Some(lamp);
        }
        if !self.boards_open.is_empty() {
            let snap = self.snapshot_line();
            if snap != self.last_snapshot {
                self.retain_boards(|b| b.send(snap.clone()).is_ok());
                self.last_snapshot = snap;
            }
        }
    }

    fn retain_boards(&mut self, mut keep: impl FnMut(&Sender<String>) -> bool) {
        let open = &mut self.boards_open;
        self.boards.retain(|(id, tx)| {
            let alive = keep(tx);
            if !alive {
                open.remove(id);
            }
            alive
        });
    }

    fn push_boards(&mut self) {
        if self.boards.is_empty() {
            return;
        }
        let snap = self.snapshot_line();
        self.retain_boards(|b| b.send(snap.clone()).is_ok());
        self.last_snapshot = snap;
    }

    fn snapshot_line(&self) -> String {
        let started = self.started_wall;
        let clock = move |at: u64| crate::log::clock_at(started + at);
        let hack = self.saver_started.filter(|_| !self.run.is_empty()).map(|t| {
            let (h, _) =
                layover_hacks::showing(&self.run, &self.cfg.care, t.elapsed().as_secs_f32());
            h.name.to_string()
        });
        let up_next = self.upcoming().iter().take(4).map(|h| h.id.to_string()).collect();
        let hacks = self.hack_views.clone();
        let midnight = crate::log::midnight_at(started + self.now()) as i64 - started as i64;
        let mut snapshot = self.model.snapshot(&clock, hack, hacks, up_next, midnight);
        snapshot.warm = self.warm.view();
        snapshot.brightness = self.dimmer.view();
        serde_json::to_string(&BoardEvent::Snapshot { snapshot: Box::new(snapshot) })
            .expect("a snapshot is plain data")
    }

    /// Delivers a show or toggle to the drawer, starting it when none is
    /// connected.
    fn send_board(&mut self, ev: BoardEvent) {
        self.push_boards();
        let line = serde_json::to_string(&ev).expect("an event is plain data");
        self.retain_boards(|b| b.send(line.clone()).is_ok());
        if !self.boards.is_empty() {
            return;
        }
        let show = match ev {
            BoardEvent::Toggle { anchor } | BoardEvent::Show { anchor } => {
                BoardEvent::Show { anchor }
            }
            BoardEvent::Menu { anchor } => BoardEvent::Menu { anchor },
            _ => return,
        };
        self.pending_board = Some(serde_json::to_string(&show).expect("an event is plain data"));
        if self.board_started.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.board_started = Some(Instant::now());
            spawn_board(self.exe.board());
        }
    }
}

/// Starts `layover-board`.
fn spawn_board(bin: PathBuf) {
    let mut cmd = Command::new(&bin);
    cmd.stdin(Stdio::null());
    if let Some(dir) = paths::board_log().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(paths::board_log())
        && let Ok(f2) = f.try_clone()
    {
        cmd.stdout(f).stderr(f2);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            log("drawer started");
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => log(&format!("can't start {}: {e}", bin.display())),
    }
}

fn describe_holds(h: &HoldSnapshot, locked: bool) -> String {
    let mut parts = Vec::new();
    if !h.inhibitors.is_empty() {
        parts.push(format!("inhibitors: {}", h.inhibitors.join(", ")));
    }
    if h.audio {
        parts.push("audio playing".into());
    }
    if h.mic {
        parts.push("mic recording".into());
    }
    if h.on_air {
        parts.push("Logbook on air".into());
    }
    if h.meeting_soon {
        parts.push("meeting soon".into());
    }
    if locked {
        parts.push("locked".into());
    }
    if parts.is_empty() { String::new() } else { format!(" ({})", parts.join("; ")) }
}

/// Run a program and forget it, in its own session.
pub(crate) fn spawn_detached(cmd: &[String]) -> std::io::Result<()> {
    let Some((prog, args)) = cmd.split_first() else { return Ok(()) };
    let path = crate::feeds::resolve(prog).unwrap_or_else(|| prog.into());
    let mut c = Command::new(path);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid only.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = c.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Each hack's wear key under this care.
fn wear_keys(care: &layover_core::config::Care) -> BTreeMap<&'static str, String> {
    layover_hacks::HACKS.iter().map(|h| (h.id, layover_hacks::wear::key(h, care))).collect()
}

fn build_hack_views(
    saver: &layover_core::config::Saver,
    wear_keys: &BTreeMap<&'static str, String>,
) -> Vec<HackView> {
    layover_hacks::HACKS
        .iter()
        .map(|h| {
            let (about, credit) = layover_core::board::split_about(h.about);
            HackView {
                id: h.id.into(),
                name: h.name.into(),
                about,
                credit,
                weight: saver.weight(h.id),
                kind: layover_hacks::kind(h).into(),
                wear_key: wear_keys.get(h.id).cloned().unwrap_or_default(),
            }
        })
        .collect()
}

/// Looks at the picture source on a thread of its own: it may be a share or
/// an Immich server, and a slow or absent one must never hold up the idle line.
/// Another `[saver]` sent to it is looked at right away.
fn watch_pictures(
    mut saver: layover_core::config::Saver,
    tx: Sender<Msg>,
) -> Sender<layover_core::config::Saver> {
    let (change, changed) = mpsc::channel();
    std::thread::spawn(move || {
        let mut probe = layover_hacks::immich::Probe::new();
        let mut failures = 0u32;
        loop {
            let (any, has_source) = if saver.immich.is_configured() {
                (probe.check(&saver.immich).unwrap_or(false), true)
            } else if saver.images_dir().is_some() {
                (layover_hacks::pictures::available(&saver), true)
            } else {
                (false, false)
            };
            if tx.send(Msg::Pictures(any)).is_err() {
                return;
            }
            let delay = if any || !has_source {
                failures = 0;
                PICTURES_EVERY
            } else {
                let d = layover_hacks::immich::backoff_delay(failures);
                failures = failures.saturating_add(1);
                d
            };
            match changed.recv_timeout(delay) {
                Ok(s) => {
                    saver = changed.try_iter().last().unwrap_or(s);
                    failures = 0;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
    change
}

/// What asked for the screen to stay on, as the lamp and the log name it.
fn app_name(app: &str) -> String {
    let name: String = app.chars().filter(|c| !c.is_control()).take(64).collect();
    match name.trim() {
        "" => "An app".into(),
        n => n.into(),
    }
}

/// A number for a connection the daemon keeps track of.
fn next_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Returns once the other side closes the connection.
fn wait_closed(stream: &UnixStream) -> Result<()> {
    let mut buf = [0u8; 64];
    let mut r = stream.try_clone()?;
    while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
    Ok(())
}

fn spawn_listener(listener: UnixListener, tx: Sender<Msg>) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let _ = serve_client(stream, tx);
            });
        }
    });
}

fn serve_client(stream: UnixStream, tx: Sender<Msg>) -> Result<()> {
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let reply = Reply::Error { error: format!("not a request: {e}") };
                writeln!(writer, "{}", serde_json::to_string(&reply)?)?;
                continue;
            }
        };
        if req == Request::Watch || req == Request::Board || req == Request::Line {
            let id = next_id();
            let (wtx, wrx) = mpsc::channel();
            let board = req == Request::Board;
            tx.send(match req {
                Request::Watch => Msg::Watch(id, wtx),
                Request::Line => Msg::LineWatch(id, wtx),
                _ => Msg::Board(id, wtx),
            })?;
            // A subscriber that closed its socket must go at once: a toggle
            // handed to a drawer that left would be lost until a write
            // failed, and a line that never changes is never written.
            let probe = BufReader::new(writer.try_clone()?);
            let gone = tx.clone();
            std::thread::spawn(move || {
                for line in probe.lines() {
                    let Ok(line) = line else { break };
                    // The drawer says when it opens and closes on the same
                    // socket: `{"visible":true}`.
                    if board
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                        && let Some(open) = v.get("visible").and_then(|o| o.as_bool())
                    {
                        let _ = gone.send(Msg::BoardVisible(id, open));
                    }
                }
                let _ = gone.send(if board { Msg::BoardGone(id) } else { Msg::SubscriberGone(id) });
            });
            writer.set_write_timeout(Some(WRITE_WAIT))?;
            for lamp in wrx {
                if writeln!(writer, "{lamp}").and_then(|()| writer.flush()).is_err() {
                    break;
                }
            }
            // Ends the reader above too.
            let _ = writer.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
        if req == Request::Audition {
            // Held until the audition's connection closes.
            tx.send(Msg::Audition(true))?;
            wait_closed(&writer)?;
            tx.send(Msg::Audition(false))?;
            return Ok(());
        }
        if let Request::Inhibit { app } = &req {
            let id = next_id();
            tx.send(Msg::Inhibit(id, Some(app_name(app))))?;
            let answer = answer(Request::Status, &tx, &mut writer);
            let closed = answer.and_then(|()| wait_closed(&writer));
            tx.send(Msg::Inhibit(id, None))?;
            return closed;
        }
        answer(req, &tx, &mut writer)?;
    }
    Ok(())
}

/// Hands a request to the daemon and writes its answer.
fn answer(req: Request, tx: &Sender<Msg>, writer: &mut UnixStream) -> Result<()> {
    let (rtx, rrx) = mpsc::channel();
    tx.send(Msg::Request(req, rtx))?;
    let reply = rrx.recv_timeout(Duration::from_secs(10))?;
    writeln!(writer, "{}", serde_json::to_string(&reply)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_that_keeps_the_screen_on_has_a_plain_name() {
        assert_eq!(app_name(" mpv\n"), "mpv");
        assert_eq!(app_name("\u{1b}\t"), "An app");
        assert_eq!(app_name(&"x".repeat(200)).len(), 64);
    }
}
