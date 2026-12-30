//! The line: the other tools on the desk, read from the lamp each one prints
//! for waybar (text, class, tooltip). The daemon runs their `bar` commands
//! and hands the lines here; everything in this file is pure.
//!
//! Privacy: a row on the Departure Board carries states and counts only.
//! Song titles, meeting names, secret names and task text never leave the
//! lamp line: nothing here copies free text from one into a row.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A tool Layover reads. The order is the board's row order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Feed {
    Timetable,
    Switchyard,
    Waybill,
    SignalBox,
    Roundhouse,
    Tablet,
    Logbook,
    Tannoy,
}

impl Feed {
    pub const ALL: [Feed; 8] = [
        Feed::Timetable,
        Feed::Switchyard,
        Feed::Waybill,
        Feed::SignalBox,
        Feed::Roundhouse,
        Feed::Tablet,
        Feed::Logbook,
        Feed::Tannoy,
    ];

    /// The config key, and the name in logs.
    pub fn key(self) -> &'static str {
        match self {
            Feed::Timetable => "timetable",
            Feed::Switchyard => "switchyard",
            Feed::Waybill => "waybill",
            Feed::SignalBox => "signal_box",
            Feed::Roundhouse => "roundhouse",
            Feed::Tablet => "tablet",
            Feed::Logbook => "logbook",
            Feed::Tannoy => "tannoy",
        }
    }

    /// The board's FROM column.
    pub fn board_name(self) -> &'static str {
        match self {
            Feed::Timetable => "TIMETABLE",
            Feed::Switchyard => "SWITCHYARD",
            Feed::Waybill => "WAYBILL",
            Feed::SignalBox => "SIGNAL BOX",
            Feed::Roundhouse => "ROUNDHOUSE",
            Feed::Tablet => "TABLET",
            Feed::Logbook => "LOGBOOK",
            Feed::Tannoy => "TANNOY",
        }
    }

    /// Map a Gantry lamp id (from `bar_anchor::catalog`) to a Layover feed.
    pub fn from_gantry_id(id: &str) -> Option<Feed> {
        match id.trim() {
            "timetable" => Some(Feed::Timetable),
            "switchyard" => Some(Feed::Switchyard),
            "waybill" => Some(Feed::Waybill),
            "broker" | "credential-broker" | "signal-box" => Some(Feed::SignalBox),
            "roundhouse" => Some(Feed::Roundhouse),
            "tablet" => Some(Feed::Tablet),
            "logbook" => Some(Feed::Logbook),
            "tannoy" => Some(Feed::Tannoy),
            _ => None,
        }
    }
}

/// When a fallback `<app> bar` feed child needs to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedNeed {
    /// Disabled (its configured command is empty).
    Off,
    /// Needed even while idle (holds or cheap mode depend on it).
    Always,
    /// Needed only while `layover saver` is active (board rows only).
    SaverOnly,
}

/// Classify whether a fallback feed command runs while idle or only during saver runs.
pub fn feed_need(feed: Feed, cfg: &crate::config::Feeds) -> FeedNeed {
    if cfg.command(feed).is_empty() {
        return FeedNeed::Off;
    }
    match feed {
        Feed::Timetable if cfg.hold_meeting => FeedNeed::Always,
        Feed::Logbook if cfg.hold_on_air => FeedNeed::Always,
        Feed::Switchyard | Feed::Roundhouse if cfg.cheap => FeedNeed::Always,
        _ => FeedNeed::SaverOnly,
    }
}

/// One lamp line as waybar reads it. `class` may be a string or a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LampLine {
    /// The text with Pango markup removed.
    pub text: String,
    pub classes: Vec<String>,
    pub tooltip: String,
}

impl LampLine {
    pub fn has(&self, class: &str) -> bool {
        self.classes.iter().any(|c| c == class)
    }
}

#[derive(Deserialize)]
struct RawLamp {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    class: Option<serde_json::Value>,
    #[serde(default)]
    tooltip: Option<String>,
}

fn raw_to_lamp(raw: RawLamp) -> LampLine {
    let classes = match raw.class {
        Some(serde_json::Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
        Some(serde_json::Value::Array(a)) => a
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .flat_map(|s| s.split_whitespace().map(str::to_string).collect::<Vec<_>>())
            .collect(),
        _ => Vec::new(),
    };
    LampLine {
        text: strip_markup(raw.text.as_deref().unwrap_or_default()),
        classes,
        tooltip: strip_markup(raw.tooltip.as_deref().unwrap_or_default()),
    }
}

/// Read one line of a `bar` stream. None for anything that isn't a lamp.
pub fn parse_lamp(line: &str) -> Option<LampLine> {
    let raw: RawLamp = serde_json::from_str(line.trim()).ok()?;
    Some(raw_to_lamp(raw))
}

/// One NDJSON line received on Gantry's `subscribe_lamps` socket stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GantryLine {
    /// Subscription acknowledgement (`{"reply":"ok"}`).
    Ok,
    /// Error reply (`{"reply":"error",...}` or `{"error":...}`), e.g. unsupported command.
    Error,
    /// A lamp frame mapped to one of Layover's feeds.
    Lamp(Feed, LampLine),
    /// A valid message for another lamp or an empty frame.
    Ignored,
    /// Malformed JSON or unrecognized envelope.
    Invalid,
}

/// Parse one line from Gantry's `subscribe_lamps` NDJSON stream.
pub fn parse_gantry_line(line: &str) -> GantryLine {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
        return GantryLine::Invalid;
    };
    let Some(obj) = v.as_object() else {
        return GantryLine::Invalid;
    };
    if let Some(reply) = obj.get("reply").and_then(|r| r.as_str()) {
        return match reply {
            "ok" => GantryLine::Ok,
            "error" => GantryLine::Error,
            _ => GantryLine::Invalid,
        };
    }
    if obj.contains_key("error") {
        return GantryLine::Error;
    }
    let Some(id) = obj.get("id").and_then(|i| i.as_str()) else {
        return GantryLine::Invalid;
    };
    let Some(feed) = Feed::from_gantry_id(id) else {
        return GantryLine::Ignored;
    };
    let frame = obj.get("frame").unwrap_or(&v);
    if frame.is_null() {
        return GantryLine::Ignored;
    }
    if !frame.is_object() {
        return GantryLine::Invalid;
    }
    match serde_json::from_value::<RawLamp>(frame.clone()) {
        Ok(raw) => GantryLine::Lamp(feed, raw_to_lamp(raw)),
        Err(_) => GantryLine::Invalid,
    }
}

/// Tracks the last emitted [`Reading`] per feed so unchanged updates are skipped.
#[derive(Clone, Debug, Default)]
pub struct ReadingDedup {
    last: BTreeMap<Feed, Reading>,
}

impl ReadingDedup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `Some(reading)` only when `reading` differs from the last one emitted for `feed`.
    pub fn update(&mut self, feed: Feed, reading: Reading) -> Option<Reading> {
        if self.last.get(&feed) == Some(&reading) {
            return None;
        }
        self.last.insert(feed, reading.clone());
        Some(reading)
    }

    /// Clears `feed`; returns `true` if a previous reading was stored.
    pub fn clear(&mut self, feed: Feed) -> bool {
        self.last.remove(&feed).is_some()
    }
}

/// Drop Pango tags and the few entities waybar text uses.
fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&#39;", "'")
}

/// The first whole number in `s`.
fn first_number(s: &str) -> Option<u32> {
    let digits: String =
        s.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// The number in a "… in 7m" or "… 9m left" phrase, without the title
/// before it.
fn minutes_after(s: &str, before: &str) -> Option<u32> {
    let at = s.rfind(before)?;
    let rest = &s[at + before.len()..];
    let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if n.is_empty() || !rest[n.len()..].starts_with('m') {
        return None;
    }
    n.parse().ok()
}

fn minutes_before(s: &str, after: &str) -> Option<u32> {
    let at = s.find(after)?;
    let head = &s[..at];
    let n: String = head
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    n.parse().ok()
}

/// Minutes in the span that ends right before `after`: `9m`, `1h 30m`.
fn span_before(s: &str, after: &str) -> Option<u32> {
    let head = &s[..s.find(after)?];
    let mins = minutes_before(s, after)?;
    let before = head.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
    let hours = before.strip_suffix('h').map_or(Some(0), |h| {
        let digits = h.len() - h.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        h[h.len() - digits..].parse().ok()
    })?;
    Some(hours * 60 + mins)
}

/// `9M`, `1H 30M`: what the board's STATUS column has room for.
fn board_span(m: u32) -> String {
    if m >= 60 { format!("{}H {:02}M", m / 60, m % 60) } else { format!("{m}M") }
}

/// A row's mood, which colors its STATUS column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Calm,
    Busy,
    Alert,
    Quiet,
}

/// One row on the Departure Board. Uppercase, states and counts only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub what: String,
    pub from: String,
    pub status: String,
    pub tone: Tone,
}

/// Longest WHAT and STATUS the board has room for.
pub const WHAT_MAX: usize = 22;
pub const STATUS_MAX: usize = 10;

fn row(feed: Feed, what: impl Into<String>, status: impl Into<String>, tone: Tone) -> Row {
    let cut = |s: String, n: usize| s.chars().take(n).collect::<String>();
    Row {
        what: cut(what.into(), WHAT_MAX),
        from: feed.board_name().into(),
        status: cut(status.into(), STATUS_MAX),
        tone,
    }
}

/// What one lamp says, in the terms Layover cares about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub row: Option<Row>,
    /// Logbook is recording or dictating.
    pub on_air: bool,
    /// Timetable says a meeting is soon (its 10 minutes) or starting.
    pub meeting_soon: bool,
    /// Switchyard has a heavy build on the main line or waiting for it.
    pub heavy_build: bool,
    /// Roundhouse warns about heat.
    pub hot: bool,
}

/// Read one tool's lamp.
pub fn read(feed: Feed, lamp: &LampLine) -> Reading {
    let mut r = Reading::default();
    match feed {
        Feed::Timetable => {
            r.row = Some(if lamp.has("now") {
                r.meeting_soon = true;
                row(feed, "MEETING STARTS", "NOW", Tone::Alert)
            } else if lamp.has("soon") {
                r.meeting_soon = true;
                let n = minutes_after(&lamp.text, " in ").map(|n| format!("IN {n}M"));
                row(feed, "MEETING", n.unwrap_or_else(|| "SOON".into()), Tone::Busy)
            } else if lamp.has("in") {
                // "LEFT" only where it fits beside the time.
                let n = span_before(&lamp.text, "m left")
                    .map(|n| if n >= 60 { board_span(n) } else { format!("{n}M LEFT") });
                row(feed, "IN A MEETING", n.unwrap_or_else(|| "NOW".into()), Tone::Busy)
            } else if lamp.has("next") {
                let n = minutes_after(&lamp.text, " in ").map(|n| format!("IN {n}M"));
                row(feed, "MEETING", n.unwrap_or_else(|| "LATER".into()), Tone::Calm)
            } else if lamp.has("focus") {
                row(feed, "FOCUS BLOCK", "ON", Tone::Calm)
            } else if lamp.has("own") {
                row(feed, "YOUR OWN TIME", "ON", Tone::Calm)
            } else if lamp.has("away") {
                row(feed, "AWAY", "QUIET", Tone::Quiet)
            } else if lamp.has("quiet") {
                row(feed, "CALENDAR", "QUIET", Tone::Quiet)
            } else if lamp.has("offline") {
                row(feed, "CALENDAR", "OFFLINE", Tone::Quiet)
            } else {
                row(feed, "NO MEETING SOON", "FREE", Tone::Calm)
            });
        }
        Feed::Switchyard => {
            let n = first_number(&lamp.text).filter(|n| *n > 1);
            let builds = n.map(|n| format!("{n} BUILDS")).unwrap_or_else(|| "BUILD".into());
            r.row = Some(if lamp.has("failed") {
                row(feed, builds, "FAILED", Tone::Alert)
            } else if lamp.has("building") {
                r.heavy_build = true;
                row(feed, builds, "BUILDING", Tone::Busy)
            } else if lamp.has("queued") {
                r.heavy_build = true;
                row(feed, builds, "QUEUED", Tone::Busy)
            } else if lamp.has("running") {
                let tasks = n.map(|n| format!("{n} TASKS")).unwrap_or_else(|| "TASK".into());
                row(feed, tasks, "RUNNING", Tone::Calm)
            } else if lamp.has("overdue") {
                // A scheduled run that did not happen, or a file it can't read.
                row(feed, "BUILDS", "CHECK", Tone::Busy)
            } else if lamp.has("ok") {
                row(feed, builds, "OK", Tone::Calm)
            } else if lamp.has("offline") {
                row(feed, "BUILDS", "OFFLINE", Tone::Quiet)
            } else {
                row(feed, "BUILDS", "ALL QUIET", Tone::Calm)
            });
        }
        Feed::Waybill => {
            let waiting = lamp
                .tooltip
                .lines()
                .filter(|l| l.contains("on you") && l.contains("wait"))
                .find_map(|l| minutes_before(l, " task"));
            r.row = Some(if lamp.has("error") || lamp.has("offline") {
                row(feed, "TASKS", "OFFLINE", Tone::Quiet)
            } else if lamp.has("alarm") {
                // Its first line is the titles, which stay off the board.
                row(feed, "A TASK'S ALARM", "ALARM", Tone::Alert)
            } else {
                match waiting.or_else(|| first_number(&lamp.text)) {
                    Some(1) => row(feed, "1 TASK WAITS ON YOU", "WAITING", Tone::Busy),
                    Some(n) if n > 0 => {
                        row(feed, format!("{n} TASKS WAIT ON YOU"), "WAITING", Tone::Busy)
                    }
                    _ => row(feed, "NOTHING WAITS ON YOU", "CLEAR", Tone::Calm),
                }
            });
        }
        Feed::SignalBox => {
            let n = first_number(&lamp.text).unwrap_or(0);
            r.row = Some(if lamp.has("asking") {
                row(feed, "AGENT ASKS FOR A KEY", "TOUCH KEY", Tone::Alert)
            } else if lamp.has("missed") {
                row(feed, "A REQUEST", "MISSED", Tone::Alert)
            } else if lamp.has("ending") {
                row(feed, "GRANT", "ENDING", Tone::Busy)
            } else if lamp.has("live") && n > 0 {
                let what = if n == 1 { "1 GRANT".to_string() } else { format!("{n} GRANTS") };
                row(feed, what, "LIVE", Tone::Busy)
            } else if lamp.has("error") || lamp.has("offline") {
                row(feed, "SECRETS", "OFFLINE", Tone::Quiet)
            } else if lamp.has("locked") {
                row(feed, "SECRETS", "LOCKED", Tone::Calm)
            } else {
                row(feed, "SECRETS", "QUIET", Tone::Calm)
            });
        }
        Feed::Roundhouse => {
            let warned = lamp.has("heads-up") || lamp.has("act");
            r.hot = warned
                && lamp
                    .tooltip
                    .lines()
                    .any(|l| l.trim_start().starts_with('•') && l.contains("°C"));
            r.row = Some(if lamp.has("act") {
                row(feed, "MACHINE", "NEEDS YOU", Tone::Alert)
            } else if lamp.has("heads-up") {
                row(feed, "MACHINE", "HEADS UP", Tone::Busy)
            } else if lamp.has("offline") {
                row(feed, "MACHINE", "OFFLINE", Tone::Quiet)
            } else {
                row(feed, "MACHINE", "FIT TO RUN", Tone::Calm)
            });
        }
        Feed::Tablet => {
            r.row = Some(if lamp.has("held") {
                row(feed, "WORK VPN", "UP", Tone::Calm)
            } else if lamp.has("unchecked") {
                row(feed, "WORK VPN", "UNPROVEN", Tone::Calm)
            } else if lamp.has("asking") {
                row(feed, "AGENT ASKS FOR VPN", "ASKED", Tone::Alert)
            } else if lamp.has("portal") {
                row(feed, "NETWORK", "SIGN IN", Tone::Busy)
            } else if lamp.has("down") {
                row(feed, "NETWORK", "DOWN", Tone::Alert)
            } else if lamp.has("degraded") && lamp.has("tunnel") {
                row(feed, "WORK VPN", "CHECK", Tone::Busy)
            } else if lamp.has("degraded") && (lamp.has("lan") || lamp.has("link")) {
                row(feed, "NETWORK", "CHECK", Tone::Busy)
            } else if lamp.has("degraded") && lamp.has("config") {
                row(feed, "VPN SETTINGS", "CHECK", Tone::Busy)
            } else if lamp.has("stale") || lamp.has("degraded") {
                row(feed, "WORK VPN", "STALE", Tone::Busy)
            } else if lamp.has("dropped") || lamp.has("failed") || lamp.has("broken") {
                row(feed, "WORK VPN", "DOWN", Tone::Alert)
            } else if lamp.has("connecting") || lamp.has("signin") {
                row(feed, "WORK VPN", "CONNECTING", Tone::Busy)
            } else if lamp.has("offline") {
                row(feed, "WORK VPN", "OFFLINE", Tone::Quiet)
            } else {
                row(feed, "WORK VPN", "OFF", Tone::Quiet)
            });
        }
        Feed::Logbook => {
            r.on_air = lamp.has("recording") || lamp.has("dictating");
            r.row = Some(if lamp.has("recording") {
                row(feed, "ON AIR", "RECORDING", Tone::Alert)
            } else if lamp.has("dictating") {
                row(feed, "ON AIR", "DICTATING", Tone::Alert)
            } else if lamp.has("processing") || lamp.has("transcribing") {
                row(feed, "TRANSCRIPT", "WORKING", Tone::Busy)
            } else if lamp.has("mic") {
                row(feed, "MIC", "IN USE", Tone::Busy)
            } else if lamp.has("offline") {
                row(feed, "MIC", "OFFLINE", Tone::Quiet)
            } else {
                row(feed, "MIC", "OFF AIR", Tone::Calm)
            });
        }
        Feed::Tannoy => {
            r.row = if lamp.has("playing") {
                Some(row(feed, "MUSIC", "PLAYING", Tone::Calm))
            } else if lamp.has("paused") {
                Some(row(feed, "MUSIC", "PAUSED", Tone::Quiet))
            } else if lamp.has("hidden") {
                Some(row(feed, "MUSIC", "HIDDEN", Tone::Quiet))
            } else {
                None
            };
        }
    }
    r
}

/// Everything the line says, put together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Desk {
    /// The board's rows, in feed order.
    pub rows: Vec<Row>,
    /// Logbook is on air (holds the saver, the lock and the dark).
    pub on_air: bool,
    /// A meeting is soon (holds the saver).
    pub meeting_soon: bool,
    /// Why the saver should draw in cheap mode, if it should.
    pub cheap: Option<String>,
}

/// Put the readings together. `cheap` is `[feeds] cheap`.
pub fn desk(readings: &BTreeMap<Feed, Reading>, cheap: bool) -> Desk {
    let mut d =
        Desk { rows: readings.values().filter_map(|r| r.row.clone()).collect(), ..Desk::default() };
    d.on_air = readings.values().any(|r| r.on_air);
    d.meeting_soon = readings.values().any(|r| r.meeting_soon);
    if cheap {
        let heavy = readings.values().any(|r| r.heavy_build);
        let hot = readings.values().any(|r| r.hot);
        d.cheap = match (heavy, hot) {
            (true, true) => Some("a heavy build runs and the machine is hot".into()),
            (true, false) => Some("a heavy build runs".into()),
            (false, true) => Some("the machine is hot".into()),
            (false, false) => None,
        };
    }
    d
}

/// The saver's subscription: the board's rows and whether to draw cheap.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineUpdate {
    pub rows: Vec<Row>,
    pub cheap: bool,
}

/// Cheap mode: what the saver gives up while a heavy build or a hot machine
/// needs the GPU. Motion stays at full speed, so rule one's dwell is as before.
pub const CHEAP_FPS_DIVISOR: u32 = 2;
pub const CHEAP_SCALE: f32 = 0.5;
pub const CHEAP_DIM: f32 = 0.75;

#[cfg(test)]
mod tests {
    use super::*;

    fn lamp(name: &str) -> LampLine {
        let path = format!("{}/fixtures/lamps/{name}.json", env!("CARGO_MANIFEST_DIR"));
        parse_lamp(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|| panic!("{name}"))
    }

    fn status(feed: Feed, name: &str) -> (String, String, Tone) {
        let r = read(feed, &lamp(name)).row.unwrap();
        (r.what, r.status, r.tone)
    }

    #[test]
    fn a_long_meeting_and_quiet_time_are_told_as_they_are() {
        let of = |class: &str, text: &str| {
            let lamp =
                parse_lamp(&format!(r#"{{"text":"{text}","class":[{class}],"tooltip":""}}"#))
                    .unwrap();
            let r = read(Feed::Timetable, &lamp).row.unwrap();
            (r.what, r.status)
        };
        let is = |a: (String, String), what: &str, status: &str| {
            assert_eq!((a.0.as_str(), a.1.as_str()), (what, status));
        };
        is(of("\"in\"", "Review · 1h 30m left  10:00"), "IN A MEETING", "1H 30M");
        is(of("\"in\"", "Review 2 · 9m left  10:00"), "IN A MEETING", "9M LEFT");
        is(of("\"in\"", "Phase 2 1h 05m left  10:00"), "IN A MEETING", "1H 05M");
        is(of("\"quiet\",\"away\"", "PTO  10:00"), "AWAY", "QUIET");
        is(of("\"quiet\"", "Quiet  10:00"), "CALENDAR", "QUIET");
    }

    #[test]
    fn class_may_be_a_string_or_a_list_and_markup_goes() {
        let l = lamp("timetable-free");
        assert_eq!(l.classes, ["free"]);
        assert_eq!(l.text, "Fri Nov 20  10:19");
        assert_eq!(lamp("yard-idle").classes, ["idle"]);
        assert!(parse_lamp("{not json").is_none());
        assert!(parse_lamp("").is_none());
    }

    #[test]
    fn timetable_counts_down_without_the_title() {
        assert_eq!(
            status(Feed::Timetable, "timetable-soon"),
            ("MEETING".into(), "IN 7M".into(), Tone::Busy)
        );
        assert!(read(Feed::Timetable, &lamp("timetable-soon")).meeting_soon);
        assert!(read(Feed::Timetable, &lamp("timetable-now")).meeting_soon);
        assert_eq!(status(Feed::Timetable, "timetable-next").1, "IN 34M");
        assert!(!read(Feed::Timetable, &lamp("timetable-next")).meeting_soon);
        assert_eq!(status(Feed::Timetable, "timetable-free").1, "FREE");
    }

    #[test]
    fn switchyard_heavy_builds_and_failures() {
        let b = read(Feed::Switchyard, &lamp("yard-building"));
        assert!(b.heavy_build);
        assert_eq!(b.row.unwrap().what, "2 BUILDS");
        assert_eq!(status(Feed::Switchyard, "yard-failed").1, "FAILED");
        assert_eq!(status(Feed::Switchyard, "yard-idle").1, "ALL QUIET");
        let missed = read(
            Feed::Switchyard,
            &LampLine { classes: vec!["overdue".into()], ..lamp("yard-idle") },
        );
        assert_eq!(missed.row.unwrap().status, "CHECK");
    }

    #[test]
    fn waybill_counts_what_waits_on_you() {
        assert_eq!(status(Feed::Waybill, "waybill-needs-you").0, "33 TASKS WAIT ON YOU");
    }

    #[test]
    fn waybill_alarms_before_it_counts() {
        // It still says how many tasks wait, none included.
        assert_eq!(
            status(Feed::Waybill, "waybill-alarm"),
            ("A TASK'S ALARM".into(), "ALARM".into(), Tone::Alert)
        );
    }

    #[test]
    fn tablet_says_what_its_classes_mean() {
        let says = |class: &str| {
            let line = format!(r#"{{"text":"","class":{class},"tooltip":""}}"#);
            let r = read(Feed::Tablet, &parse_lamp(&line).unwrap()).row.unwrap();
            format!("{} {}", r.what, r.status)
        };
        for (class, want) in [
            (r#"["unchecked"]"#, "WORK VPN UNPROVEN"),
            (r#"["asking"]"#, "AGENT ASKS FOR VPN ASKED"),
            (r#"["portal"]"#, "NETWORK SIGN IN"),
            (r#"["down"]"#, "NETWORK DOWN"),
            (r#"["degraded","tunnel"]"#, "WORK VPN CHECK"),
            (r#"["degraded","lan"]"#, "NETWORK CHECK"),
            (r#"["degraded","link"]"#, "NETWORK CHECK"),
            (r#"["degraded","config"]"#, "VPN SETTINGS CHECK"),
            // An older Tablet doesn't say why.
            (r#"["degraded"]"#, "WORK VPN STALE"),
            (r#"["signin"]"#, "WORK VPN CONNECTING"),
        ] {
            assert_eq!(says(class), want, "{class}");
        }
    }

    #[test]
    fn signal_box_asks_for_a_touch() {
        assert_eq!(status(Feed::SignalBox, "broker-asking").1, "TOUCH KEY");
        assert_eq!(status(Feed::SignalBox, "broker-live").0, "2 GRANTS");
    }

    #[test]
    fn roundhouse_is_hot_only_for_heat() {
        assert!(read(Feed::Roundhouse, &lamp("rh-act-hot")).hot);
        assert!(!read(Feed::Roundhouse, &lamp("rh-heads-up-disk")).hot);
    }

    #[test]
    fn logbook_on_air() {
        assert!(read(Feed::Logbook, &lamp("logbook-recording")).on_air);
        assert!(!read(Feed::Logbook, &lamp("logbook-off")).on_air);
    }

    #[test]
    fn tablet_and_tannoy() {
        assert_eq!(status(Feed::Tablet, "tablet-held").1, "UP");
        assert_eq!(status(Feed::Tannoy, "tannoy-paused").1, "PAUSED");
    }

    /// Privacy: no row carries free text from a lamp, only its own words.
    #[test]
    fn rows_never_copy_titles() {
        let pairs = [
            (Feed::Timetable, "timetable-soon"),
            (Feed::Timetable, "timetable-now"),
            (Feed::Timetable, "timetable-next"),
            (Feed::Tannoy, "tannoy-paused"),
            (Feed::Switchyard, "yard-failed"),
            (Feed::SignalBox, "broker-asking"),
            (Feed::SignalBox, "broker-live"),
            (Feed::Waybill, "waybill-alarm"),
        ];
        for (feed, name) in pairs {
            let r = read(feed, &lamp(name)).row.unwrap();
            let all = format!("{} {} {}", r.what, r.from, r.status).to_lowercase();
            for word in ["standup", "design", "review", "removed", "ledger", "artist", "title"] {
                assert!(!all.contains(word), "{name} leaked {word}: {all}");
            }
            assert!(r.what.chars().count() <= WHAT_MAX && r.status.chars().count() <= STATUS_MAX);
        }
    }

    #[test]
    fn the_desk_puts_it_together() {
        let mut m = BTreeMap::new();
        m.insert(Feed::Logbook, read(Feed::Logbook, &lamp("logbook-recording")));
        m.insert(Feed::Switchyard, read(Feed::Switchyard, &lamp("yard-building")));
        m.insert(Feed::Roundhouse, read(Feed::Roundhouse, &lamp("rh-act-hot")));
        let d = desk(&m, true);
        assert!(d.on_air);
        assert_eq!(d.cheap.as_deref(), Some("a heavy build runs and the machine is hot"));
        assert_eq!(
            d.rows.iter().map(|r| r.from.as_str()).collect::<Vec<_>>(),
            ["SWITCHYARD", "ROUNDHOUSE", "LOGBOOK"]
        );
        assert_eq!(desk(&m, false).cheap, None);
    }

    #[test]
    fn gantry_lamp_ids_and_lines_map_to_feeds() {
        assert_eq!(Feed::from_gantry_id("timetable"), Some(Feed::Timetable));
        assert_eq!(Feed::from_gantry_id("switchyard"), Some(Feed::Switchyard));
        assert_eq!(Feed::from_gantry_id("waybill"), Some(Feed::Waybill));
        assert_eq!(Feed::from_gantry_id("broker"), Some(Feed::SignalBox));
        assert_eq!(Feed::from_gantry_id("credential-broker"), Some(Feed::SignalBox));
        assert_eq!(Feed::from_gantry_id("signal-box"), Some(Feed::SignalBox));
        assert_eq!(Feed::from_gantry_id("roundhouse"), Some(Feed::Roundhouse));
        assert_eq!(Feed::from_gantry_id("tablet"), Some(Feed::Tablet));
        assert_eq!(Feed::from_gantry_id("logbook"), Some(Feed::Logbook));
        assert_eq!(Feed::from_gantry_id("tannoy"), Some(Feed::Tannoy));
        assert_eq!(Feed::from_gantry_id("layover"), None);

        assert_eq!(parse_gantry_line(r#"{"reply":"ok"}"#), GantryLine::Ok);
        assert_eq!(parse_gantry_line(r#"{"reply":"pong"}"#), GantryLine::Invalid);
        assert_eq!(
            parse_gantry_line(r#"{"reply":"error","message":"unknown cmd"}"#),
            GantryLine::Error
        );
        assert_eq!(parse_gantry_line(r#"{"error":"unsupported"}"#), GantryLine::Error);
        assert_eq!(
            parse_gantry_line(r#"{"id":"points","frame":{"text":"50%"}}"#),
            GantryLine::Ignored
        );
        assert_eq!(parse_gantry_line(r#"{"foo":"bar"}"#), GantryLine::Invalid);
        assert_eq!(parse_gantry_line("not json"), GantryLine::Invalid);
        assert_eq!(parse_gantry_line(r#"{"id":"broker","frame":42}"#), GantryLine::Invalid);
        assert_eq!(parse_gantry_line(r#"{"id":"broker","frame":null}"#), GantryLine::Ignored);

        let GantryLine::Lamp(feed, lamp) = parse_gantry_line(
            r#"{"id":"credential-broker","frame":{"text":"2","class":"live urgent","tooltip":"t"}}"#,
        ) else {
            panic!("expected lamp");
        };
        assert_eq!(feed, Feed::SignalBox);
        assert_eq!(lamp.text, "2");
        assert_eq!(lamp.classes, ["live", "urgent"]);

        let GantryLine::Lamp(flat_feed, flat_lamp) =
            parse_gantry_line(r#"{"id":"tablet","text":"up","class":"held"}"#)
        else {
            panic!("expected flat lamp");
        };
        assert_eq!(flat_feed, Feed::Tablet);
        assert!(flat_lamp.has("held"));
    }

    #[test]
    fn reading_dedup_suppresses_unchanged_readings() {
        let mut dedup = ReadingDedup::new();
        let rec1 = read(Feed::Logbook, &lamp("logbook-recording"));
        let rec2 = read(
            Feed::Logbook,
            &parse_lamp(r#"{"text":"00:24:14","class":["recording"],"tooltip":"On air"}"#).unwrap(),
        );
        let off = read(Feed::Logbook, &lamp("logbook-off"));

        assert_eq!(dedup.update(Feed::Logbook, rec1.clone()), Some(rec1.clone()));
        assert_eq!(dedup.update(Feed::Logbook, rec2), None);
        assert_eq!(dedup.update(Feed::Logbook, off.clone()), Some(off));
        assert!(dedup.clear(Feed::Logbook));
        assert!(!dedup.clear(Feed::Logbook));
        assert_eq!(dedup.update(Feed::Logbook, rec1.clone()), Some(rec1));
    }

    #[test]
    fn feed_need_classifies_idle_saver_only_and_cheap_mode() {
        let mut cfg = crate::config::Feeds::default();
        assert_eq!(feed_need(Feed::Timetable, &cfg), FeedNeed::Always);
        assert_eq!(feed_need(Feed::Logbook, &cfg), FeedNeed::Always);
        assert_eq!(feed_need(Feed::Switchyard, &cfg), FeedNeed::Always);
        assert_eq!(feed_need(Feed::Roundhouse, &cfg), FeedNeed::Always);
        assert_eq!(feed_need(Feed::Waybill, &cfg), FeedNeed::SaverOnly);
        assert_eq!(feed_need(Feed::SignalBox, &cfg), FeedNeed::SaverOnly);
        assert_eq!(feed_need(Feed::Tablet, &cfg), FeedNeed::SaverOnly);
        assert_eq!(feed_need(Feed::Tannoy, &cfg), FeedNeed::SaverOnly);

        cfg.cheap = false;
        assert_eq!(feed_need(Feed::Switchyard, &cfg), FeedNeed::SaverOnly);
        assert_eq!(feed_need(Feed::Roundhouse, &cfg), FeedNeed::SaverOnly);

        cfg.hold_meeting = false;
        cfg.hold_on_air = false;
        assert_eq!(feed_need(Feed::Timetable, &cfg), FeedNeed::SaverOnly);
        assert_eq!(feed_need(Feed::Logbook, &cfg), FeedNeed::SaverOnly);

        cfg.waybill.clear();
        assert_eq!(feed_need(Feed::Waybill, &cfg), FeedNeed::Off);
    }
}
