//! Privacy-safe local system rail for `layover-lock` and `layover-greeter`.
//! Reads only non-sensitive kernel metrics (`/sys/class/net`, `/sys/class/hwmon`,
//! `statvfs("/")`) and the sanitized `signal-rail.json` drop file.

use layover_core::greeter::{SignalRail, YardStatus, read_text_bounded};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemHealth {
    pub net_label: Option<String>,
    pub net_up: bool,
    pub temp_c: Option<i32>,
    pub disk_used_pct: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RailState {
    pub system: SystemHealth,
    pub signal: SignalRail,
}

const RAIL_STALE_SECS: u64 = 300;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl RailState {
    /// Draws the same: when it was written doesn't show.
    pub fn looks_like(&self, other: &Self) -> bool {
        self.system == other.system && self.signal.same_state(&other.signal)
    }

    pub fn sample(signal_rail_path: Option<&Path>) -> Self {
        let mut signal = signal_rail_path
            .and_then(|p| read_text_bounded(p).ok())
            .and_then(|s| serde_json::from_str::<SignalRail>(&s).ok())
            .unwrap_or_default();
        if matches!(signal.yard, YardStatus::Building | YardStatus::Queued)
            && signal.is_stale(unix_now(), RAIL_STALE_SECS)
        {
            signal.yard = YardStatus::Unknown;
            signal.active_jobs = 0;
        }
        Self { system: sample_system(), signal }
    }

    pub fn yard_label(&self) -> Option<(&'static str, YardStatus)> {
        match self.signal.yard {
            YardStatus::Ok => Some(("YARD OK", YardStatus::Ok)),
            YardStatus::Building => Some(("YARD BUILD", YardStatus::Building)),
            YardStatus::Queued => Some(("YARD QUEUE", YardStatus::Queued)),
            YardStatus::Failed => Some(("YARD FAIL", YardStatus::Failed)),
            YardStatus::Unknown => None,
        }
    }
}

#[cfg(target_os = "linux")]
pub fn sample_system() -> SystemHealth {
    let (net_label, net_up) = sample_net();
    SystemHealth {
        net_label,
        net_up,
        temp_c: sample_temp_c(),
        disk_used_pct: sample_disk_pct(c"/"),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn sample_system() -> SystemHealth {
    SystemHealth::default()
}

#[cfg(target_os = "linux")]
fn is_virtual_iface(name: &str) -> bool {
    name == "lo"
        || name.starts_with("docker")
        || name.starts_with("veth")
        || name.starts_with("br-")
        || name.starts_with("virbr")
        || name.starts_with("tun")
        || name.starts_with("tap")
}

#[cfg(target_os = "linux")]
fn format_speed(mbps: i32) -> String {
    if mbps >= 1000 && mbps % 1000 == 0 {
        format!("NET {}G", mbps / 1000)
    } else if mbps >= 1000 {
        let tenths = (mbps + 50) / 100;
        format!("NET {}.{}G", tenths / 10, tenths % 10)
    } else if mbps > 0 {
        format!("NET {mbps}M")
    } else {
        "NET UP".into()
    }
}

#[cfg(target_os = "linux")]
fn sample_net() -> (Option<String>, bool) {
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
        return (None, false);
    };
    let mut best: Option<(i32, String)> = None;
    let mut saw_any = false;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_virtual_iface(&name) {
            continue;
        }
        saw_any = true;
        let path = entry.path();
        let up = std::fs::read_to_string(path.join("operstate")).is_ok_and(|s| s.trim() == "up");
        if !up {
            continue;
        }
        let speed = std::fs::read_to_string(path.join("speed"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(0);
        let label = format_speed(speed);
        if best.as_ref().is_none_or(|(b, _)| speed > *b) {
            best = Some((speed, label));
        }
    }
    if let Some((_, label)) = best {
        (Some(label), true)
    } else if saw_any {
        (Some("NET OFF".into()), false)
    } else {
        (None, false)
    }
}

#[cfg(target_os = "linux")]
fn sample_temp_c() -> Option<i32> {
    let entries = std::fs::read_dir("/sys/class/hwmon").ok()?;
    let mut best: Option<(u8, i32)> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(name) = std::fs::read_to_string(p.join("name")) else { continue };
        let prio = match name.trim() {
            "nvme" => 3,
            "k10temp" | "coretemp" => 2,
            _ => 0,
        };
        if prio == 0 {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(p.join("temp1_input")) else { continue };
        let Ok(milli) = raw.trim().parse::<i32>() else { continue };
        if milli <= 0 || milli > 150_000 {
            continue;
        }
        let c = (milli + 500) / 1000;
        if best.is_none_or(|(bp, _)| prio > bp) {
            best = Some((prio, c));
        }
    }
    best.map(|(_, c)| c)
}

#[cfg(target_os = "linux")]
fn sample_disk_pct(path: &std::ffi::CStr) -> Option<u8> {
    // SAFETY: zeroed statvfs filled by kernel for a static NUL-terminated path.
    let st = unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut s) != 0 {
            return None;
        }
        s
    };
    if st.f_blocks == 0 {
        return None;
    }
    let used = st.f_blocks.saturating_sub(st.f_bavail);
    let pct = ((used as f64 / st.f_blocks as f64) * 100.0).round().clamp(0.0, 100.0);
    Some(pct as u8)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn formats_link_speeds_and_ignores_virtual_interfaces() {
        assert_eq!(format_speed(2500), "NET 2.5G");
        assert_eq!(format_speed(1000), "NET 1G");
        assert_eq!(format_speed(100), "NET 100M");
        assert_eq!(format_speed(0), "NET UP");
        assert!(is_virtual_iface("lo"));
        assert!(is_virtual_iface("docker0"));
        assert!(is_virtual_iface("veth1234"));
        assert!(!is_virtual_iface("enp12s0"));
    }
}
