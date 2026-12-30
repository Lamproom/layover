//! The daemon's socket: one JSON object per line each way.

use crate::board::BrightnessView;
use crate::config::Weight;
use crate::lamp::Lamp;
use bar_anchor::Anchor;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Request {
    Status,
    /// Which build the daemon is.
    Version,
    /// Keep the connection open and send a lamp on every change.
    Watch,
    Hold {
        secs: u64,
    },
    Release,
    Now,
    Stop,
    /// Open the drawer from `anchor`, or close it when it is open.
    Toggle {
        #[serde(default)]
        anchor: Option<Anchor>,
    },
    /// Open the drawer from `anchor`.
    Show {
        #[serde(default)]
        anchor: Option<Anchor>,
    },
    /// Open the quick menu (the lamp's right click) from `anchor`, or close
    /// it when it is open.
    Menu {
        #[serde(default)]
        anchor: Option<Anchor>,
    },
    /// The drawer subscribes: snapshots and open/close events, one per line.
    Board,
    /// The saver subscribes: the Departure Board's rows and cheap mode, as a
    /// `feeds::LineUpdate` per line, now and on every change.
    Line,
    /// Set how often a hack comes up; the daemon writes `[saver]` in
    /// layover.toml, keeping its comments.
    Rotation {
        hack: String,
        weight: Weight,
    },
    /// Lengthen (or, negative, shorten) your hold by this many seconds; a
    /// hold that reaches zero is released. Starts one when none runs.
    Extend {
        secs: i64,
    },
    /// Audition is running: hold the line until this connection closes.
    Audition,
    /// Something keeps the screen on, such as an app through the desktop
    /// portal: it holds the line like an idle inhibitor until this
    /// connection closes. Answered with the lamp, once.
    Inhibit {
        /// What it is, as the drawer names it.
        #[serde(default)]
        app: String,
    },
    /// Start the next run with this hack, or with no hack skip the one
    /// that would come next.
    Next {
        #[serde(default)]
        hack: Option<String>,
    },
    /// The night light: `on: false` turns it off until morning, `on: true`
    /// lifts that.
    Warm {
        on: bool,
    },
    /// The monitors' brightness: hold `level` percent, go back to the
    /// schedule (`auto`), or with neither only read it. Answered with a
    /// [`BrightnessView`].
    Brightness {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<u8>,
        /// Hold it until morning, not only until the next fade begins.
        #[serde(default)]
        until_morning: bool,
        #[serde(default)]
        auto: bool,
    },
    /// Darken the screens after `delay_ms`, the way `line.dark_with` says,
    /// until the next input. The delay lets go of the key that asked.
    Dark {
        #[serde(default)]
        delay_ms: u64,
    },
    /// Lock the session now.
    Lock,
    /// `layover-lock` (as `pid`) locked the session, or let go of it.
    LockState {
        locked: bool,
        pid: u32,
    },
    /// Someone is picking a color off the screen: the night light steps
    /// aside until `on: false`, or for two minutes if that never comes.
    Picking {
        on: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    Lamp(Lamp),
    Error { error: String },
    Version { version: String },
    Brightness { brightness: BrightnessView },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_read_as_the_spec_writes_them() {
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"status"}"#).unwrap(),
            Request::Status
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"hold","secs":3600}"#).unwrap(),
            Request::Hold { secs: 3600 }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"version"}"#).unwrap(),
            Request::Version
        );
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"explode"}"#).is_err());
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"toggle"}"#).unwrap(),
            Request::Toggle { anchor: None }
        );
        assert_eq!(serde_json::from_str::<Request>(r#"{"cmd":"board"}"#).unwrap(), Request::Board);
        assert_eq!(
            serde_json::from_str::<Request>(
                r#"{"cmd":"rotation","hack":"starfield","weight":"often"}"#
            )
            .unwrap(),
            Request::Rotation { hack: "starfield".into(), weight: Weight::Often }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"extend","secs":-900}"#).unwrap(),
            Request::Extend { secs: -900 }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"next"}"#).unwrap(),
            Request::Next { hack: None }
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"warm","on":false}"#).unwrap(),
            Request::Warm { on: false }
        );
        for (line, req) in [
            (r#"{"cmd":"dark"}"#, Request::Dark { delay_ms: 0 }),
            (r#"{"cmd":"dark","delay_ms":600}"#, Request::Dark { delay_ms: 600 }),
            (r#"{"cmd":"lock"}"#, Request::Lock),
            (
                r#"{"cmd":"lockstate","locked":true,"pid":42}"#,
                Request::LockState { locked: true, pid: 42 },
            ),
            (r#"{"cmd":"picking","on":true}"#, Request::Picking { on: true }),
            (
                r#"{"cmd":"brightness"}"#,
                Request::Brightness { level: None, until_morning: false, auto: false },
            ),
            (
                r#"{"cmd":"brightness","level":60,"until_morning":true}"#,
                Request::Brightness { level: Some(60), until_morning: true, auto: false },
            ),
        ] {
            assert_eq!(serde_json::from_str::<Request>(line).unwrap(), req);
            let written = serde_json::to_string(&req).unwrap();
            assert_eq!(serde_json::from_str::<Request>(&written).unwrap(), req);
        }
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"lockstate","locked":true}"#).is_err());
    }

    #[test]
    fn replies_round_trip() {
        let lamp = Reply::Lamp(Lamp::new("armed", "Saver after 15m".into()));
        assert!(matches!(&lamp, Reply::Lamp(l) if l.text == crate::lamp::MOON));
        assert!(Lamp::off().text.is_empty(), "waybar hides the lamp while the daemon is off");
        let line = serde_json::to_string(&lamp).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), lamp);
        let v = Reply::Version { version: "0.1.0".into() };
        let line = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), v);
        let b = Reply::Brightness { brightness: BrightnessView::default() };
        let line = serde_json::to_string(&b).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), b);
        let err = Reply::Error { error: "no".into() };
        let line = serde_json::to_string(&err).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), err);
    }
}
