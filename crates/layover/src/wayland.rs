//! The daemon's Wayland connection: idle notifications for each station,
//! output power for the dark, and gamma for the night light and a black
//! dark. It runs on its own thread and reports to the daemon's channel;
//! output power and gamma are set from the daemon's thread.

use crate::daemon::Msg;
use anyhow::{Context, Result, anyhow};
use layover_core::config::{Config, LockAt};
use layover_core::span::Span;
use layover_core::state::Station;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry, wl_seat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1, ext_idle_notifier_v1,
};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1, zwlr_gamma_control_v1,
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1, zwlr_output_power_v1,
};

/// How long without input arms the first wake, in milliseconds.
const WAKE_MS: u32 = 100;

pub use layover_core::state::PROBE_SECS;

/// The idle probe's notification.
pub struct Probe;

/// Input alone, where the stations count inhibitors too: only this says that
/// input came back, since an inhibitor that starts resumes those as well.
pub struct Back;

/// The compositor's own idle, which its inhibitors stop.
pub struct Quiet;

/// For a daemon that starts in the dark, and for a dark by hand: the first
/// input, however soon. The other notifications only resume once they have fired, and none has yet.
pub struct Wake;

pub struct WlState {
    tx: Sender<Msg>,
    /// Inhibitors resume the stations too ([`Idle::Unseen`]).
    unseen: Arc<AtomicBool>,
    outputs: Outputs,
    /// Each output's power as the compositor last said, by global name.
    power: BTreeMap<u32, bool>,
    gamma: Gammas,
}

/// What the compositor said about each output's gamma, by global name:
/// the ramp size once it is known, or that the output refused (another
/// program holds its gamma).
#[derive(Default)]
pub struct GammaSeen {
    pub sizes: BTreeMap<u32, u32>,
    pub refused: std::collections::BTreeSet<u32>,
}

type Gammas = Arc<Mutex<GammaSeen>>;

/// The outputs by global name.
type Outputs = Arc<Mutex<BTreeMap<u32, wl_output::WlOutput>>>;

/// Which idle the stations count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// Input alone; Layover reads inhibitors itself.
    Input,
    /// Input and inhibitors: the protocol has nothing else.
    OldProtocol,
    /// Input and inhibitors: nothing else can read the inhibitors.
    Unseen,
}

/// Which idle to count under an idle protocol of `version`.
pub fn idle_kind(version: u32, inhibitors: bool, hyprland: bool, roadbed: bool) -> Idle {
    if version < 2 {
        Idle::OldProtocol
    } else if inhibitors && !hyprland && !roadbed {
        Idle::Unseen
    } else {
        Idle::Input
    }
}

/// The stations `cfg` has on the line, and how long after the last input.
fn stations(cfg: &Config) -> Vec<(Station, std::time::Duration)> {
    let after = |s: Span| if let Span::After(d) = s { Some(d) } else { None };
    let lock = if let LockAt::After(d) = cfg.line.lock { Some(d) } else { None };
    [
        (Station::Saver, after(cfg.line.saver)),
        (Station::Lock, lock),
        (Station::Dark, after(cfg.line.dark)),
        (Station::LockedDark, after(cfg.line.locked_dark)),
    ]
    .into_iter()
    .filter_map(|(s, d)| Some((s, d?)))
    .collect()
}

/// What the compositor offers, for the log.
pub struct Offer {
    pub idle: Idle,
    pub output_power: bool,
    /// The compositor lets Layover set the screens' color (the night light).
    pub gamma: bool,
    /// Every output is off already.
    pub all_off: bool,
}

/// Switches every output's power.
pub struct Screens {
    conn: Connection,
    qh: QueueHandle<WlState>,
    manager: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1>,
    outputs: Outputs,
    controls: Vec<zwlr_output_power_v1::ZwlrOutputPowerV1>,
    gamma_manager: Option<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1>,
    /// The gamma control on each output, while the night light tints or
    /// the dark shows black.
    gamma_controls: BTreeMap<u32, zwlr_gamma_control_v1::ZwlrGammaControlV1>,
    gamma: Gammas,
    /// The night light's color; None while it hands the color back.
    warm: Option<[f64; 3]>,
    /// The dark shows black, over the night light's color.
    black: bool,
    notifier: ext_idle_notifier_v1::ExtIdleNotifierV1,
    seat: wl_seat::WlSeat,
    unseen: Arc<AtomicBool>,
    /// The stations' notifications and the probes.
    armed: Vec<ext_idle_notification_v1::ExtIdleNotificationV1>,
    /// The last [`Wake`], which ends itself with the input it hears.
    wake: Option<ext_idle_notification_v1::ExtIdleNotificationV1>,
}

impl Screens {
    /// Ask for the idle notifications `cfg` wants, in place of the ones
    /// asked for before.
    pub fn arm(&mut self, cfg: &Config) -> Idle {
        for old in self.armed.drain(..).filter(Proxy::is_alive) {
            old.destroy();
        }
        let idle = idle_kind(
            self.notifier.version(),
            cfg.holds.inhibitors,
            crate::looker::hyprland_here(),
            crate::dark::roadbed_here(),
        );
        self.unseen.store(idle == Idle::Unseen, Ordering::Relaxed);
        let (notifier, seat, qh) = (&self.notifier, &self.seat, &self.qh);
        let ms = |d: std::time::Duration| d.as_millis().min(u32::MAX as u128) as u32;
        let probe = ms(std::time::Duration::from_secs(PROBE_SECS));
        let stations = stations(cfg);
        for (station, after) in &stations {
            self.armed.push(if idle == Idle::Input {
                notifier.get_input_idle_notification(ms(*after), seat, qh, *station)
            } else {
                notifier.get_idle_notification(ms(*after), seat, qh, *station)
            });
        }
        // A short probe tells when the last input was, for the countdowns.
        self.armed.push(if idle == Idle::OldProtocol {
            notifier.get_idle_notification(probe, seat, qh, Probe)
        } else {
            notifier.get_input_idle_notification(probe, seat, qh, Probe)
        });
        if idle == Idle::Unseen {
            self.armed.push(notifier.get_idle_notification(probe, seat, qh, Quiet));
            // A station sooner than the probe needs its own word that input
            // came back.
            if let Some(first) = stations.iter().map(|(_, d)| ms(*d)).min().filter(|m| *m < probe) {
                self.armed.push(notifier.get_input_idle_notification(first, seat, qh, Back));
            }
        }
        let _ = self.conn.flush();
        idle
    }

    /// Hear the next input as [`Msg::Resumed`], once there was none for
    /// [`WAKE_MS`]. For a dark that didn't come from the idle line, whose own
    /// notifications haven't fired.
    pub fn listen_for_wake(&mut self) {
        self.cancel_wake();
        self.wake = Some(wake(&self.notifier, &self.seat, &self.qh));
        let _ = self.conn.flush();
    }

    /// Stop listening for the input [`Self::listen_for_wake`] asked for.
    pub fn cancel_wake(&mut self) {
        if let Some(old) = self.wake.take().filter(Proxy::is_alive) {
            old.destroy();
            let _ = self.conn.flush();
        }
    }

    /// The compositor lets Layover switch the outputs' power.
    pub fn has_power(&self) -> bool {
        self.manager.is_some()
    }

    /// Turn every output off or on. False when the compositor has no output
    /// power management.
    pub fn set(&mut self, on: bool) -> bool {
        let Some(manager) = &self.manager else { return false };
        let mode =
            if on { zwlr_output_power_v1::Mode::On } else { zwlr_output_power_v1::Mode::Off };
        // Old controls first: one control per output at a time.
        for c in self.controls.drain(..) {
            c.destroy();
        }
        for (name, output) in self.outputs.lock().expect("outputs lock").iter() {
            if !output.is_alive() {
                continue;
            }
            let control = manager.get_output_power(output, &self.qh, *name);
            control.set_mode(mode);
            self.controls.push(control);
        }
        let _ = self.conn.flush();
        true
    }

    /// The night light's color for every output (red, green and blue
    /// multipliers), or with None hand the color back to the compositor.
    /// While the dark shows black it is kept and sent when the black ends.
    /// False when the compositor has no gamma control.
    pub fn tint(&mut self, tint: Option<[f64; 3]>) -> bool {
        if self.gamma_manager.is_none() {
            return false;
        }
        self.warm = tint;
        self.send_gamma()
    }

    /// Show black on every output, or end the black and put the night
    /// light's color back. False when the compositor has no gamma control.
    pub fn black(&mut self, on: bool) -> bool {
        if self.gamma_manager.is_none() {
            return false;
        }
        if on {
            // An output that refused the night light would stay lit without
            // a word: ask it again.
            self.retry_tint();
        }
        self.black = on;
        self.send_gamma()
    }

    /// The dark is showing black.
    pub fn is_black(&self) -> bool {
        self.black
    }

    /// Send the color the outputs should have now: black, the night light's
    /// tint, or none (the color handed back). An output whose ramp size
    /// hasn't arrived yet gets it when it does (`Msg::GammaReady`).
    pub fn send_gamma(&mut self) -> bool {
        let Some(manager) = &self.gamma_manager else { return false };
        let want = if self.black { Some([0.0; 3]) } else { self.warm };
        let Some(tint) = want else {
            for (_, c) in std::mem::take(&mut self.gamma_controls) {
                c.destroy();
            }
            self.gamma.lock().expect("gamma lock").sizes.clear();
            let _ = self.conn.flush();
            return true;
        };
        let outputs = self.outputs.lock().expect("outputs lock").clone();
        // Controls of outputs that are gone.
        self.gamma_controls.retain(|name, c| {
            let keep = outputs.get(name).is_some_and(|o| o.is_alive());
            if !keep {
                c.destroy();
            }
            keep
        });
        let mut seen = self.gamma.lock().expect("gamma lock");
        for (name, output) in &outputs {
            if !output.is_alive() || seen.refused.contains(name) {
                continue;
            }
            let control = self
                .gamma_controls
                .entry(*name)
                .or_insert_with(|| manager.get_gamma_control(output, &self.qh, *name));
            if let Some(&size) = seen.sizes.get(name)
                && let Some(fd) = ramp_fd(&layover_core::warm::ramp(size as usize, tint))
            {
                use std::os::fd::AsFd;
                control.set_gamma(fd.as_fd());
            }
        }
        seen.refused.retain(|n| outputs.contains_key(n));
        drop(seen);
        let _ = self.conn.flush();
        true
    }

    /// Forget that outputs refused the night light, to try them again.
    pub fn retry_tint(&mut self) {
        self.gamma.lock().expect("gamma lock").refused.clear();
    }

    /// Drop the control of an output that refused, so another try makes a
    /// new one.
    pub fn drop_tint(&mut self, name: u32) {
        if let Some(c) = self.gamma_controls.remove(&name) {
            c.destroy();
        }
    }
}

/// The ramp in a sealed memory file, as the gamma protocol takes it.
fn ramp_fd(ramp: &[u16]) -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::FileExt;
    // SAFETY: memfd_create returns a new descriptor we own, or -1.
    let raw = unsafe { libc::memfd_create(c"layover-gamma".as_ptr(), libc::MFD_CLOEXEC) };
    if raw < 0 {
        return None;
    }
    // SAFETY: `raw` is a fresh descriptor nothing else holds.
    let file = unsafe { std::fs::File::from_raw_fd(raw) };
    let bytes: Vec<u8> = ramp.iter().flat_map(|v| v.to_ne_bytes()).collect();
    // At offset 0, leaving the file position where the compositor reads.
    file.write_all_at(&bytes, 0).ok()?;
    Some(file.into())
}

/// The first input after [`WAKE_MS`] without any. It counts input alone where
/// it can: under a window that keeps the screen on, the other kind never
/// goes idle, and so never wakes.
fn wake(
    notifier: &ext_idle_notifier_v1::ExtIdleNotifierV1,
    seat: &wl_seat::WlSeat,
    qh: &QueueHandle<WlState>,
) -> ext_idle_notification_v1::ExtIdleNotificationV1 {
    if notifier.version() >= 2 {
        notifier.get_input_idle_notification(WAKE_MS, seat, qh, Wake)
    } else {
        notifier.get_idle_notification(WAKE_MS, seat, qh, Wake)
    }
}

/// Turn every output off once and leave it so, for `layover dark` without a
/// daemon. The compositor decides what turns them on again.
pub fn power_off() -> Result<()> {
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<OneShot>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();
    let manager: zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1 =
        globals.bind(&qh, 1..=1, ()).map_err(|_| {
            anyhow!("the compositor has no wlr-output-power-management, so nothing can turn the screens off")
        })?;
    let mut state = OneShot { refused: false };
    for g in globals.contents().clone_list() {
        if g.interface == wl_output::WlOutput::interface().name {
            let o: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, ());
            manager.get_output_power(&o, &qh, ()).set_mode(zwlr_output_power_v1::Mode::Off);
        }
    }
    queue.roundtrip(&mut state).context("talking to the compositor")?;
    anyhow::ensure!(!state.refused, "the compositor refused to turn a screen off");
    Ok(())
}

/// [`power_off`]'s side of the connection.
struct OneShot {
    refused: bool,
}

impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, ()> for OneShot {
    fn event(
        state: &mut Self,
        _: &zwlr_output_power_v1::ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.refused |= matches!(event, zwlr_output_power_v1::Event::Failed);
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for OneShot {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

pub fn start(cfg: &Config, tx: Sender<Msg>) -> Result<(Screens, Offer)> {
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) =
        registry_queue_init::<WlState>(&conn).context("reading Wayland globals")?;
    let qh = queue.handle();
    let outputs = Outputs::default();
    let gamma = Gammas::default();
    let unseen = Arc::new(AtomicBool::new(false));
    let mut state = WlState {
        tx,
        unseen: unseen.clone(),
        outputs: outputs.clone(),
        power: BTreeMap::new(),
        gamma: gamma.clone(),
    };

    let seat: wl_seat::WlSeat =
        globals.bind(&qh, 1..=9, ()).context("the compositor has no seat")?;
    let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 =
        globals.bind(&qh, 1..=2, ()).map_err(|_| {
            anyhow!(
                "the compositor has no ext-idle-notify-v1, so Layover can't tell when you're idle"
            )
        })?;
    let manager: Option<zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1> =
        globals.bind(&qh, 1..=1, ()).ok();
    let gamma_manager: Option<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1> =
        globals.bind(&qh, 1..=1, ()).ok();
    for g in globals.contents().clone_list() {
        if g.interface == wl_output::WlOutput::interface().name {
            let o: wl_output::WlOutput = globals.registry().bind(g.name, g.version.min(4), &qh, ());
            outputs.lock().expect("outputs lock").insert(g.name, o);
        }
    }
    let all_off = all_off(&mut queue, &mut state, manager.as_ref());

    let wake = all_off.then(|| wake(&notifier, &seat, &qh));
    conn.flush().context("talking to the compositor")?;

    std::thread::Builder::new()
        .name("wayland".into())
        .spawn(move || {
            loop {
                if let Err(e) = queue.blocking_dispatch(&mut state) {
                    let _ = state.tx.send(Msg::WaylandGone(e.to_string()));
                    break;
                }
            }
        })
        .context("starting the Wayland thread")?;

    let (output_power, has_gamma) = (manager.is_some(), gamma_manager.is_some());
    let mut screens = Screens {
        conn,
        qh,
        manager,
        outputs,
        controls: Vec::new(),
        gamma_manager,
        gamma_controls: BTreeMap::new(),
        gamma,
        warm: None,
        black: false,
        notifier,
        seat,
        armed: Vec::new(),
        unseen,
        wake,
    };
    let idle = screens.arm(cfg);
    Ok((screens, Offer { idle, output_power, gamma: has_gamma, all_off }))
}

/// Whether every output is off: the daemon may have been restarted in the
/// dark, and input must still wake the screens.
fn all_off(
    queue: &mut EventQueue<WlState>,
    state: &mut WlState,
    manager: Option<&zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1>,
) -> bool {
    let Some(manager) = manager else { return false };
    let qh = queue.handle();
    let controls: Vec<_> = state
        .outputs
        .lock()
        .expect("outputs lock")
        .iter()
        .map(|(name, o)| manager.get_output_power(o, &qh, *name))
        .collect();
    // The compositor says each output's power as its control is made.
    let told = queue.roundtrip(state).is_ok();
    for c in controls {
        c.destroy();
    }
    told && !state.power.is_empty() && state.power.values().all(|on| !on)
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for WlState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version }
                if interface == wl_output::WlOutput::interface().name =>
            {
                let o: wl_output::WlOutput = registry.bind(name, version.min(4), qh, ());
                state.outputs.lock().expect("outputs lock").insert(name, o);
                let _ = state.tx.send(Msg::OutputAdded);
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.power.remove(&name);
                {
                    let mut g = state.gamma.lock().expect("gamma lock");
                    g.sizes.remove(&name);
                    g.refused.remove(&name);
                }
                if let Some(o) = state.outputs.lock().expect("outputs lock").remove(&name)
                    && o.version() >= 3
                {
                    o.release();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Station> for WlState {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        station: &Station,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let msg = match event {
            ext_idle_notification_v1::Event::Idled => Msg::Idled(*station),
            // An inhibitor that started, not input.
            ext_idle_notification_v1::Event::Resumed if state.unseen.load(Ordering::Relaxed) => {
                return;
            }
            ext_idle_notification_v1::Event::Resumed => Msg::Resumed,
            _ => return,
        };
        let _ = state.tx.send(msg);
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Probe> for WlState {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Probe,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The probe is the only notification that resumes after a short
        // idle: the stations only resume after they fired.
        let msg = match event {
            ext_idle_notification_v1::Event::Idled => Msg::IdleProbe,
            ext_idle_notification_v1::Event::Resumed => Msg::Resumed,
            _ => return,
        };
        let _ = state.tx.send(msg);
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Back> for WlState {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Back,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_idle_notification_v1::Event::Resumed = event {
            let _ = state.tx.send(Msg::Resumed);
        }
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Quiet> for WlState {
    fn event(
        state: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Quiet,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let on = match event {
            ext_idle_notification_v1::Event::Idled => true,
            ext_idle_notification_v1::Event::Resumed => false,
            _ => return,
        };
        let _ = state.tx.send(Msg::Quiet(on));
    }
}

impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, Wake> for WlState {
    fn event(
        state: &mut Self,
        notification: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &Wake,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_idle_notification_v1::Event::Resumed = event {
            notification.destroy();
            let _ = state.tx.send(Msg::Resumed);
        }
    }
}

impl Dispatch<zwlr_output_power_v1::ZwlrOutputPowerV1, u32> for WlState {
    fn event(
        state: &mut Self,
        _: &zwlr_output_power_v1::ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        output: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_output_power_v1::Event::Mode { mode: WEnum::Value(mode) } => {
                state.power.insert(*output, mode == zwlr_output_power_v1::Mode::On);
            }
            // An output that is gone fails too; only one still here matters.
            zwlr_output_power_v1::Event::Failed
                if state.outputs.lock().expect("outputs lock").contains_key(output) =>
            {
                let _ = state.tx.send(Msg::PowerFailed);
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_gamma_control_v1::ZwlrGammaControlV1, u32> for WlState {
    fn event(
        state: &mut Self,
        _: &zwlr_gamma_control_v1::ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        output: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut g = state.gamma.lock().expect("gamma lock");
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                g.sizes.insert(*output, size);
                drop(g);
                let _ = state.tx.send(Msg::GammaReady);
            }
            zwlr_gamma_control_v1::Event::Failed => {
                g.sizes.remove(output);
                // An output that is gone fails too; only one still here
                // refused.
                if state.outputs.lock().expect("outputs lock").contains_key(output) {
                    g.refused.insert(*output);
                    drop(g);
                    let _ = state.tx.send(Msg::GammaRefused(*output));
                }
            }
            _ => {}
        }
    }
}

macro_rules! ignore_events {
    ($state:ty: $($t:ty),*) => {$(
        impl Dispatch<$t, ()> for $state {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore_events!(
    OneShot: wl_output::WlOutput,
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1
);

ignore_events!(
    WlState: wl_seat::WlSeat,
    wl_output::WlOutput,
    ext_idle_notifier_v1::ExtIdleNotifierV1,
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inhibitors_are_never_lost_where_nothing_can_read_them() {
        assert_eq!(idle_kind(2, true, true, false), Idle::Input);
        assert_eq!(idle_kind(2, true, false, true), Idle::Input);
        assert_eq!(idle_kind(2, true, false, false), Idle::Unseen);
        assert_eq!(idle_kind(2, false, false, false), Idle::Input, "you turned them off");
        assert_eq!(idle_kind(1, true, true, false), Idle::OldProtocol);
        assert_eq!(idle_kind(1, true, false, true), Idle::OldProtocol);
    }
}
