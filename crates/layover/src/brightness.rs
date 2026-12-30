//! The monitors' own brightness, over DDC/CI with `ddcutil`: the level the
//! hour calls for, the level you hold, and the one thread that writes it.
//! What percent a time of day gets is `layover_core::brightness`.

use crate::daemon::Msg;
use crate::desk;
use crate::log::log;
use crate::nightlight::{hm, local, unix_now, when};
use layover_core::board::BrightnessView;
use layover_core::brightness::{
    Brightness, LEVELS, Link, is_night, parse_detect, parse_getvcp, raw,
};
use layover_core::warm::Warm;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a monitor that was just woken or plugged in is left alone.
const SETTLE: Duration = Duration::from_secs(4);
/// The least time between two writes. Only the newest level is written, so
/// a slider dragged across its range is a few writes, not a hundred.
const GAP: Duration = Duration::from_millis(150);
/// How long `ddcutil` gets to list the monitors, and to read or write one.
const DETECT_FOR: Duration = Duration::from_secs(30);
const TALK_FOR: Duration = Duration::from_secs(10);
/// Failures in a row before a monitor counts as not answering. DDC/CI drops
/// a message now and then.
const MISSES: u32 = 3;
/// How often a missing program or permission is looked for again.
const SETUP_EVERY: Duration = Duration::from_secs(60);

/// How long to leave a monitor that failed `misses` times in a row: 2 s,
/// doubling to 5 minutes.
fn backoff(misses: u32) -> Duration {
    Duration::from_secs((1u64 << misses.min(9)).min(300))
}

/// `ddcutil`, when it is there and may use the bus, or why not.
pub fn ready() -> Result<PathBuf, String> {
    let prog = crate::feeds::resolve("ddcutil").ok_or("the ddcutil program is not installed")?;
    let buses: Vec<PathBuf> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("i2c-"))
        .map(|e| e.path())
        .collect();
    if buses.is_empty() {
        return Err("there is no /dev/i2c-* (load the i2c-dev kernel module)".into());
    }
    let open = |p: &PathBuf| std::fs::OpenOptions::new().read(true).write(true).open(p).is_ok();
    if !buses.iter().any(open) {
        return Err("no permission to use /dev/i2c-* (ddcutil's udev rule grants it: \
                    `sudo udevadm trigger --subsystem-match=i2c-dev`, or restart)"
            .into());
    }
    Ok(prog)
}

/// How the worker is getting on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Which look for monitors ([`Want::look`]) it is about.
    look: u64,
    /// It found monitors to set.
    ready: bool,
    /// What is wrong, in a sentence.
    trouble: Option<String>,
}

/// What the worker should make true. The daemon changes it and never waits.
#[derive(Default)]
struct Want {
    level: Option<u8>,
    /// Only these monitors (`brightness.displays`).
    displays: Vec<String>,
    /// The screens are dark: leave the monitors alone.
    paused: bool,
    /// Goes up to have the monitors looked for again.
    look: u64,
    /// Write even what the monitors were last set to: their own buttons may
    /// have changed it since.
    force: bool,
    /// Not before this.
    after: Option<Instant>,
}

type Shared = Arc<(Mutex<Want>, Condvar)>;

fn lock(shared: &Shared) -> MutexGuard<'_, Want> {
    shared.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One connection, and what is known of the monitor behind it.
struct Panel {
    link: Link,
    /// The largest value it counts to, once read.
    max: Option<u16>,
    /// The value it has, as last read or written.
    at: Option<u16>,
    misses: u32,
    /// When it may be spoken to again.
    due: Instant,
}

impl Panel {
    fn set_to(&self, level: u8) -> bool {
        self.max.is_some_and(|max| self.at == Some(raw(level, max)))
    }

    /// Bring it to `level`, reading its range and value first when they
    /// aren't known.
    fn write(&mut self, prog: &str, level: u8) -> Result<(), String> {
        let bus = self.link.bus.to_string();
        let max = match self.max {
            Some(max) => max,
            None => {
                let args = ["--bus", &bus, "--brief", "getvcp", "10"];
                let ran = desk::run(prog, &args, TALK_FOR)?;
                let (now, max) = parse_getvcp(&ran.out).ok_or_else(|| ran.said())?;
                self.at = Some(now);
                self.max = Some(max);
                max
            }
        };
        let value = raw(level, max);
        if self.at == Some(value) {
            return Ok(());
        }
        // Unknown until the write is known to have worked.
        self.at = None;
        let ran = desk::run(prog, &["--bus", &bus, "setvcp", "10", &value.to_string()], TALK_FOR)?;
        if !ran.ok {
            return Err(ran.said());
        }
        self.at = Some(value);
        Ok(())
    }
}

/// The one thread that runs `ddcutil`: commands never overlap on the bus,
/// also when one monitor answers on two of its inputs.
fn work(shared: Shared, tx: Sender<Msg>) {
    let mut panels: Vec<Panel> = Vec::new();
    let mut found = false;
    let mut look_at = Instant::now();
    let mut looks = 0;
    let mut told = Report::default();
    let mut seen = 0;
    let mut logged = None;
    loop {
        let (level, displays) = {
            let mut want = lock(&shared);
            loop {
                if want.look != seen {
                    seen = want.look;
                    (found, looks, look_at) = (false, 0, Instant::now());
                }
                if std::mem::take(&mut want.force) {
                    for p in &mut panels {
                        p.at = None;
                        p.due = p.due.min(Instant::now() + GAP);
                    }
                }
                let now = Instant::now();
                let next = match want.level.filter(|_| !want.paused) {
                    None => None,
                    Some(_) if !found => Some(look_at),
                    Some(level) => next_panel(&panels, level).map(|i| panels[i].due),
                }
                .map(|t| want.after.map_or(t, |a| a.max(t)));
                want = match next {
                    Some(t) if t <= now => break (want.level, want.displays.clone()),
                    Some(t) => {
                        let wait = shared.1.wait_timeout(want, t - now);
                        wait.unwrap_or_else(PoisonError::into_inner).0
                    }
                    None => shared.1.wait(want).unwrap_or_else(PoisonError::into_inner),
                };
            }
        };
        let Some(level) = level else { continue };
        let report = if !found {
            match look(&displays) {
                Ok(links) => {
                    let names: Vec<String> = links.iter().map(Link::name).collect();
                    log(&format!("brightness: found {}", names.join(", ")));
                    let due = Instant::now();
                    panels = links
                        .into_iter()
                        .map(|link| Panel { link, max: None, at: None, misses: 0, due })
                        .collect();
                    (found, logged) = (true, None);
                    Report { look: seen, ready: true, trouble: None }
                }
                Err((why, again)) => {
                    // Looking talks to every monitor: less and less often.
                    let wait = Duration::from_secs((30u64 << looks.min(6)).min(1800));
                    look_at = Instant::now() + if again { wait } else { SETUP_EVERY };
                    looks += 1;
                    Report { look: seen, ready: false, trouble: Some(why) }
                }
            }
        } else if let Some(i) = next_panel(&panels, level) {
            let p = &mut panels[i];
            let done = crate::feeds::resolve("ddcutil")
                .ok_or_else(|| "the ddcutil program is not installed".to_string())
                .and_then(|prog| p.write(&prog.to_string_lossy(), level));
            match done {
                Ok(()) => (p.misses, p.due) = (0, Instant::now() + GAP),
                Err(why) => {
                    p.misses += 1;
                    p.due = Instant::now() + backoff(p.misses);
                    if p.misses == MISSES {
                        log(&format!("brightness: {} doesn't answer: {why}", p.link.name()));
                    }
                }
            }
            let trouble =
                silent(&panels).map(|p| format!("{} doesn't answer DDC/CI", p.link.name()));
            Report { look: seen, ready: true, trouble }
        } else {
            continue;
        };
        if told != report {
            // Asked for a level again, it is the same trouble.
            if !report.ready && logged != report.trouble {
                logged = report.trouble.clone();
                log(&format!("brightness: {}", logged.as_deref().unwrap_or_default()));
            }
            told = report.clone();
            if tx.send(Msg::Ddc(report)).is_err() {
                return;
            }
        }
    }
}

/// The other connections to `p`'s monitor: one split between two inputs may
/// answer on one of them only.
fn twins<'a>(panels: &'a [Panel], p: &'a Panel) -> impl Iterator<Item = &'a Panel> {
    panels.iter().filter(|o| o.link.bus != p.link.bus && o.link.same_monitor(&p.link))
}

/// A monitor that answers on none of its connections.
fn silent(panels: &[Panel]) -> Option<&Panel> {
    let mute = |p: &Panel| p.misses >= MISSES;
    panels.iter().find(|p| mute(p) && twins(panels, p).all(mute))
}

/// The panel to write next to have them all at `level`: the one that may be
/// spoken to first, so that none waits behind another. One that doesn't
/// answer comes last, since asking it takes seconds.
fn next_panel(panels: &[Panel], level: u8) -> Option<usize> {
    (0..panels.len())
        .filter(|&i| {
            let p = &panels[i];
            !p.set_to(level) && !(p.misses >= MISSES && twins(panels, p).any(|o| o.set_to(level)))
        })
        .min_by_key(|&i| (panels[i].misses >= MISSES, panels[i].due))
}

/// The monitors to set, or why there are none and whether that took asking
/// them.
fn look(displays: &[String]) -> Result<Vec<Link>, (String, bool)> {
    let prog = ready().map_err(|e| (e, false))?;
    let ran = desk::run(&prog.to_string_lossy(), &["detect", "--brief"], DETECT_FOR)
        .map_err(|e| (e, true))?;
    let links = parse_detect(&ran.out);
    if links.is_empty() {
        let why = "no monitor answers DDC/CI (some have a setting for it in their own menu)";
        return Err((why.into(), true));
    }
    let names: Vec<String> = links.iter().map(Link::name).collect();
    let links: Vec<Link> = links.into_iter().filter(|l| l.wanted(displays)).collect();
    if links.is_empty() {
        let names = names.join(", ");
        return Err((format!("brightness.displays names none of the monitors ({names})"), true));
    }
    Ok(links)
}

/// A level you set, until Unix second `until`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hold {
    level: u8,
    until: u64,
}

fn hold_file() -> PathBuf {
    layover_core::paths::state_dir().join("brightness-hold")
}

fn read_hold(text: &str, now: u64) -> Option<Hold> {
    let (level, until) = text.trim().split_once(' ')?;
    let hold = Hold { level: level.parse().ok()?, until: until.parse().ok()? };
    // Its end can't be further off than the morning after next.
    (LEVELS.contains(&hold.level) && hold.until < now + 3 * 86_400).then_some(hold)
}

pub struct Dimmer {
    cfg: Brightness,
    /// The hours it follows ([`Brightness::hours`]).
    hours: Warm,
    hold: Option<Hold>,
    report: Report,
    /// The last look asked for.
    look: u64,
    /// The worker's orders, from the first time brightness is on.
    worker: Option<Shared>,
    tx: Sender<Msg>,
}

impl Dimmer {
    pub fn new(cfg: &Brightness, warm: &Warm, tx: Sender<Msg>) -> Dimmer {
        let hold =
            std::fs::read_to_string(hold_file()).ok().and_then(|t| read_hold(&t, unix_now()));
        let mut d = Dimmer {
            cfg: Brightness::default(),
            hours: warm.clone(),
            hold,
            report: Report::default(),
            look: 0,
            worker: None,
            tx,
        };
        d.set_config(cfg, warm);
        d
    }

    /// Go by another `[brightness]` or other hours. Turned off, the monitors
    /// keep the level they have.
    pub fn set_config(&mut self, cfg: &Brightness, warm: &Warm) {
        let look = cfg.enabled && (!self.cfg.enabled || cfg.displays != self.cfg.displays);
        self.cfg = cfg.clone();
        self.hours = cfg.hours(warm);
        if self.cfg.enabled && self.worker.is_none() {
            let shared = Shared::default();
            let (theirs, tx) = (shared.clone(), self.tx.clone());
            match std::thread::Builder::new()
                .name("brightness".into())
                .spawn(move || work(theirs, tx))
            {
                Ok(_) => self.worker = Some(shared),
                Err(e) => log(&format!("brightness: can't start its thread: {e}")),
            }
        }
        self.tell(|want| {
            want.displays = cfg.displays.clone();
            if !cfg.enabled {
                want.level = None;
            }
        });
        if look {
            self.report = Report::default();
            self.look_again(None);
        }
    }

    /// Have the monitors looked for again, not before `after`.
    fn look_again(&mut self, after: Option<Instant>) {
        self.look += 1;
        self.tell(|want| {
            want.look = self.look;
            want.after = after.or(want.after);
        });
    }

    fn tell(&self, change: impl FnOnce(&mut Want)) {
        if let Some(shared) = &self.worker {
            change(&mut lock(shared));
            shared.1.notify_one();
        }
    }

    /// The local minute at `unix`, and the minutes the night starts and
    /// ends that day.
    fn clock(&self, unix: u64) -> (f64, f64, f64) {
        let (day, minute, offset) = local(unix);
        let (from, until) = self.hours.times(day, offset);
        (minute, from, until)
    }

    fn night(&self, unix: u64) -> bool {
        let (minute, from, until) = self.clock(unix);
        is_night(minute, from, until)
    }

    /// The level the monitors should have at `unix`.
    fn level(&self, unix: u64) -> u8 {
        let left = match self.hold {
            Some(h) if unix < h.until => return h.level,
            Some(h) if unix < h.until + self.hours.fade.0.as_secs() => {
                Some((h.level, (unix - h.until) as f64 / 60.0))
            }
            _ => None,
        };
        let (minute, from, until) = self.clock(unix);
        self.cfg.level_at(&self.hours, minute, from, until, left)
    }

    /// When a hold that starts now ends: as the next fade begins, or with
    /// `until_morning` the next one that brightens.
    fn hold_end(&self, now: u64, until_morning: bool) -> u64 {
        let mut night = self.night(now);
        for m in 1..=48 * 60 {
            let t = (now / 60 + m) * 60;
            let then = self.night(t);
            if then != night && !(until_morning && then) {
                return t;
            }
            night = then;
        }
        now + 86_400
    }

    /// `layover brightness` and the drawer's slider.
    pub fn ask(
        &mut self,
        level: Option<u8>,
        until_morning: bool,
        auto: bool,
    ) -> Result<BrightnessView, String> {
        if !self.cfg.enabled {
            return Err("brightness is off in layover.toml (brightness.enabled)".into());
        }
        let hold = match level {
            _ if auto => None,
            Some(level) if !LEVELS.contains(&level) => {
                return Err(format!("{level} is not a brightness: 10 to 100"));
            }
            Some(level) => Some(Hold { level, until: self.hold_end(unix_now(), until_morning) }),
            None => return Ok(self.words(unix_now())),
        };
        if !self.report.ready
            && let Some(why) = &self.report.trouble
        {
            let why = format!("can't set the brightness: {why}");
            // It may have been put right since.
            self.look_again(None);
            return Err(why);
        }
        self.set_hold(hold);
        let now = unix_now();
        let level = Some(self.level(now));
        // Together, or the old level would be written once more first.
        self.tell(|want| (want.level, want.force) = (level, true));
        Ok(self.words(now))
    }

    fn set_hold(&mut self, hold: Option<Hold>) {
        // A drag of the slider is one line in the log, not one per step.
        if hold.map(|h| h.until) != self.hold.map(|h| h.until) {
            log(&match hold {
                Some(h) => {
                    format!(
                        "brightness held at {}% until {}",
                        h.level,
                        crate::log::clock_at(h.until)
                    )
                }
                None => "brightness follows the hour again".into(),
            });
        }
        self.hold = hold;
        let _ = match hold {
            Some(h) => {
                let _ = std::fs::create_dir_all(layover_core::paths::state_dir());
                std::fs::write(hold_file(), format!("{} {}", h.level, h.until))
            }
            None => std::fs::remove_file(hold_file()),
        };
    }

    /// Hand the worker the level for now. While the screens are `dark` it
    /// leaves the monitors alone: one in standby doesn't answer and may wake,
    /// and one showing black could light up its own menu. What the hour
    /// changed meanwhile is written once they are back.
    pub fn step(&mut self, dark: bool) {
        if !self.cfg.enabled {
            return;
        }
        let now = unix_now();
        if self.hold.is_some_and(|h| now >= h.until + self.hours.fade.0.as_secs()) {
            self.set_hold(None);
        }
        let level = Some(self.level(now));
        let Some(shared) = &self.worker else { return };
        let mut want = lock(shared);
        if want.level == level && want.paused == dark {
            return;
        }
        if want.paused && !dark {
            want.after = Some(Instant::now() + SETTLE);
        }
        (want.level, want.paused) = (level, dark);
        drop(want);
        shared.1.notify_one();
    }

    /// A monitor was plugged in or its link came back.
    pub fn output_added(&mut self) {
        self.look_again(Some(Instant::now() + SETTLE));
    }

    pub fn reported(&mut self, report: Report) {
        // One about monitors that are being looked for again says nothing.
        if report.look == self.look {
            self.report = report;
        }
    }

    /// The drawer's card, while brightness is turned on.
    pub fn view(&self) -> Option<BrightnessView> {
        self.cfg.enabled.then(|| self.words(unix_now()))
    }

    fn words(&self, now: u64) -> BrightnessView {
        let percent = self.level(now);
        let (minute, from, until) = self.clock(now);
        let night = is_night(minute, from, until);
        let (start, end, next) =
            if night { (from, self.cfg.night, until) } else { (until, self.cfg.day, from) };
        let held = self.hold.filter(|h| now < h.until);
        // What a hold left behind fades from its end, not from the hour.
        let fading = self.hold.is_some()
            || (minute - start).rem_euclid(1440.0) * 60.0 < self.hours.fade.0.as_secs_f64();
        let headline = match (&self.report.trouble, held) {
            (Some(why), _) => {
                let mut why = why.clone();
                if let Some(first) = why.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                why
            }
            _ if !self.report.ready => "Looking for monitors".into(),
            (_, Some(h)) => {
                format!("Held at {percent}% until {}", &crate::log::clock_at(h.until)[..5])
            }
            _ if fading && percent > end => format!("Dimming, {percent}% now"),
            _ if fading && percent < end => format!("Brightening, {percent}% now"),
            _ => format!("{percent}% until {}", hm(next)),
        };
        BrightnessView {
            percent,
            headline,
            summary: format!(
                "{}% by day, {}% from {} to {}, {} fades",
                self.cfg.day,
                self.cfg.night,
                when(self.hours.from, from),
                when(self.hours.until, until),
                self.hours.fade
            ),
            held: held.is_some(),
            until_morning: held.is_some_and(|h| !self.night(h.until)),
            unavailable: !self.report.ready || self.report.trouble.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimmer() -> Dimmer {
        let (cfg, hours) = (Brightness { enabled: true, ..Default::default() }, Warm::default());
        let tx = std::sync::mpsc::channel().0;
        Dimmer { cfg, hours, hold: None, report: Report::default(), look: 0, worker: None, tx }
    }

    /// The next Unix second it is `hour` o'clock here.
    fn next(hour: f64) -> u64 {
        let now = unix_now() / 60 * 60;
        (0..=26 * 60).map(|m| now + m * 60).find(|&t| local(t).1 == hour * 60.0).unwrap()
    }

    #[test]
    fn a_hold_ends_as_the_next_fade_begins_or_in_the_morning() {
        let d = dimmer();
        let ends = |hour: f64, until_morning| local(d.hold_end(next(hour), until_morning)).1 / 60.0;
        assert_eq!((ends(12.0, false), ends(12.0, true)), (20.0, 7.0));
        assert_eq!((ends(22.0, false), ends(22.0, true)), (7.0, 7.0));
        assert_eq!((ends(20.0, false), ends(7.0, false)), (7.0, 20.0));
    }

    #[test]
    fn after_a_hold_the_fade_starts_from_it() {
        let mut d = dimmer();
        let until = next(20.0);
        d.hold = Some(Hold { level: 60, until });
        assert_eq!(d.level(until - 60), 60);
        assert_eq!(d.level(until), 60, "not the day's 85 first");
        assert_eq!(d.level(until + 30 * 60), 35);
    }

    #[test]
    fn a_monitor_split_in_two_needs_one_answer() {
        let panel = |bus, at, misses| Panel {
            link: Link { bus, connector: String::new(), monitor: "SAM:G9:1".into() },
            max: Some(100),
            at,
            misses,
            due: Instant::now(),
        };
        let panels = [panel(3, Some(60), 0), panel(4, None, MISSES)];
        assert_eq!(next_panel(&panels, 60), None, "the silent half is left alone");
        assert_eq!(next_panel(&panels, 50), Some(0));
        assert!(silent(&panels).is_none(), "also while the other half is on its way");
        assert!(silent(&[panel(3, None, MISSES), panel(4, None, MISSES)]).is_some());
        let both = [panel(3, Some(60), 0), panel(4, Some(50), 0)];
        assert_eq!(next_panel(&both, 60), Some(1), "a half that answers is set too");
    }
}
