//! `layover-greeter` Wayland app:
//! - `Layer::Background` renders `layover-hacks` via `wgpu` across every output
//!   as one continuous canvas (e.g. 32:9 across `DP-3` + `DP-2`), falling back
//!   cleanly to `#000000` or dimmed Daypress `plate.png` if Vulkan fails.
//! - `Layer::Top` renders shared `layover-ui` on CPU `wl_shm` Cairo so it is
//!   pixel-for-pixel identical to `layover-lock`, plus the Session & Recovery
//!   picker drawer.
//! - Zero compositor-specific IPC: pure standard Wayland protocols only.

use crate::greetd::{self, GreetdEvent};
use crate::idle::ScreenDark;
use crate::say;
use crate::{sessions, users};
use anyhow::{Context, Result, anyhow};
use layover_core::config::DarkWith;
use layover_core::greeter::{BackdropMode, GreeterDropConfig, read_text_bounded};
use layover_core::paths;
use layover_core::span::Span;
use layover_hacks::gpu::{self, Gpu};
use layover_hacks::renderer::{CareSettings, Frame, Placement, Renderer};
use layover_ui::plate::BackdropImage;
use layover_ui::power::{GuardOutcome, PowerAction, PowerGuard};
use layover_ui::prompt::{self, AuthState, Key, Prompt};
use layover_ui::render::{
    self, BufferSize, Detail, DrawerMode, HitTarget, IdleStage, LayoutHits, RenderInput,
    SessionChoice,
};
use layover_ui::telemetry::RailState;
use layover_ui::theme::UiTheme;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputInfo, OutputState},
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
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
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
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1, zwlr_gamma_control_v1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1, zwlr_output_power_v1,
};
use zeroize::{Zeroize, Zeroizing};

const FRAME_WAIT: Duration = Duration::from_millis(250);
const RAIL_REFRESH: Duration = Duration::from_secs(5);
const GPU_FRAME_INTERVAL: Duration = Duration::from_millis(33);
const CURSOR_HIDE_AFTER: Duration = Duration::from_secs(3);

/// Headless screenshot helper (`layover-greeter --shot <out.png> [--state <name>]`).
pub fn shot_cmd(args: &[String]) -> i32 {
    let Some(out_path) = args.first() else {
        say(
            "usage: layover-greeter --shot <out.png> [--state idle|touch|checking|failed|lockout|sessions|power|dimmed]",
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
    let drop_dir = paths::greeter_dir();
    let drop_cfg = load_drop_config(&drop_dir);
    let theme = UiTheme::load(Some(&drop_dir.join("theme.json")));
    let (session_list, selected_session) = sessions::discover(&drop_cfg.default_session);
    let (user_list, user_idx) = users::list_users(&drop_cfg.default_user);
    let user = user_list.get(user_idx).map(String::as_str).unwrap_or("nate");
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
        "sessions" => drawer = DrawerMode::Sessions,
        "power" => {
            drawer = DrawerMode::Power;
            power_confirm = Some((PowerAction::Reboot, 5));
        }
        "dimmed" => idle_stage = IdleStage::Dimmed,
        _ => prompt.password.insert("1234567890"),
    }
    let rail = RailState::sample(Some(&drop_dir.join("signal-rail.json")));
    let plate = (drop_cfg.backdrop == BackdropMode::Daypress)
        .then(|| BackdropImage::load_png(&drop_dir.join("plate.png"), 1.0, 1.0).ok())
        .flatten();
    let host = hostname();
    let (time, date, minute) = render::local_clock();
    let pv = prompt.view();
    let mode_tag = mode_label(&drop_cfg.backdrop, &drop_cfg.hack);
    let input = RenderInput {
        is_primary: true,
        transparent_bg: false,
        backdrop: plate.as_ref(),
        backdrop_crop: None,
        theme: &theme,
        host: &host,
        user,
        can_switch_user: user_list.len() > 1,
        mode_tag: &mode_tag,
        time,
        date: &date,
        minute,
        now,
        prompt: &pv,
        idle_stage,
        rail: drop_cfg.show_rail.then_some(&rail),
        show_sessions: true,
        sessions: &session_list,
        selected_session,
        allow_power: true,
        drawer,
        power_confirm,
        yubikey_available: true,
        hover: None,
        wake_hint: "Press any key or move pointer to sign in",
    };
    match render::render_to_png(Path::new(out_path), (1280, 720), &input) {
        Ok(()) => 0,
        Err(e) => {
            say(&format!("shot failed: {e:#}"));
            1
        }
    }
}

struct Out {
    // Dropped before `bg_layer` so wgpu surface never outlives wl_surface.
    gpu_surface: Option<wgpu::Surface<'static>>,
    bg_format: Option<wgpu::TextureFormat>,
    bg_layer: Option<LayerSurface>,
    ui_layer: LayerSurface,
    output: wl_output::WlOutput,
    global_name: u32,
    logical: [i32; 4],
    ui_size: Option<(u32, u32)>,
    bg_size: [u32; 2],
    scale: u32,
    ui_dirty: bool,
    ui_waiting: Option<Instant>,
    hits: LayoutHits,
}

struct App {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    pool: SlotPool,
    conn: Connection,
    qh: QueueHandle<App>,
    dark: ScreenDark<App>,

    instance: wgpu::Instance,
    gpu: Option<Gpu>,
    renderer: Option<Renderer>,
    hack: &'static layover_hacks::Hack,
    care: CareSettings,
    gpu_enabled: bool,
    gpu_failed: bool,
    gpu_started: Instant,
    last_gpu_frame: Instant,
    seed: f32,
    canvas: [f32; 2],
    origin: [i32; 2],

    drop_dir: PathBuf,
    cfg: GreeterDropConfig,
    theme: UiTheme,
    host: String,
    mode_tag: String,
    plate: Option<BackdropImage>,
    rail: RailState,
    last_rail: Instant,

    outs: Vec<Out>,
    keyboards: Vec<(wl_seat::WlSeat, wl_keyboard::WlKeyboard)>,
    pointers: Vec<(
        wl_seat::WlSeat,
        wl_pointer::WlPointer,
        Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    )>,
    cursor_shape_mgr: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,

    users: Vec<String>,
    user_idx: usize,
    sessions: Vec<SessionChoice>,
    session_idx: usize,
    /// The picked session's command and environment, as a login under way
    /// reads it once it is let in.
    chosen: Arc<Mutex<(Vec<String>, Vec<String>)>>,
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
    screens_dark: bool,

    yubikey_available: bool,
    greetd_sock: PathBuf,
    greetd_tx: channel::Sender<(u64, GreetdEvent)>,
    active_attempt: u64,
    auth_in_flight: bool,
    pending_pw_tx: Option<std::sync::mpsc::Sender<Option<Zeroizing<Vec<u8>>>>>,
    started: bool,
    dirty_all: bool,
    detail: Detail,
    last_minute: u64,
    last_lockout_sec: Option<u64>,
    last_power_sec: Option<u64>,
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

pub fn run(mock_sock: Option<PathBuf>) -> Result<i32> {
    harden();
    let greetd_sock = mock_sock
        .or_else(|| std::env::var_os("GREETD_SOCK").map(PathBuf::from))
        .ok_or_else(|| anyhow!("GREETD_SOCK is not set (use --mock-greetd <sock> for testing)"))?;

    let drop_dir = paths::greeter_dir();
    let cfg = load_drop_config(&drop_dir);
    let theme = UiTheme::load(Some(&drop_dir.join("theme.json")));
    let plate = (cfg.backdrop == BackdropMode::Daypress)
        .then(|| BackdropImage::load_png(&drop_dir.join("plate.png"), 1.0, 1.0).ok())
        .flatten();
    let (users, user_idx) = users::list_users(&cfg.default_user);
    let (sessions, session_idx) = sessions::discover(&cfg.default_session);
    let hack = layover_hacks::find(&cfg.hack)
        .filter(|h| h.pictures.is_none())
        .or_else(|| layover_hacks::find("night-mail"))
        .or_else(|| layover_hacks::HACKS.iter().find(|h| h.pictures.is_none()))
        .ok_or_else(|| anyhow!("no procedural hack available"))?;

    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<App>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();
    let compositor =
        CompositorState::bind(&globals, &qh).context("compositor has no wl_compositor")?;
    let layer_shell =
        LayerShell::bind(&globals, &qh).context("compositor has no zwlr_layer_shell_v1")?;
    let shm = Shm::bind(&globals, &qh).context("compositor has no wl_shm")?;
    let pool = SlotPool::new(4096, &shm).context("shared memory")?;
    let mut dark = ScreenDark::default();
    dark.gamma_mgr = globals
        .bind::<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    dark.power_mgr = globals
        .bind::<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let cursor_shape_mgr = globals
        .bind::<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1, _, _>(&qh, 1..=1, ())
        .ok();
    let yubikey_available = layover_core::greeter::pam_has_u2f(Path::new("/etc/pam.d/greetd"));

    let (greetd_tx, greetd_rx) = channel::channel();
    let now = Instant::now();
    let (_, _, minute) = render::local_clock();
    let gpu_enabled = cfg.backdrop == BackdropMode::Hack;

    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        compositor,
        layer_shell,
        shm,
        pool,
        conn: conn.clone(),
        qh: qh.clone(),
        dark,
        instance: gpu::instance(),
        gpu: None,
        renderer: None,
        hack,
        care: CareSettings::from_config(&cfg.care),
        gpu_enabled,
        gpu_failed: false,
        gpu_started: now,
        last_gpu_frame: now,
        seed: (std::process::id() as f32 * 0.173).fract(),
        canvas: [1.0, 1.0],
        origin: [0, 0],
        host: hostname(),
        mode_tag: mode_label(&cfg.backdrop, &cfg.hack),
        rail: RailState::sample(Some(&drop_dir.join("signal-rail.json"))),
        last_rail: now,
        drop_dir,
        cfg,
        theme,
        plate,
        outs: Vec::new(),
        keyboards: Vec::new(),
        pointers: Vec::new(),
        cursor_shape_mgr,
        users,
        user_idx,
        sessions,
        session_idx,
        chosen: Default::default(),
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
        screens_dark: false,
        yubikey_available,
        greetd_sock,
        greetd_tx,
        active_attempt: 0,
        auth_in_flight: false,
        pending_pw_tx: None,
        started: false,
        dirty_all: true,
        detail: match catch_unwind(render::has_fonts) {
            Ok(true) => Detail::Full,
            _ => Detail::Shapes,
        },
        last_minute: minute,
        last_lockout_sec: None,
        last_power_sec: None,
    };

    queue.roundtrip(&mut app).context("talking to compositor")?;
    queue.roundtrip(&mut app).context("talking to compositor")?;

    let initial: Vec<_> = app.outputs.outputs().collect();
    for out in initial {
        app.add_output(out);
    }
    app.update_layout_bounds();

    let mut events: EventLoop<App> = EventLoop::try_new().context("creating event loop")?;
    WaylandSource::new(conn.clone(), queue)
        .insert(events.handle())
        .map_err(|e| anyhow!("watching Wayland socket: {e}"))?;
    events
        .handle()
        .insert_source(greetd_rx, |ev, _, app: &mut App| {
            if let ChannelEvent::Msg((attempt, msg)) = ev {
                app.handle_greetd(attempt, msg);
            }
        })
        .map_err(|e| anyhow!("watching greetd events: {e}"))?;

    let _ = conn.flush();
    while !app.started {
        app.tick();
        if app.started {
            break;
        }
        let wait = app.next_wait();
        if let Err(e) = events.dispatch(Some(wait), &mut app) {
            if conn.roundtrip().is_err() {
                return Err(anyhow!("lost compositor: {e}"));
            }
            say(&format!("event loop: {e}"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    // Drop wgpu surfaces before layer surfaces tear down.
    for o in &mut app.outs {
        o.gpu_surface = None;
    }
    let _ = app.set_dark(false);
    Ok(0)
}

impl App {
    fn current_user(&self) -> &str {
        self.users.get(self.user_idx).map(String::as_str).unwrap_or("root")
    }

    fn current_session(&self) -> Option<&SessionChoice> {
        self.sessions.get(self.session_idx)
    }

    fn primary_index(&self) -> usize {
        self.outs
            .iter()
            .enumerate()
            .min_by_key(|(_, o)| (o.logical[0], o.logical[1]))
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn add_output(&mut self, output: wl_output::WlOutput) {
        if self.outs.iter().any(|o| o.output == output) {
            return;
        }
        let global_name = output.id().protocol_id();
        let (logical, scale) = self
            .outputs
            .info(&output)
            .map(|i| {
                let sc = i.scale_factor.clamp(1, 8) as u32;
                (output_logical(i), sc)
            })
            .unwrap_or(([0, 0, 1920, 1080], 1));
        let _is_first = self.outs.is_empty();

        let bg_layer = if self.gpu_enabled && !self.gpu_failed {
            let s = self.compositor.create_surface(&self.qh);
            let l = self.layer_shell.create_layer_surface(
                &self.qh,
                s,
                Layer::Background,
                Some("layover-greeter-bg"),
                Some(&output),
            );
            l.set_anchor(Anchor::all());
            l.set_exclusive_zone(-1);
            l.set_keyboard_interactivity(KeyboardInteractivity::None);
            l.set_size(0, 0);
            l.wl_surface().set_buffer_scale(scale as i32);
            l.commit();
            Some(l)
        } else {
            None
        };

        let ui_surface = self.compositor.create_surface(&self.qh);
        let ui_layer = self.layer_shell.create_layer_surface(
            &self.qh,
            ui_surface,
            Layer::Top,
            Some("layover-greeter"),
            Some(&output),
        );
        ui_layer.set_anchor(Anchor::all());
        ui_layer.set_exclusive_zone(-1);
        // Set Exclusive on every output so Niri delivers keyboard input
        // regardless of which monitor starts focused or is clicked.
        ui_layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        ui_layer.commit();

        self.outs.push(Out {
            gpu_surface: None,
            bg_format: None,
            bg_layer,
            ui_layer,
            output,
            global_name,
            logical,
            ui_size: None,
            bg_size: [0, 0],
            scale,
            ui_dirty: true,
            ui_waiting: None,
            hits: LayoutHits::default(),
        });
        self.update_primary_keyboard();
    }

    fn update_primary_keyboard(&self) {
        for o in &self.outs {
            o.ui_layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            o.ui_layer.commit();
        }
    }

    fn rects(&self) -> Vec<[f32; 4]> {
        self.outs
            .iter()
            .map(|o| {
                [
                    (o.logical[0] - self.origin[0]) as f32,
                    (o.logical[1] - self.origin[1]) as f32,
                    o.logical[2].max(1) as f32,
                    o.logical[3].max(1) as f32,
                ]
            })
            .collect()
    }

    fn offscreen_size(&self) -> [u32; 2] {
        [
            (self.canvas[0] * 0.5).round().max(1.0) as u32,
            (self.canvas[1] * 0.5).round().max(1.0) as u32,
        ]
    }

    fn update_layout_bounds(&mut self) {
        if self.outs.is_empty() {
            return;
        }
        let min_x = self.outs.iter().map(|o| o.logical[0]).min().unwrap_or(0);
        let min_y = self.outs.iter().map(|o| o.logical[1]).min().unwrap_or(0);
        let max_x = self.outs.iter().map(|o| o.logical[0] + o.logical[2]).max().unwrap_or(1920);
        let max_y = self.outs.iter().map(|o| o.logical[1] + o.logical[3]).max().unwrap_or(1080);
        self.origin = [min_x, min_y];
        self.canvas = [(max_x - min_x).max(1) as f32, (max_y - min_y).max(1) as f32];
        let off = self.offscreen_size();
        let rects = self.rects();
        if let Some(renderer) = &mut self.renderer {
            renderer.resize(self.canvas, off);
            renderer.set_outputs(&rects);
        }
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

    fn handle_greetd(&mut self, attempt: u64, ev: GreetdEvent) {
        if attempt != self.active_attempt {
            return;
        }
        let now = Instant::now();
        match ev {
            GreetdEvent::TouchCue(msg) => {
                self.prompt.begin_touch_key(msg);
                self.idle_stage = IdleStage::Active;
                self.wake_outputs();
            }
            GreetdEvent::Info(msg) => self.prompt.heard_info(&msg),
            GreetdEvent::Error(msg) => self.prompt.failed(&msg, now),
            GreetdEvent::NeedPassword(msg) => {
                self.prompt.need_password(msg);
                self.idle_stage = IdleStage::Active;
                self.wake_outputs();
            }
            GreetdEvent::AskSecret(_) => {
                self.auth_in_flight = false;
                self.pending_pw_tx = None;
                self.prompt.reset_idle();
            }
            GreetdEvent::AskVisible(msg) => {
                self.auth_in_flight = false;
                self.pending_pw_tx = None;
                self.prompt.failed(&msg, now);
            }
            GreetdEvent::Authenticated => self.prompt.set_checking("Starting session..."),
            GreetdEvent::Started => {
                self.auth_in_flight = false;
                self.pending_pw_tx = None;
                users::save_last(self.current_user());
                if let Some(sess) = self.current_session() {
                    sessions::save_last(sess);
                }
                self.started = true;
            }
            GreetdEvent::Failed(msg) => {
                self.auth_in_flight = false;
                self.pending_pw_tx = None;
                self.prompt.failed(&msg, now);
                self.idle_stage = IdleStage::Active;
                self.wake_outputs();
            }
        }
        self.dirty_all = true;
    }

    fn set_dark(&mut self, on: bool) -> bool {
        let outs: Vec<(u32, wl_output::WlOutput)> =
            self.outs.iter().map(|o| (o.global_name, o.output.clone())).collect();
        if !on {
            self.screens_dark = false;
            let _ = self.dark.set_black(false, &outs, &self.qh, &self.conn);
            let _ = self.dark.set_standby(false, &outs, &self.qh, &self.conn);
            return true;
        }
        let ok = match self.cfg.dark_with {
            DarkWith::Black => {
                self.dark.set_black(true, &outs, &self.qh, &self.conn)
                    || self.dark.set_standby(true, &outs, &self.qh, &self.conn)
            }
            DarkWith::Standby => self.dark.set_standby(true, &outs, &self.qh, &self.conn),
        };
        self.screens_dark = ok;
        ok
    }

    fn wake_outputs(&mut self) {
        self.last_activity = Instant::now();
        if self.screens_dark {
            self.set_dark(false);
        }
        if self.idle_stage == IdleStage::Dimmed {
            self.idle_stage = IdleStage::Active;
            self.dirty_all = true;
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if let Some((_, at)) = self.repeat
            && now >= at
        {
            self.handle_key(Key::Backspace, "", now);
            self.repeat =
                self.repeat.zip(self.repeat_every).map(|((k, _), (_, gap))| (k, now + gap));
        }

        let idle_for = now.saturating_duration_since(self.last_activity);
        if !self.prompt.state.is_busy() && (!self.auth_in_flight || self.pending_pw_tx.is_some()) {
            if let Span::After(dim_after) = self.cfg.idle_dim
                && self.idle_stage == IdleStage::Active
                && idle_for >= dim_after
            {
                self.idle_stage = IdleStage::Dimmed;
                self.drawer = DrawerMode::None;
                self.power_guard.cancel();
                self.dirty_all = true;
            }
            if let Span::After(dark_after) = self.cfg.idle_dark
                && !self.screens_dark
                && idle_for >= dark_after
            {
                self.set_dark(true);
            }
        }
        if self.cursor_shape_mgr.is_some()
            && !self.cursor_hidden
            && self
                .pointer_moved_at
                .is_none_or(|t| now.saturating_duration_since(t) >= CURSOR_HIDE_AFTER)
        {
            self.hide_cursor();
        }

        // The dimmed and dark screens show no rail; `last_rail` stays behind,
        // so waking reads it at once.
        if self.idle_stage == IdleStage::Active
            && !self.screens_dark
            && now.saturating_duration_since(self.last_rail) >= RAIL_REFRESH
        {
            self.last_rail = now;
            if self.cfg.show_rail {
                let rail = RailState::sample(Some(&self.drop_dir.join("signal-rail.json")));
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
                o.ui_dirty = true;
            }
            self.dirty_all = false;
        }

        if self.gpu_enabled
            && !self.gpu_failed
            && !self.screens_dark
            && now.saturating_duration_since(self.last_gpu_frame) >= GPU_FRAME_INTERVAL
        {
            self.draw_gpu(now);
            self.last_gpu_frame = now;
        }
        self.draw_ui(now);
        let _ = self.conn.flush();
    }

    fn next_wait(&self) -> Duration {
        let now = Instant::now();
        let mut wait = Duration::from_secs(5);
        if self.prompt.state.is_shaking(now) {
            wait = wait.min(Duration::from_millis(16));
        } else if matches!(self.prompt.state, AuthState::TouchKey { .. }) {
            wait = wait.min(Duration::from_millis(50));
        } else if self.prompt.state.lockout_remaining(now).is_some_and(|s| s > 0)
            || self.power_guard.has_pending()
        {
            wait = wait.min(Duration::from_millis(500));
        }
        if self.gpu_enabled && !self.gpu_failed && !self.screens_dark {
            wait = wait.min(GPU_FRAME_INTERVAL);
        }
        if let Some((_, at)) = self.repeat {
            wait = wait.min(at.saturating_duration_since(now));
        }
        wait
    }

    fn ensure_gpu(&mut self, i: usize) -> bool {
        let Some(out) = self.outs.get(i) else { return false };
        let Some(bg_layer) = &out.bg_layer else { return false };
        if out.bg_size[0] == 0 || out.bg_size[1] == 0 {
            return false;
        }
        if out.gpu_surface.is_none() {
            let display_ptr = self.conn.backend().display_ptr().cast();
            let Some(display) = NonNull::new(display_ptr) else {
                self.disable_gpu("no Wayland display pointer");
                return false;
            };
            let surf_ptr = bg_layer.wl_surface().id().as_ptr().cast();
            let Some(window) = NonNull::new(surf_ptr) else {
                self.disable_gpu("no Wayland surface pointer");
                return false;
            };
            let target = wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
                    display,
                ))),
                raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(window)),
            };
            // SAFETY: `bg_layer` lives longer than `gpu_surface` (dropped before `outs` clears).
            let created = unsafe { self.instance.create_surface_unsafe(target) };
            let Ok(surface) = created else {
                self.disable_gpu("could not create wgpu surface");
                return false;
            };
            if self.gpu.is_none() {
                let Ok(gpu) =
                    Gpu::new(&self.instance, layover_core::config::Gpu::Auto, Some(&surface))
                else {
                    self.disable_gpu("no Vulkan adapter available");
                    return false;
                };
                self.gpu = Some(gpu);
            }
            let Some(gpu) = &self.gpu else { return false };
            let caps = surface.get_capabilities(&gpu.adapter);
            let Some(format) = caps
                .formats
                .iter()
                .copied()
                .find(|f| !f.is_srgb())
                .or_else(|| caps.formats.first().copied())
            else {
                self.disable_gpu("surface has no supported format");
                return false;
            };
            let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
                wgpu::CompositeAlphaMode::Opaque
            } else {
                caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Opaque)
            };
            let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                wgpu::PresentMode::Mailbox
            } else {
                wgpu::PresentMode::Fifo
            };
            let cfg = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width: (out.bg_size[0] * out.scale).max(1),
                height: (out.bg_size[1] * out.scale).max(1),
                present_mode,
                alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
                color_space: wgpu::SurfaceColorSpace::Auto,
            };
            surface.configure(&gpu.device, &cfg);
            if let Some(o) = self.outs.get_mut(i) {
                o.bg_format = Some(format);
                o.gpu_surface = Some(surface);
            }
            if self.renderer.is_none() {
                let mut renderer = Renderer::new(&gpu.device, &gpu.queue, self.care.clone());
                renderer.resize(self.canvas, self.offscreen_size());
                renderer.set_outputs(&self.rects());
                renderer.reset_limiter();
                renderer.reset_state();
                if let Err(e) = renderer.prepare(self.hack) {
                    self.disable_gpu(&format!("shader prepare failed: {e:#}"));
                    return false;
                }
                self.renderer = Some(renderer);
            }
        }
        true
    }

    fn reconfigure_gpu_surface(&self, i: usize) {
        let Some(gpu) = &self.gpu else { return };
        let Some(o) = self.outs.get(i) else { return };
        let (Some(surf), Some(fmt)) = (&o.gpu_surface, o.bg_format) else { return };
        if o.bg_size[0] == 0 || o.bg_size[1] == 0 {
            return;
        }
        let caps = surf.get_capabilities(&gpu.adapter);
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes.first().copied().unwrap_or(wgpu::CompositeAlphaMode::Opaque)
        };
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        surf.configure(
            &gpu.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: fmt,
                width: (o.bg_size[0] * o.scale).max(1),
                height: (o.bg_size[1] * o.scale).max(1),
                present_mode,
                alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
                color_space: wgpu::SurfaceColorSpace::Auto,
            },
        );
    }

    fn disable_gpu(&mut self, why: &str) {
        if !self.gpu_failed {
            say(&format!("GPU backdrop disabled ({why}); falling back to CPU/black"));
        }
        self.gpu_failed = true;
        self.renderer = None;
        self.gpu = None;
        for o in &mut self.outs {
            o.gpu_surface = None;
            o.bg_layer = None;
            o.ui_dirty = true;
        }
    }

    fn draw_gpu(&mut self, now: Instant) {
        for i in 0..self.outs.len() {
            if !self.ensure_gpu(i) {
                if self.gpu_failed {
                    return;
                }
                continue;
            }
        }
        let (Some(gpu), Some(renderer)) = (self.gpu.as_ref(), self.renderer.as_mut()) else {
            return;
        };
        let elapsed = now.saturating_duration_since(self.gpu_started).as_secs_f32();
        let t = elapsed + 18.0;
        let phase = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(elapsed as f64);
        let dt = now.saturating_duration_since(self.last_gpu_frame).as_secs_f32().clamp(0.0, 0.25);
        let fade = if self.idle_stage == IdleStage::Dimmed { 0.35 } else { 1.0 };
        let frame = Frame { hack: self.hack, t, phase, dt, seed: self.seed };
        let mut acquired = Vec::new();
        let mut need_reconfig = Vec::new();
        for (idx, o) in self.outs.iter().enumerate() {
            let (Some(surf), Some(fmt)) = (&o.gpu_surface, o.bg_format) else { continue };
            match surf.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(tex)
                | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => {
                    let view = tex.texture.create_view(&wgpu::TextureViewDescriptor::default());
                    let placement = Placement {
                        rect: [
                            (o.logical[0] - self.origin[0]) as f32,
                            (o.logical[1] - self.origin[1]) as f32,
                            o.logical[2].max(1) as f32,
                            o.logical[3].max(1) as f32,
                        ],
                        px: [(o.bg_size[0] * o.scale).max(1), (o.bg_size[1] * o.scale).max(1)],
                    };
                    acquired.push((idx, tex, view, fmt, placement));
                }
                wgpu::CurrentSurfaceTexture::Outdated
                | wgpu::CurrentSurfaceTexture::Lost
                | wgpu::CurrentSurfaceTexture::Validation => {
                    need_reconfig.push(idx);
                }
                wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                    return;
                }
            }
        }
        if !need_reconfig.is_empty() {
            for idx in need_reconfig {
                self.reconfigure_gpu_surface(idx);
            }
            return;
        }
        if acquired.is_empty() {
            return;
        }
        let mut enc = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("greeter-bg") });
        if renderer.draw_canvas(&mut enc, &frame).is_err() {
            self.disable_gpu("shader canvas render failed");
            return;
        }
        for (idx, _, view, fmt, placement) in &acquired {
            if renderer.draw_output(&mut enc, *idx, view, *fmt, placement, fade).is_err() {
                self.disable_gpu("shader output render failed");
                return;
            }
        }
        gpu.queue.submit([enc.finish()]);
        for (_, tex, _, _, _) in acquired {
            gpu.queue.present(tex);
        }
    }

    fn draw_ui(&mut self, now: Instant) {
        let primary = self.primary_index();
        let transparent_bg = self.gpu_enabled && !self.gpu_failed;
        let power_confirm = self.power_guard.pending_status(now);
        let (time, date, minute) = render::local_clock();
        let pv = self.prompt.view();

        for i in 0..self.outs.len() {
            let ready = self.outs.get(i).is_some_and(|o| {
                o.ui_dirty
                    && o.ui_size.is_some()
                    && o.ui_waiting.is_none_or(|s| now.duration_since(s) >= FRAME_WAIT)
            });
            if !ready {
                continue;
            }
            let crop = self.outs.get(i).and_then(|o| self.canvas_crop(o));
            if let Err(e) = self.draw_ui_one(
                i,
                i == primary,
                transparent_bg,
                crop,
                time,
                &date,
                minute,
                now,
                &pv,
                power_confirm,
            ) {
                say(&format!("drawing UI: {e:#}"));
                if let Some(o) = self.outs.get_mut(i) {
                    o.ui_dirty = false;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_ui_one(
        &mut self,
        i: usize,
        is_primary: bool,
        transparent_bg: bool,
        backdrop_crop: Option<(f64, f64, f64, f64)>,
        time: (u32, u32),
        date: &str,
        minute: u64,
        now: Instant,
        pv: &layover_ui::prompt::PromptView,
        power_confirm: Option<(PowerAction, u64)>,
    ) -> Result<()> {
        let Some(out) = self.outs.get_mut(i) else { return Ok(()) };
        let Some((w, h)) = out.ui_size.filter(|(w, h)| *w > 0 && *h > 0) else { return Ok(()) };
        let scale = out.scale.clamp(1, 8);
        let size = BufferSize::of((w, h), scale).context("output too large")?;
        if !render::pool_takes(self.pool.len(), size.bytes) {
            self.pool = SlotPool::new(size.bytes.next_multiple_of(64), &self.shm)
                .context("shared memory")?;
        }
        let fmt = if transparent_bg { wl_shm::Format::Argb8888 } else { wl_shm::Format::Xrgb8888 };
        let (buffer, canvas) = self
            .pool
            .create_buffer(size.width, size.height, size.stride, fmt)
            .context("allocating wl_shm buffer")?;
        let user = self.users.get(self.user_idx).map(String::as_str).unwrap_or("root");
        let input = RenderInput {
            is_primary,
            transparent_bg,
            backdrop: if transparent_bg { None } else { self.plate.as_ref() },
            backdrop_crop,
            theme: &self.theme,
            host: &self.host,
            user,
            can_switch_user: self.users.len() > 1,
            mode_tag: &self.mode_tag,
            time,
            date,
            minute,
            now,
            prompt: pv,
            idle_stage: self.idle_stage,
            rail: self.cfg.show_rail.then_some(&self.rail),
            show_sessions: true,
            sessions: &self.sessions,
            selected_session: self.session_idx,
            allow_power: true,
            drawer: self.drawer,
            power_confirm,
            yubikey_available: self.yubikey_available,
            hover: self.hover,
            wake_hint: "Press any key or move pointer to sign in",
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
        let surface = out.ui_layer.wl_surface();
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
        out.ui_dirty = false;
        out.ui_waiting = Some(now);
        Ok(())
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
        let was_idle = self.idle_stage == IdleStage::Dimmed || self.screens_dark;
        self.wake_outputs();
        if was_idle && matches!(key, Key::Clear | Key::Nothing) {
            return;
        }
        match key {
            Key::ToggleSessions => {
                self.drawer = if self.drawer == DrawerMode::Sessions {
                    DrawerMode::None
                } else {
                    self.power_guard.cancel();
                    DrawerMode::Sessions
                };
                self.dirty_all = true;
                return;
            }
            Key::TogglePower => {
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
                if self.yubikey_available
                    && !self.auth_in_flight
                    && !self.prompt.state.is_busy() =>
            {
                self.drawer = DrawerMode::None;
                self.spawn_greetd(None, true);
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

        if self.drawer == DrawerMode::Sessions {
            match key {
                Key::NavUp if !self.sessions.is_empty() => {
                    self.session_idx =
                        (self.session_idx + self.sessions.len() - 1) % self.sessions.len();
                }
                Key::NavDown if !self.sessions.is_empty() => {
                    self.session_idx = (self.session_idx + 1) % self.sessions.len();
                }
                Key::PickIndex(idx) if idx < self.sessions.len() => {
                    self.session_idx = idx;
                    self.drawer = DrawerMode::None;
                }
                Key::Submit => self.drawer = DrawerMode::None,
                _ => {}
            }
            self.share_session();
            self.dirty_all = true;
            return;
        }
        if self.drawer == DrawerMode::Power {
            self.handle_power_key(key, now);
            self.dirty_all = true;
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
        self.spawn_greetd(Some(password), false);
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
        match self.power_guard.request(action, &self.rail.signal, false, now) {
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

    /// Hand the session picked now to a login under way: the picker stays
    /// open while it waits, and what starts is what the screen shows.
    fn share_session(&self) {
        let chosen = self
            .current_session()
            .map(|s| {
                let env = s.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
                (s.exec.clone(), env)
            })
            .unwrap_or_else(|| (vec!["/bin/bash".into(), "-l".into()], vec![]));
        *self.chosen.lock().unwrap_or_else(|e| e.into_inner()) = chosen;
    }

    fn spawn_greetd(&mut self, password: Option<Zeroizing<Vec<u8>>>, touch_only: bool) {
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
        let sock = self.greetd_sock.clone();
        let user = self.current_user().to_string();
        self.share_session();
        let chosen = self.chosen.clone();
        let tx = self.greetd_tx.clone();
        let spawned = std::thread::Builder::new().name("greetd-auth".into()).spawn(move || {
            let live = tx.clone();
            let res = catch_unwind(AssertUnwindSafe(|| {
                greetd::run_auth_flow(
                    &sock,
                    &user,
                    password,
                    touch_only,
                    pw_rx,
                    || chosen.lock().map(|c| c.clone()).unwrap_or_else(|e| e.into_inner().clone()),
                    |ev| {
                        let _ = live.send((attempt, ev));
                    },
                );
            }));
            if res.is_err() {
                let _ =
                    tx.send((attempt, GreetdEvent::Failed("Authentication worker failed".into())));
            }
        });
        if let Err(e) = spawned {
            self.auth_in_flight = false;
            self.pending_pw_tx = None;
            self.prompt.failed(&format!("Could not start auth worker: {e}"), Instant::now());
        }
        self.dirty_all = true;
    }

    fn handle_click(&mut self, px: f64, py: f64, now: Instant) {
        if self.idle_stage == IdleStage::Dimmed || self.screens_dark {
            self.wake_outputs();
            return;
        }
        self.last_activity = now;
        let idx = self.primary_index();
        let target = self.outs.get(idx).and_then(|o| o.hits.hit_test(px, py));
        match target {
            Some(HitTarget::TouchKey)
                if self.yubikey_available
                    && !self.auth_in_flight
                    && !self.prompt.state.is_busy() =>
            {
                self.spawn_greetd(None, true);
            }
            Some(HitTarget::UserPill)
                if self.users.len() > 1
                    && (!self.auth_in_flight || self.pending_pw_tx.is_some())
                    && !self.prompt.state.is_busy() =>
            {
                if let Some(tx) = self.pending_pw_tx.take() {
                    let _ = tx.send(None);
                    self.active_attempt = self.active_attempt.wrapping_add(1);
                    self.auth_in_flight = false;
                }
                self.user_idx = (self.user_idx + 1) % self.users.len();
                self.prompt.reset_idle();
                self.dirty_all = true;
            }
            Some(HitTarget::SessionToggle) => {
                self.drawer = if self.drawer == DrawerMode::Sessions {
                    DrawerMode::None
                } else {
                    self.power_guard.cancel();
                    DrawerMode::Sessions
                };
                self.dirty_all = true;
            }
            Some(HitTarget::SessionRow(i)) if i < self.sessions.len() => {
                self.session_idx = i;
                self.share_session();
                self.drawer = DrawerMode::None;
                self.dirty_all = true;
            }
            Some(HitTarget::PowerToggle) => {
                self.drawer = if self.drawer == DrawerMode::Power {
                    self.power_guard.cancel();
                    DrawerMode::None
                } else {
                    DrawerMode::Power
                };
                self.dirty_all = true;
            }
            Some(HitTarget::PowerBtn(action)) => {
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
}

fn load_drop_config(dir: &Path) -> GreeterDropConfig {
    let path = dir.join("greeter.toml");
    read_text_bounded(&path)
        .ok()
        .and_then(|s| toml::from_str::<GreeterDropConfig>(&s).ok())
        .unwrap_or_default()
}

fn output_logical(info: OutputInfo) -> [i32; 4] {
    let pos = info.logical_position.unwrap_or(info.location);
    let size = info.logical_size.unwrap_or_else(|| {
        let m = info.modes.iter().find(|m| m.current).map(|m| m.dimensions).unwrap_or((1920, 1080));
        (m.0 / info.scale_factor.max(1), m.1 / info.scale_factor.max(1))
    });
    [pos.0, pos.1, size.0, size.1]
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

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.outs.retain(|o| {
            o.ui_layer.wl_surface() != layer.wl_surface()
                && o.bg_layer.as_ref().is_none_or(|b| b.wl_surface() != layer.wl_surface())
        });
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let (w, h) = (configure.new_size.0.max(1), configure.new_size.1.max(1));
        for o in &mut self.outs {
            if o.ui_layer.wl_surface() == layer.wl_surface() {
                o.ui_size = Some((w, h));
                o.ui_dirty = true;
                o.ui_waiting = None;
            } else if o.bg_layer.as_ref().is_some_and(|b| b.wl_surface() == layer.wl_surface()) {
                o.bg_size = [w, h];
                if let (Some(gpu), Some(surf), Some(fmt)) = (&self.gpu, &o.gpu_surface, o.bg_format)
                {
                    surf.configure(
                        &gpu.device,
                        &wgpu::SurfaceConfiguration {
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                            format: fmt,
                            width: (w * o.scale).max(1),
                            height: (h * o.scale).max(1),
                            present_mode: wgpu::PresentMode::Fifo,
                            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
                            view_formats: vec![],
                            desired_maximum_frame_latency: 2,
                            color_space: wgpu::SurfaceColorSpace::Auto,
                        },
                    );
                }
            }
        }
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add_output(output);
        self.update_layout_bounds();
    }
    fn update_output(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let mut reconfig_idx = None;
        if let Some(info) = self.outputs.info(&output)
            && let Some(idx) = self.outs.iter().position(|o| o.output == output)
        {
            let new_scale = info.scale_factor.clamp(1, 8) as u32;
            let o = &mut self.outs[idx];
            let rescaled = o.scale != new_scale;
            o.logical = output_logical(info);
            o.scale = new_scale;
            o.ui_dirty = true;
            if rescaled && let Some(bg) = &o.bg_layer {
                bg.wl_surface().set_buffer_scale(new_scale as i32);
                bg.wl_surface().commit();
                reconfig_idx = Some(idx);
            }
        }
        self.update_layout_bounds();
        if let Some(idx) = reconfig_idx {
            self.reconfigure_gpu_surface(idx);
        }
    }
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.outs.retain(|o| o.output != output);
        self.update_layout_bounds();
        self.update_primary_keyboard();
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
        let mut reconfig_idx = None;
        let scale = new_factor.clamp(1, 8) as u32;
        for (idx, o) in self.outs.iter_mut().enumerate() {
            let is_ui = o.ui_layer.wl_surface() == surface;
            let is_bg = o.bg_layer.as_ref().is_some_and(|b| b.wl_surface() == surface);
            if (is_ui || is_bg) && o.scale != scale {
                o.scale = scale;
                o.ui_dirty = true;
                if let Some(bg) = &o.bg_layer {
                    bg.wl_surface().set_buffer_scale(scale as i32);
                    bg.wl_surface().commit();
                }
                reconfig_idx = Some(idx);
            }
        }
        if let Some(idx) = reconfig_idx {
            self.reconfigure_gpu_surface(idx);
            self.update_layout_bounds();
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
        for o in &mut self.outs {
            if o.ui_layer.wl_surface() == surface {
                o.ui_waiting = None;
            }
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
                self.outs.get(primary_idx).is_some_and(|o| o.ui_layer.wl_surface() == &ev.surface);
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
                    self.pointer_on_primary = on_primary;
                    self.wake_outputs();
                    if on_primary {
                        self.pointer_pos = Some(ev.position);
                        let next = self
                            .outs
                            .get(primary_idx)
                            .and_then(|o| o.hits.hit_test(ev.position.0, ev.position.1));
                        if next != self.hover {
                            self.hover = next;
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

impl Dispatch<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
        _: zwlr_gamma_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_gamma_control_v1::ZwlrGammaControlV1, u32> for App {
    fn event(
        state: &mut Self,
        _: &zwlr_gamma_control_v1::ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        id: &u32,
        conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                state.dark.apply_gamma_size(*id, size, conn);
            }
            zwlr_gamma_control_v1::Event::Failed => {
                state.dark.gamma_refused.insert(*id);
                state.dark.gamma_controls.remove(id);
                if state.screens_dark && state.dark.black {
                    say("an output refused black gamma; falling back to standby");
                    let outs: Vec<(u32, wl_output::WlOutput)> =
                        state.outs.iter().map(|o| (o.global_name, o.output.clone())).collect();
                    let _ = state.dark.set_black(false, &outs, qh, conn);
                    if !state.dark.set_standby(true, &outs, qh, conn) {
                        state.screens_dark = false;
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
        _: zwlr_output_power_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, u32> for App {
    fn event(
        _: &mut Self,
        _: &zwlr_output_power_v1::ZwlrOutputPowerV1,
        _: zwlr_output_power_v1::Event,
        _: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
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
