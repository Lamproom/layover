//! The night light: how warm the screens are at a given local time
//! ("The night light" in `docs/design.md`). Pure: the daemon reads the
//! clock and the compositor carries out the color.

use crate::span::Dur;
use anyhow::{Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Warm {
    /// Warm the screens in the evening at all.
    pub enabled: bool,
    /// The color at full warmth, in kelvin: 6500 is daylight, lower is
    /// warmer.
    pub kelvin: u32,
    /// When the warming starts: "HH:MM", or "sunset" with `place` set.
    pub from: At,
    /// When the clearing starts: "HH:MM", or "sunrise" with `place` set.
    pub until: At,
    /// How long the warming and the clearing each take.
    pub fade: Dur,
    /// Latitude and longitude in degrees, for "sunset" and "sunrise";
    /// empty when unused.
    pub place: Vec<f64>,
}

impl Default for Warm {
    fn default() -> Self {
        Warm {
            enabled: false,
            kelvin: 4000,
            from: At::Clock(20 * 60),
            until: At::Clock(7 * 60),
            fade: Dur::mins(30),
            place: vec![],
        }
    }
}

/// A time of day for the night light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// Minutes after local midnight.
    Clock(u32),
    Sunset,
    Sunrise,
}

impl std::fmt::Display for At {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            At::Clock(m) => write!(f, "{:02}:{:02}", m / 60, m % 60),
            At::Sunset => f.write_str("sunset"),
            At::Sunrise => f.write_str("sunrise"),
        }
    }
}

impl std::str::FromStr for At {
    type Err = String;
    fn from_str(s: &str) -> Result<At, String> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "sunset" => return Ok(At::Sunset),
            "sunrise" => return Ok(At::Sunrise),
            _ => {}
        }
        let bad = || format!("`{s}` is not a time: write \"HH:MM\", \"sunset\" or \"sunrise\"");
        let (h, m) = s.split_once(':').ok_or_else(bad)?;
        let h: u32 = h.parse().map_err(|_| bad())?;
        let m: u32 = m.parse().map_err(|_| bad())?;
        if h > 23 || m > 59 {
            return Err(bad());
        }
        Ok(At::Clock(h * 60 + m))
    }
}

impl<'de> Deserialize<'de> for At {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        String::deserialize(de)?.parse().map_err(serde::de::Error::custom)
    }
}

impl Serialize for At {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(&self.to_string())
    }
}

impl Warm {
    pub fn validate(&self) -> Result<()> {
        if !(1900..=6500).contains(&self.kelvin) {
            bail!("warm.kelvin is {}; it must be between 1900 and 6500", self.kelvin);
        }
        let f = self.fade.0;
        if f < Duration::from_secs(60) || f > Duration::from_secs(3 * 3600) {
            bail!("warm.fade is {}; it must be between 1m and 3h", self.fade);
        }
        let sun = [self.from, self.until].iter().any(|a| !matches!(a, At::Clock(_)));
        match self.place.as_slice() {
            [] if sun => bail!(
                "warm.from or warm.until follows the sun; set warm.place = [latitude, longitude]"
            ),
            [] => {}
            [lat, lon] => {
                if !(-90.0..=90.0).contains(lat) || !(-180.0..=180.0).contains(lon) {
                    bail!(
                        "warm.place is [{lat}, {lon}]; latitude is -90 to 90, longitude -180 to 180"
                    );
                }
            }
            _ => bail!("warm.place is [latitude, longitude], two numbers"),
        }
        Ok(())
    }

    /// The minute of the local day the warming and the clearing start, on
    /// the day `day` (days since 1970-01-01, local) whose UTC offset is
    /// `offset_mins`.
    pub fn times(&self, day: i64, offset_mins: i32) -> (f64, f64) {
        let resolve = |at: At| -> f64 {
            match at {
                At::Clock(m) => m as f64,
                At::Sunset | At::Sunrise => {
                    let (lat, lon) = (self.place[0], self.place[1]);
                    let rising = at == At::Sunrise;
                    match sun_minute(day, lat, lon, rising) {
                        Some(utc) => (utc + offset_mins as f64).rem_euclid(1440.0),
                        // Midnight sun or polar night: fall back on the
                        // shipped times.
                        None if rising => 7.0 * 60.0,
                        None => 20.0 * 60.0,
                    }
                }
            }
        };
        (resolve(self.from), resolve(self.until))
    }

    /// How warm the screens are at `minute` of the local day: 0 is clear, 1
    /// is `kelvin`. Warming starts at `from` and clearing at `until`, each
    /// over `fade`, across midnight when `from` is later than `until`.
    pub fn level_at(&self, minute: f64, from: f64, until: f64) -> f64 {
        let fade = (self.fade.0.as_secs_f64() / 60.0).max(1.0);
        // Minutes since each start, going back across midnight.
        let since = |start: f64| (minute - start).rem_euclid(1440.0);
        let s_from = since(from);
        let s_until = since(until);
        if s_from <= s_until {
            // The warming started more recently than the clearing.
            (s_from / fade).min(1.0)
        } else {
            // Clearing: from where the warming had got to when it began.
            let night = (until - from).rem_euclid(1440.0);
            let peak = (night / fade).min(1.0);
            (peak * (1.0 - s_until / fade)).max(0.0)
        }
    }
}

/// The minute of the UTC day the sun rises or sets at `lat`, `lon` on day
/// `day` (days since 1970-01-01), or None when it doesn't (NOAA's
/// approximation, good to a couple of minutes).
pub fn sun_minute(day: i64, lat: f64, lon: f64, rising: bool) -> Option<f64> {
    let n = day as f64 - 10957.0 + 0.0008; // days since J2000
    let j_star = n - lon / 360.0;
    let m = (357.5291 + 0.98560028 * j_star).rem_euclid(360.0).to_radians();
    let c = 1.9148 * m.sin() + 0.02 * (2.0 * m).sin() + 0.0003 * (3.0 * m).sin();
    let lambda = (m.to_degrees() + c + 180.0 + 102.9372).rem_euclid(360.0).to_radians();
    let transit = j_star + 0.0053 * m.sin() - 0.0069 * (2.0 * lambda).sin();
    let decl = (lambda.sin() * 23.4397f64.to_radians().sin()).asin();
    let latr = lat.to_radians();
    let cos_w =
        ((-0.833f64).to_radians().sin() - latr.sin() * decl.sin()) / (latr.cos() * decl.cos());
    if !(-1.0..=1.0).contains(&cos_w) {
        return None;
    }
    let w = cos_w.acos().to_degrees() / 360.0;
    let at = if rising { transit - w } else { transit + w };
    // `at` counts days from J2000 noon UTC.
    Some(((at + 0.5).rem_euclid(1.0)) * 1440.0)
}

/// The white point of a blackbody at `kelvin`, as red, green and blue
/// multipliers in 0..=1 (Tanner Helland's fit, normalized to 6500 K).
pub fn white(kelvin: u32) -> [f64; 3] {
    let t = kelvin.clamp(1000, 6500) as f64 / 100.0;
    let r = 1.0;
    let g = ((99.470_802_586_1 * t.ln() - 161.119_568_166_1) / 255.0).clamp(0.0, 1.0);
    let b = if t <= 19.0 {
        0.0
    } else {
        ((138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7) / 255.0).clamp(0.0, 1.0)
    };
    // 6500 K comes out a hair off white in the fit: scale it away.
    let (g0, b0) = (
        (99.470_802_586_1 * 65f64.ln() - 161.119_568_166_1) / 255.0,
        (138.517_731_223_1 * 55f64.ln() - 305.044_792_730_7) / 255.0,
    );
    [r, (g / g0).min(1.0), (b / b0).min(1.0)]
}

/// The channel multipliers at `level` (0 clear, 1 full) of `kelvin`.
pub fn tint(kelvin: u32, level: f64) -> [f64; 3] {
    let w = white(kelvin);
    let l = level.clamp(0.0, 1.0);
    [1.0 + (w[0] - 1.0) * l, 1.0 + (w[1] - 1.0) * l, 1.0 + (w[2] - 1.0) * l]
}

/// A gamma ramp of `size` entries per channel, red then green then blue,
/// as the wlr gamma control protocol takes it.
pub fn ramp(size: usize, tint: [f64; 3]) -> Vec<u16> {
    let mut out = Vec::with_capacity(size * 3);
    let last = size.saturating_sub(1).max(1) as f64;
    for k in tint {
        for i in 0..size {
            out.push(((i as f64 / last) * k * 65535.0).round().clamp(0.0, 65535.0) as u16);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warm() -> Warm {
        Warm { enabled: true, ..Warm::default() }
    }

    #[test]
    fn it_fades_in_after_from_and_out_after_until() {
        let w = warm();
        let (from, until) = (20.0 * 60.0, 7.0 * 60.0);
        assert_eq!(w.level_at(12.0 * 60.0, from, until), 0.0, "midday is clear");
        assert_eq!(w.level_at(20.0 * 60.0, from, until), 0.0, "starts from clear");
        assert!((w.level_at(20.0 * 60.0 + 15.0, from, until) - 0.5).abs() < 1e-9);
        assert_eq!(w.level_at(23.0 * 60.0, from, until), 1.0);
        assert_eq!(w.level_at(3.0 * 60.0, from, until), 1.0, "across midnight");
        assert!((w.level_at(7.0 * 60.0 + 15.0, from, until) - 0.5).abs() < 1e-9);
        assert_eq!(w.level_at(7.0 * 60.0 + 30.0, from, until), 0.0);
    }

    #[test]
    fn no_step_anywhere_in_the_day() {
        let w = warm();
        let mut last = w.level_at(0.0, 1200.0, 420.0);
        for i in 1..=1440 * 4 {
            let l = w.level_at(i as f64 / 4.0, 1200.0, 420.0);
            assert!((l - last).abs() <= 0.25 / 30.0 + 1e-9, "jump at minute {}", i as f64 / 4.0);
            last = l;
        }
    }

    #[test]
    fn a_short_night_never_jumps() {
        // Clearing starts 10 minutes after warming: it clears from 1/3.
        let w = warm();
        let (from, until) = (600.0, 610.0);
        let before = w.level_at(609.999, from, until);
        let after = w.level_at(610.0, from, until);
        assert!((before - after).abs() < 1e-3, "{before} {after}");
    }

    #[test]
    fn daytime_hours_work_too() {
        let w = warm();
        assert_eq!(w.level_at(14.0 * 60.0, 13.0 * 60.0, 15.0 * 60.0), 1.0);
        assert_eq!(w.level_at(16.0 * 60.0, 13.0 * 60.0, 15.0 * 60.0), 0.0);
        assert_eq!(w.level_at(2.0 * 60.0, 13.0 * 60.0, 15.0 * 60.0), 0.0);
    }

    #[test]
    fn times_parse_and_print() {
        assert_eq!("20:30".parse::<At>().unwrap(), At::Clock(20 * 60 + 30));
        assert_eq!("Sunset".parse::<At>().unwrap(), At::Sunset);
        assert!("25:00".parse::<At>().is_err());
        assert!("8pm".parse::<At>().is_err());
        assert_eq!(At::Clock(7 * 60).to_string(), "07:00");
    }

    #[test]
    fn the_sun_needs_a_place() {
        let mut w = warm();
        w.from = At::Sunset;
        assert!(w.validate().is_err());
        w.place = vec![30.27, -97.74];
        assert!(w.validate().is_ok());
        w.place = vec![130.0, 0.0];
        assert!(w.validate().is_err());
        assert!(Warm { kelvin: 9000, ..warm() }.validate().is_err());
        assert!(Warm { fade: Dur::secs(5), ..warm() }.validate().is_err());
    }

    #[test]
    fn austin_sunset_in_late_december() {
        // 2026-12-24 is day 20811. Austin's sunset that day is about 17:38
        // CST (23:38 UTC); sunrise about 07:24 CST (13:24 UTC).
        let set = sun_minute(20811, 30.27, -97.74, false).unwrap();
        let rise = sun_minute(20811, 30.27, -97.74, true).unwrap();
        assert!((set - (23.0 * 60.0 + 38.0)).abs() < 6.0, "sunset {set}");
        assert!((rise - (13.0 * 60.0 + 24.0)).abs() < 6.0, "sunrise {rise}");
        let mut w = warm();
        w.from = At::Sunset;
        w.until = At::Sunrise;
        w.place = vec![30.27, -97.74];
        let (f, u) = w.times(20811, -6 * 60);
        assert!((f - (17.0 * 60.0 + 38.0)).abs() < 6.0, "{f}");
        assert!((u - (7.0 * 60.0 + 24.0)).abs() < 6.0, "{u}");
        assert!(sun_minute(20811, 80.0, 0.0, false).is_none(), "polar night");
    }

    #[test]
    fn warmth_cuts_blue_first_and_keeps_red() {
        let d = white(6500);
        assert!(d.iter().all(|c| (c - 1.0).abs() < 1e-6), "{d:?}");
        let w = white(4000);
        assert_eq!(w[0], 1.0);
        assert!(w[1] < 1.0 && w[2] < w[1], "{w:?}");
        assert_eq!(tint(4000, 0.0), [1.0, 1.0, 1.0]);
    }

    #[test]
    fn the_ramp_is_red_green_blue_and_clear_is_identity() {
        let r = ramp(256, [1.0, 1.0, 1.0]);
        assert_eq!(r.len(), 768);
        assert_eq!(r[0], 0);
        assert_eq!(r[255], 65535);
        assert_eq!(r[256 + 255], 65535);
        let warm = ramp(256, tint(3000, 1.0));
        assert_eq!(warm[255], 65535, "red stays");
        assert!(warm[767] < 40000, "blue drops: {}", warm[767]);
    }
}
