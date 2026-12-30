//! Monitor brightness: how bright the backlight is at a given local time
//! ("Brightness" in `docs/design.md`), and what `ddcutil` prints. Pure: the
//! daemon reads the clock and runs the program.

use crate::span::Dur;
use crate::warm::{At, Warm};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use std::time::Duration;

/// The levels Layover sets, in percent. Below 10 some monitors are too dark
/// to find the way back.
pub const LEVELS: RangeInclusive<u8> = 10..=100;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Brightness {
    /// Set the monitors' own brightness at all.
    pub enabled: bool,
    /// Percent by day.
    pub day: u8,
    /// Percent at night.
    pub night: u8,
    /// When the dimming starts; `[warm] from` when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<At>,
    /// When the brightening starts; `[warm] until` when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<At>,
    /// How long each takes; `[warm] fade` when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade: Option<Dur>,
    /// Only these monitors: a connector ("DP-2") or part of the name
    /// `ddcutil detect --brief` shows. Empty: every one that answers.
    pub displays: Vec<String>,
}

impl Default for Brightness {
    fn default() -> Self {
        Brightness {
            enabled: false,
            day: 85,
            night: 35,
            from: None,
            until: None,
            fade: None,
            displays: vec![],
        }
    }
}

impl Brightness {
    /// The hours the brightness follows: its own, and the night light's
    /// where it has none. The night light need not be on.
    pub fn hours(&self, warm: &Warm) -> Warm {
        Warm {
            from: self.from.unwrap_or(warm.from),
            until: self.until.unwrap_or(warm.until),
            fade: self.fade.unwrap_or(warm.fade),
            ..warm.clone()
        }
    }

    pub fn validate(&self, warm: &Warm) -> Result<()> {
        for (key, v) in [("day", self.day), ("night", self.night)] {
            if !LEVELS.contains(&v) {
                bail!("brightness.{key} is {v}; it must be between 10 and 100");
            }
        }
        if let Some(fade) = self.fade
            && !(Duration::from_secs(60)..=Duration::from_secs(3 * 3600)).contains(&fade.0)
        {
            bail!("brightness.fade is {fade}; it must be between 1m and 3h");
        }
        let sun = [self.from, self.until].iter().flatten().any(|a| !matches!(a, At::Clock(_)));
        if sun && warm.place.is_empty() {
            bail!(
                "brightness.from or brightness.until follows the sun; \
                 set warm.place = [latitude, longitude]"
            );
        }
        if self.displays.iter().any(|d| d.trim().is_empty()) {
            bail!("brightness.displays has an empty name");
        }
        // Only when it is on: the night light alone allows these hours.
        let h = self.hours(warm);
        if self.enabled && h.from == h.until {
            bail!("brightness starts and ends its night at {}; they must differ", h.from);
        }
        if self.enabled
            && let (At::Clock(from), At::Clock(until)) = (h.from, h.until)
        {
            let night = (until + 1440 - from) % 1440;
            let short = Duration::from_secs(60 * night.min(1440 - night) as u64);
            if short < h.fade.0 {
                bail!(
                    "brightness fades for {} but from {} to {} leaves no room for it",
                    h.fade,
                    h.from,
                    h.until
                );
            }
        }
        Ok(())
    }

    /// The percent at `minute` of the local day, with the night starting at
    /// `from` and ending at `until` (from [`Warm::times`] of `hours`).
    ///
    /// `left` is the level a hold left behind and how many minutes ago: the
    /// fade then starts there and then, so the end of a hold is never a jump.
    pub fn level_at(
        &self,
        hours: &Warm,
        minute: f64,
        from: f64,
        until: f64,
        left: Option<(u8, f64)>,
    ) -> u8 {
        let (day, night) = (self.day as f64, self.night as f64);
        let level = match left {
            None => day + (night - day) * hours.level_at(minute, from, until),
            Some((left, since)) => {
                let end = if is_night(minute, from, until) { night } else { day };
                let fade = (hours.fade.0.as_secs_f64() / 60.0).max(1.0);
                left as f64 + (end - left as f64) * (since / fade).clamp(0.0, 1.0)
            }
        };
        (level.round() as u8).clamp(*LEVELS.start(), *LEVELS.end())
    }
}

/// Whether the dimming started more recently than the brightening.
pub fn is_night(minute: f64, from: f64, until: f64) -> bool {
    (minute - from).rem_euclid(1440.0) <= (minute - until).rem_euclid(1440.0)
}

/// A monitor connection that answers DDC/CI, as `ddcutil detect --brief`
/// lists it. A monitor showing two inputs side by side is two of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The N of `/dev/i2c-N`.
    pub bus: u32,
    /// "DP-2", or empty when the driver doesn't say.
    pub connector: String,
    /// Maker, model and serial: "SAM:LC49G95T:H4ZT301461".
    pub monitor: String,
}

impl Link {
    /// The model and the connector, for a sentence.
    pub fn name(&self) -> String {
        let model = self.monitor.split(':').nth(1).map(str::trim).unwrap_or_default();
        match (model, self.connector.as_str()) {
            ("", "") => format!("/dev/i2c-{}", self.bus),
            ("", c) => c.to_string(),
            (m, "") => m.to_string(),
            (m, c) => format!("{m} on {c}"),
        }
    }

    /// Whether both lead to one monitor, by maker, model and serial. Without
    /// a serial there is no telling two of the same model apart.
    pub fn same_monitor(&self, other: &Link) -> bool {
        let serial = self.monitor.splitn(3, ':').nth(2).unwrap_or_default();
        !serial.trim().is_empty() && self.monitor == other.monitor
    }

    /// Whether `brightness.displays` asks for it.
    pub fn wanted(&self, displays: &[String]) -> bool {
        displays.is_empty()
            || displays.iter().any(|d| {
                let d = d.trim().to_lowercase();
                self.connector.to_lowercase() == d || self.monitor.to_lowercase().contains(&d)
            })
    }
}

/// The connections in `ddcutil detect --brief`. Ones it calls invalid,
/// phantom or busy don't answer and are left out.
pub fn parse_detect(text: &str) -> Vec<Link> {
    // Each display is a line at the margin and its indented fields. One on
    // USB has no bus.
    let mut blocks: Vec<(Option<u32>, Link)> = Vec::new();
    let mut good = false;
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            good = line.strip_prefix("Display ").is_some_and(|n| n.trim().parse::<u32>().is_ok());
            if good {
                let link = Link { bus: 0, connector: String::new(), monitor: String::new() };
                blocks.push((None, link));
            }
            continue;
        }
        let (Some((bus, link)), Some((key, value))) =
            (blocks.last_mut().filter(|_| good), line.split_once(':'))
        else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "I2C bus" => *bus = value.strip_prefix("/dev/i2c-").and_then(|n| n.parse().ok()),
            // "card1-DP-2"
            "DRM connector" => {
                link.connector = value.split_once('-').map(|(_, c)| c.into()).unwrap_or_default();
            }
            "Monitor" => link.monitor = value.into(),
            _ => {}
        }
    }
    blocks.into_iter().filter_map(|(bus, link)| Some(Link { bus: bus?, ..link })).collect()
}

/// The current and the largest value in `ddcutil getvcp 10 --brief`
/// ("VCP 10 C 75 100"). Not every monitor counts to 100.
pub fn parse_getvcp(text: &str) -> Option<(u16, u16)> {
    text.lines().find_map(|l| {
        let mut w = l.strip_prefix("VCP 10 C ")?.split_whitespace();
        let (now, max) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
        (max > 0).then_some((now, max))
    })
}

/// `percent` on a monitor that counts to `max`.
pub fn raw(percent: u8, max: u16) -> u16 {
    ((percent as u32 * max as u32 + 50) / 100) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const FROM: f64 = 1200.0;
    const UNTIL: f64 = 420.0;

    fn at(h: f64, left: Option<(u8, f64)>) -> u8 {
        let b = Brightness { enabled: true, ..Default::default() };
        b.level_at(&b.hours(&Warm::default()), h * 60.0, FROM, UNTIL, left)
    }

    #[test]
    fn it_dims_after_from_and_brightens_after_until() {
        for (hour, want) in
            [(12.0, 85), (20.0, 85), (20.25, 60), (20.5, 35), (3.0, 35), (7.25, 60), (7.5, 85)]
        {
            assert_eq!(at(hour, None), want, "{hour}");
        }
    }

    #[test]
    fn a_fade_after_a_hold_starts_where_the_hold_was() {
        assert_eq!(at(20.0, Some((100, 0.0))), 100);
        assert_eq!(at(20.0, Some((20, 0.0))), 20, "no jump up to the day's level first");
        assert_eq!(at(20.5, Some((100, 30.0))), 35);
        assert_eq!(at(7.0, Some((50, 0.0))), 50);
        assert_eq!(at(7.5, Some((50, 30.0))), 85);
        // The hold may end some way into the fade: with a sun time, by up to
        // a minute.
        assert_eq!(at(20.25, Some((60, 0.0))), 60);
    }

    #[test]
    fn the_config_refuses_what_cannot_run() {
        let ok = |text: &str| Config::parse(text).is_ok();
        assert!(ok("[brightness]\nenabled = true\nday = 100\nnight = 10"));
        assert!(!ok("[brightness]\nday = 101"));
        assert!(!ok("[brightness]\nnight = 9"));
        assert!(!ok("[brightness]\nfade = \"5s\""));
        assert!(!ok("[brightness]\ndisplays = [\"\"]"));
        assert!(!ok("[brightness]\nfrom = \"sunset\""), "the sun needs a place");
        assert!(ok("[brightness]\nfrom = \"sunset\"\n[warm]\nplace = [30.27, -97.74]"));
        assert!(!ok("[brightness]\nenabled = true\nfrom = \"07:10\""), "no room to fade");
        assert!(!ok("[brightness]\nenabled = true\nfrom = \"07:00\""), "no night at all");
        assert!(!ok(
            "[brightness]\nenabled = true\nfrom = \"sunset\"\nuntil = \"sunset\"\n[warm]\nplace = [30.0, 0.0]"
        ));
        assert!(ok("[warm]\nfrom = \"07:10\""), "a night light alone may be short");
    }

    #[test]
    fn it_follows_the_night_lights_hours_unless_it_has_its_own() {
        let warm = Warm { from: At::Clock(60), ..Default::default() };
        let mut b = Brightness::default();
        assert_eq!(b.hours(&warm).from, At::Clock(60));
        b.from = Some(At::Clock(90));
        assert_eq!((b.hours(&warm).from, b.hours(&warm).until), (At::Clock(90), warm.until));
    }

    #[test]
    fn only_displays_that_answer_are_read_from_ddcutil() {
        // The brief report of ddcutil 3.0.2 (src/i2c/i2c_bus_core.c).
        let text = "\
Device /dev/i2c-9 is not readable and writable.  Error = EACCES(13): Permission denied
Display 1
   I2C bus:          /dev/i2c-3
   DRM connector:    card1-DP-2
   drm_connector_id: 107
   Monitor:          SAM:LC49G95T:H4ZT301461

Display 2
   I2C bus:          /dev/i2c-4
   DRM connector:    card1-DP-3
   drm_connector_id: 110
   Monitor:          SAM:LC49G95T:H4ZT301461

Display 3
   USB bus:          1:5
   Monitor:          EIZ:EV2450:1

Invalid display
   I2C bus:          /dev/i2c-12
   DRM connector:    card0-eDP-1
   Monitor:          BOE::

Phantom display
   Associated non-phantom display: bus 3
   I2C bus:          /dev/i2c-5
   Monitor:          SAM:LC49G95T:H4ZT301461
";
        let links = parse_detect(text);
        let got: Vec<_> = links.iter().map(|l| (l.bus, l.connector.as_str())).collect();
        assert_eq!(got, [(3, "DP-2"), (4, "DP-3")]);
        assert!(links[0].same_monitor(&links[1]));
        let no_serial = Link { monitor: "SAM:LC49G95T:".into(), ..links[0].clone() };
        assert!(!no_serial.same_monitor(&no_serial), "may be two of the same model");
        let pick = |d: &str| links.iter().filter(|l| l.wanted(&[d.into()])).count();
        assert_eq!((pick("dp-2"), pick("lc49g95t"), pick("DP-1")), (1, 2, 0));
        assert!(parse_detect("No displays found.\n").is_empty());
    }

    #[test]
    fn a_monitor_that_counts_to_50_gets_half() {
        assert_eq!(parse_getvcp("VCP 10 C 25 50\n"), Some((25, 50)));
        assert_eq!(parse_getvcp("VCP 10 ERR\n"), None);
        assert_eq!(parse_getvcp("VCP 10 C 0 0\n"), None);
        assert_eq!((raw(85, 50), raw(35, 100), raw(10, 255)), (43, 35, 26));
    }
}
