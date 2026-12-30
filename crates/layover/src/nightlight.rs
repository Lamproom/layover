//! The night light's I/O: the local clock, the "off until morning" file,
//! Lineside's color picker, and how fast the color moves. What warmth a
//! time of day gets is `layover_core::warm`.

use crate::daemon::Msg;
use crate::log::log;
use layover_core::board::WarmView;
use layover_core::warm::{At, Warm, tint};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How fast the color moves when it must catch up (a click, the picker
/// closing): the whole way in two seconds.
const CATCH_UP_PER_SEC: f64 = 0.5;

/// Lineside's color picker's layer-shell namespace.
const PICKER: &str = "lineside-picker";

/// How long a picker that asked for true colors gets before the night light
/// comes back without its word.
const PICKING_FOR: Duration = Duration::from_secs(120);

pub struct NightLight {
    cfg: Warm,
    /// The compositor offers gamma control.
    available: bool,
    /// An output refused: another program holds its gamma.
    refused: bool,
    /// The level on the screens now, 0 to 1.
    shown: f64,
    /// The level last sent to the compositor (None: the color is handed
    /// back).
    sent: Option<f64>,
    /// Off until this Unix second.
    off_until: Option<u64>,
    /// Lineside's picker is open, as its layer on Hyprland says.
    layer_open: bool,
    /// A picker asked for true colors (`{"cmd":"picking"}`), until then.
    asked_until: Option<Instant>,
    last_step: Instant,
}

/// The local day (days since 1970-01-01), the minute of that day, and the
/// UTC offset in minutes, at Unix second `unix`.
pub(crate) fn local(unix: u64) -> (i64, f64, i32) {
    // SAFETY: localtime_r writes only into our own struct.
    let tm = unsafe {
        let t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    let offset = tm.tm_gmtoff as i64;
    let day = (unix as i64 + offset).div_euclid(86_400);
    let minute = tm.tm_hour as f64 * 60.0 + tm.tm_min as f64 + tm.tm_sec as f64 / 60.0;
    (day, minute, (offset / 60) as i32)
}

pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// A minute of the day as "20:00".
pub(crate) fn hm(minute: f64) -> String {
    let m = minute.round() as u32 % 1440;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// A configured time, and when that is today for one that follows the sun.
pub(crate) fn when(at: At, minute: f64) -> String {
    match at {
        At::Clock(_) => hm(minute),
        other => format!("{other} ({})", hm(minute)),
    }
}

fn off_file() -> std::path::PathBuf {
    layover_core::paths::state_dir().join("warm-off")
}

impl NightLight {
    /// Starts at the color the schedule wants now: a daemon restarted at
    /// night would otherwise fade in from true colors, which looks like a
    /// flicker.
    pub fn new(cfg: &Warm, available: bool) -> NightLight {
        let off_until = std::fs::read_to_string(off_file())
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
            .filter(|&t| t > unix_now());
        NightLight::starting(cfg, available, off_until, unix_now())
    }

    fn starting(cfg: &Warm, available: bool, off_until: Option<u64>, unix: u64) -> NightLight {
        let mut n = NightLight {
            cfg: cfg.clone(),
            available,
            refused: false,
            shown: 0.0,
            sent: None,
            off_until,
            layer_open: false,
            asked_until: None,
            last_step: Instant::now(),
        };
        n.shown = n.target(unix);
        n
    }

    /// Go by another `[warm]`. True when the color must be handed back,
    /// since a night light that is off no longer steps.
    pub fn set_config(&mut self, cfg: &Warm) -> bool {
        let ended = self.cfg.enabled && !cfg.enabled;
        self.cfg = cfg.clone();
        if ended {
            self.shown = 0.0;
            self.sent = None;
        }
        ended
    }

    pub fn enabled(&self) -> bool {
        self.cfg.enabled
    }

    /// What the schedule alone says at `unix`.
    fn scheduled(&self, unix: u64) -> f64 {
        let (day, minute, offset) = local(unix);
        let (from, until) = self.cfg.times(day, offset);
        self.cfg.level_at(minute, from, until)
    }

    /// Where the screens should be now.
    fn target(&self, unix: u64) -> f64 {
        if !self.cfg.enabled || self.off_until.is_some_and(|t| unix < t) {
            return 0.0;
        }
        self.scheduled(unix)
    }

    /// The end of the night that is on, or of the next one when it is day:
    /// the first minute the schedule is clear again after being warm.
    fn morning_after(&self, unix: u64) -> u64 {
        let mut was_warm = self.scheduled(unix) > 0.0;
        for m in 1..=48 * 60 {
            let t = unix + m * 60;
            let warm = self.scheduled(t) > 0.0;
            if was_warm && !warm {
                return t;
            }
            was_warm = warm;
        }
        unix + 24 * 3600
    }

    /// Turn the night light off until morning, or back on.
    pub fn set_off(&mut self, off: bool) {
        let now = unix_now();
        self.off_until = off.then(|| self.morning_after(now));
        let _ = match self.off_until {
            Some(t) => {
                let _ = std::fs::create_dir_all(layover_core::paths::state_dir());
                std::fs::write(off_file(), t.to_string())
            }
            None => std::fs::remove_file(off_file()),
        };
        log(&match self.off_until {
            Some(t) => format!("night light off until {}", crate::log::clock_at(t)),
            None => "night light back on".into(),
        });
    }

    /// Lineside's picker opened or closed, by its layer.
    pub fn set_picking(&mut self, on: bool) {
        let was = self.picking();
        self.layer_open = on;
        self.note_picking(was);
    }

    /// A picker says it opened or closed. One that never says it closed (it
    /// crashed) is forgotten after [`PICKING_FOR`].
    pub fn ask_picking(&mut self, on: bool) {
        let was = self.picking();
        self.asked_until = on.then(|| Instant::now() + PICKING_FOR);
        self.note_picking(was);
    }

    /// Someone is picking a color, so the screens show true ones.
    fn picking(&self) -> bool {
        self.layer_open || self.asked_until.is_some_and(|t| Instant::now() < t)
    }

    fn note_picking(&self, was: bool) {
        if self.cfg.enabled && self.picking() != was {
            log(if was {
                "night light back after the color picker"
            } else {
                "night light paused while a color is picked"
            });
        }
    }

    /// An output refused the color: another program holds it.
    pub fn refused(&mut self) {
        if !self.refused {
            log("an output refused the night light: another program holds its color");
        }
        self.refused = true;
        self.sent = None;
    }

    /// An output appeared or its ramp size arrived: send the color again.
    pub fn resend(&mut self, retry: bool) {
        if retry {
            self.refused = false;
        }
        self.sent = None;
    }

    /// Whether the color is still catching up, so the daemon steps soon.
    pub fn moving(&self) -> bool {
        self.cfg.enabled
            && self.available
            && !self.refused
            && !self.picking()
            && (self.target(unix_now()) - self.shown).abs() > 1e-4
    }

    /// Move the color toward where it should be. Some when the screens
    /// need a new color: Some(None) hands it back to the compositor.
    pub fn step(&mut self) -> Option<Option<[f64; 3]>> {
        if !self.cfg.enabled || !self.available {
            return None;
        }
        let dt = self.last_step.elapsed().as_secs_f64().min(1.0);
        self.last_step = Instant::now();
        let target = self.target(unix_now());
        if self.picking() {
            // The picker shows true colors at once.
            self.shown = 0.0;
        } else {
            let most = CATCH_UP_PER_SEC * dt.max(0.0);
            // The schedule moves slower than this, so it is followed exactly.
            self.shown += (target - self.shown).clamp(-most, most).max(-self.shown);
            if (target - self.shown).abs() < 1e-4 {
                self.shown = target;
            }
        }
        let want = (self.shown > 1e-4).then_some(self.shown);
        let changed = match (want, self.sent) {
            (None, None) => false,
            (Some(a), Some(b)) => (a - b).abs() >= 1e-3 || (a != b && (a - target).abs() < 1e-9),
            _ => true,
        };
        if !changed {
            return None;
        }
        self.sent = want;
        Some(want.map(|l| tint(self.cfg.kelvin, l)))
    }

    /// The drawer's card, while the night light is turned on.
    pub fn view(&self) -> Option<WarmView> {
        if !self.cfg.enabled {
            return None;
        }
        let now = unix_now();
        let (day, _, offset) = local(now);
        let (from, until) = self.cfg.times(day, offset);
        let summary = format!(
            "{} K from {}, clear from {}, {} fades",
            self.cfg.kelvin,
            when(self.cfg.from, from),
            when(self.cfg.until, until),
            self.cfg.fade
        );
        let target = self.target(now);
        let off = self.off_until.is_some_and(|t| now < t);
        let headline = if !self.available {
            "The compositor can't set the screens' color".to_string()
        } else if self.refused {
            "Another program holds the screens' color".to_string()
        } else if self.picking() {
            "Paused while you pick a color".to_string()
        } else if off {
            let at = crate::log::clock_at(self.off_until.unwrap_or(now));
            format!("Off until {}", &at[..5])
        } else if target <= 0.0 && self.shown <= 1e-4 {
            format!("Clear until {}", hm(from))
        } else if target >= 1.0 && self.shown >= 0.999 {
            format!("Warm until {}", hm(until))
        } else if self.scheduled(now + 60) >= self.scheduled(now) && target > 0.0 {
            "Warming".to_string()
        } else {
            "Clearing".to_string()
        };
        Some(WarmView {
            percent: (self.shown * 100.0).round() as u8,
            headline,
            summary,
            off,
            unavailable: !self.available || self.refused,
        })
    }
}

/// Watch Hyprland's event socket for Lineside's color picker, so the night
/// light steps aside while you pick a color. Quiet when not under
/// Hyprland.
pub fn watch_picker(tx: Sender<Msg>) {
    let Some(path) = bar_anchor::hypr::event_socket() else {
        return;
    };
    let _ = std::thread::Builder::new().name("picker".into()).spawn(move || {
        loop {
            let mut open: usize = 0;
            let mut active = false;
            if let Ok(s) = UnixStream::connect(&path) {
                for line in BufReader::new(s).lines() {
                    let Ok(line) = line else { break };
                    let (event, data) = line.split_once(">>").unwrap_or((&line, ""));
                    if data != PICKER {
                        continue;
                    }
                    match event {
                        "openlayer" => open += 1,
                        "closelayer" => open = open.saturating_sub(1),
                        _ => continue,
                    }
                    let now_active = open > 0;
                    if now_active != active {
                        active = now_active;
                        if tx.send(Msg::Picking(active)).is_err() {
                            return;
                        }
                    }
                }
            }
            // The picker can't be open across a lost socket.
            if tx.send(Msg::Picking(false)).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light() -> NightLight {
        let cfg = Warm { enabled: true, ..Warm::default() };
        NightLight {
            cfg,
            available: true,
            refused: false,
            shown: 0.0,
            sent: None,
            off_until: None,
            layer_open: false,
            asked_until: None,
            last_step: Instant::now(),
        }
    }

    #[test]
    fn the_picker_clears_at_once_and_handing_back_is_sent() {
        let mut n = light();
        n.shown = 0.8;
        n.sent = Some(0.8);
        n.ask_picking(true);
        assert_eq!(n.step(), Some(None), "the color is handed back");
        assert_eq!(n.step(), None, "and only once");
    }

    #[test]
    fn a_daemon_started_at_night_is_warm_at_once() {
        let cfg = Warm { enabled: true, ..Warm::default() };
        let now = unix_now();
        let night = (0..24 * 60)
            .map(|m| now + m * 60)
            .find(|&t| light().scheduled(t) >= 1.0)
            .expect("a warm minute in the next day");
        assert_eq!(NightLight::starting(&cfg, true, None, night).shown, 1.0);
        // Turned off until morning, it stays clear across a restart.
        assert_eq!(NightLight::starting(&cfg, true, Some(night + 60), night).shown, 0.0);
    }

    #[test]
    fn off_until_morning_is_after_the_night_not_before() {
        let n = light();
        let now = unix_now();
        let t = n.morning_after(now);
        assert!(t > now && t <= now + 36 * 3600);
        let (_, minute, _) = local(t);
        // The clearing ends 30m after 07:00.
        assert!((minute - (7.0 * 60.0 + 30.0)).abs() <= 1.0, "{minute}");
    }

    #[test]
    fn moving_is_false_when_unavailable_refused_or_picking() {
        let mut n = light();
        let target = n.target(unix_now());
        n.shown = if target > 0.5 { 0.0 } else { 1.0 };
        assert!(n.moving());

        n.available = false;
        assert!(!n.moving());
        n.available = true;

        n.refused = true;
        assert!(!n.moving());
        n.refused = false;

        n.set_picking(true);
        assert!(!n.moving());
    }

    #[test]
    fn a_picker_that_never_closes_is_forgotten() {
        let mut n = light();
        n.ask_picking(true);
        // Hyprland's socket saying nothing is open doesn't end what a
        // picker asked for.
        n.set_picking(false);
        assert!(n.picking());
        n.asked_until = Some(Instant::now());
        assert!(!n.picking());
        n.ask_picking(true);
        n.ask_picking(false);
        assert!(!n.picking());
    }
}
