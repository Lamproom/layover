//! Shared types and safe I/O helpers for the pre-login greeter drop directory
//! (`/var/lib/lamproom/greeter/`) and unified lock/greeter configuration.
//!
//! Privacy invariant: [`SignalRail`] carries enum states and integer counts
//! only. Repo names, task names, secret names, meeting titles and song titles
//! never cross the pre-login boundary.

use crate::config::{Care, DarkWith};
use crate::feeds::Reading;
use crate::span::Span;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

/// Maximum bytes read for JSON/TOML drop files.
pub const MAX_TEXT_BYTES: u64 = 64 * 1024;
/// Maximum bytes read for exported Daypress plate PNGs.
pub const MAX_PNG_BYTES: u64 = 32 * 1024 * 1024;

/// Which backdrop renders behind the Signal-Box auth card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BackdropMode {
    /// Live OLED-safe WGSL shader via `layover-hacks` (falls back to black if unavailable).
    #[default]
    Hack,
    /// Pre-dimmed botanical plate exported by Daypress (`plate.png`).
    Daypress,
    /// Pure `#000000` OLED black.
    Black,
}

impl BackdropMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hack => "hack",
            Self::Daypress => "daypress",
            Self::Black => "black",
        }
    }
}

/// Sanitized Switchyard status lamp for the pre-login Signal Rail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum YardStatus {
    Ok,
    Building,
    Queued,
    Failed,
    #[default]
    Unknown,
}

/// Privacy-safe Switchyard summary written to `/var/lib/lamproom/greeter/signal-rail.json`.
/// Strictly enum states and integer counts: never free text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct SignalRail {
    pub updated_at: u64,
    pub yard: YardStatus,
    pub active_jobs: u32,
}

impl SignalRail {
    pub fn has_active_jobs(&self) -> bool {
        self.active_jobs > 0
    }

    pub fn same_state(&self, other: &Self) -> bool {
        self.yard == other.yard && self.active_jobs == other.active_jobs
    }

    pub fn is_stale(&self, now_unix: u64, max_age_secs: u64) -> bool {
        self.updated_at > 0 && now_unix.saturating_sub(self.updated_at) > max_age_secs
    }
}

/// Derive a sanitized [`SignalRail`] from `Feed::Switchyard`'s parsed [`Reading`].
pub fn signal_rail_from_reading(reading: Option<&Reading>, now_unix: u64) -> SignalRail {
    let Some(r) = reading else {
        return SignalRail { updated_at: now_unix, ..SignalRail::default() };
    };
    let Some(row) = &r.row else {
        return SignalRail { updated_at: now_unix, ..SignalRail::default() };
    };
    let count = row.what.split_whitespace().next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
    let (yard, active_jobs) = match row.status.as_str() {
        "FAILED" => (YardStatus::Failed, 0),
        "BUILDING" => (YardStatus::Building, count.max(1)),
        "QUEUED" => (YardStatus::Queued, count.max(1)),
        "RUNNING" => (YardStatus::Building, count.max(1)),
        "OK" | "ALL QUIET" => (YardStatus::Ok, 0),
        _ => (YardStatus::Unknown, 0),
    };
    SignalRail { updated_at: now_unix, yard, active_jobs }
}

/// True when `pam_u2f.so` is installed and enabled by a non-comment line in `service_path`.
pub fn pam_has_u2f(service_path: &Path) -> bool {
    if !Path::new("/usr/lib/security/pam_u2f.so").is_file() {
        return false;
    }
    read_text_bounded(service_path).ok().is_some_and(|text| pam_text_has_u2f(&text))
}

/// True when a PAM service file contains an active (uncommented) `pam_u2f.so` auth rule.
pub fn pam_text_has_u2f(text: &str) -> bool {
    text.lines().any(|raw| {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            return false;
        }
        let mut fields = line.split_whitespace();
        let stage = fields.next().unwrap_or("");
        (stage == "auth" || stage == "-auth") && fields.any(|f| f == "pam_u2f.so")
    })
}

/// Configuration subset dropped atomically into `/var/lib/lamproom/greeter/greeter.toml`
/// so `layover-greeter` mirrors user taste without reading `$HOME`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GreeterDropConfig {
    pub backdrop: BackdropMode,
    pub hack: String,
    pub idle_dim: Span,
    pub idle_dark: Span,
    pub dark_with: DarkWith,
    pub show_rail: bool,
    pub default_user: String,
    pub default_session: String,
    pub care: Care,
}

impl Default for GreeterDropConfig {
    fn default() -> Self {
        Self {
            backdrop: BackdropMode::Hack,
            hack: "night-mail".into(),
            idle_dim: Span::mins(2),
            idle_dark: Span::mins(10),
            dark_with: DarkWith::Standby,
            show_rail: true,
            default_user: String::new(),
            default_session: String::new(),
            care: Care::default(),
        }
    }
}

/// Read a regular file safely without following symlinks and bounded to `max_bytes`.
pub fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).with_context(|| format!("opening {}", path.display()))?;
    let meta = file.metadata().with_context(|| format!("stating {}", path.display()))?;
    if !meta.is_file() {
        bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        bail!("{} exceeds {} bytes", path.display(), max_bytes);
    }
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .with_context(|| format!("reading {}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        bail!("{} exceeds {} bytes", path.display(), max_bytes);
    }
    Ok(buf)
}

/// Read a UTF-8 drop file safely with symlink rejection and size cap.
pub fn read_text_bounded(path: &Path) -> Result<String> {
    let bytes = read_bounded(path, MAX_TEXT_BYTES)?;
    String::from_utf8(bytes).with_context(|| format!("{} is not valid UTF-8", path.display()))
}

/// Write `bytes` atomically to `path` with Unix permissions `mode` (e.g. `0o640`).
/// Uses a unique temp file in the same directory created without following symlinks.
pub fn write_atomic_mode(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    #[cfg(not(unix))]
    let _ = mode;
    let parent =
        path.parent().ok_or_else(|| anyhow::anyhow!("path has no parent: {}", path.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let seq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode).custom_flags(libc::O_NOFOLLOW);
        }
        let mut f = opts.open(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        use std::io::Write;
        f.write_all(bytes)?;
        f.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    #[cfg(windows)]
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("renaming {} -> {}", tmp.display(), path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feeds::{Row, Tone};

    #[test]
    fn signal_rail_carries_only_counts_and_enum_state() {
        let reading = Reading {
            row: Some(Row {
                what: "2 BUILDS".into(),
                from: "SWITCHYARD".into(),
                status: "BUILDING".into(),
                tone: Tone::Busy,
            }),
            heavy_build: true,
            ..Reading::default()
        };
        let rail = signal_rail_from_reading(Some(&reading), 1_700_000_000);
        assert_eq!(rail.yard, YardStatus::Building);
        assert_eq!(rail.active_jobs, 2);
        assert!(rail.has_active_jobs());

        let json = serde_json::to_string(&rail).unwrap();
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        let keys: Vec<&str> = val.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 3);
        for k in ["updated_at", "yard", "active_jobs"] {
            assert!(keys.contains(&k), "missing {k} in {json}");
        }
        assert!(rail.same_state(&SignalRail { updated_at: 1_700_000_099, ..rail.clone() }));
        assert!(rail.is_stale(1_700_000_400, 300));
    }

    #[test]
    fn pam_u2f_detection_ignores_comments_and_other_stages() {
        assert!(!pam_text_has_u2f(
            "#auth sufficient pam_u2f.so cue\nauth include system-local-login\n"
        ));
        assert!(!pam_text_has_u2f("session optional pam_u2f.so\n"));
        assert!(pam_text_has_u2f("auth sufficient pam_u2f.so cue origin=pam://lamproom\n"));
        assert!(pam_text_has_u2f("-auth required pam_u2f.so\n"));
    }

    #[test]
    fn signal_rail_maps_failed_and_ok_without_active_count() {
        let failed = Reading {
            row: Some(Row {
                what: "BUILD".into(),
                from: "SWITCHYARD".into(),
                status: "FAILED".into(),
                tone: Tone::Alert,
            }),
            ..Reading::default()
        };
        let r = signal_rail_from_reading(Some(&failed), 10);
        assert_eq!(r.yard, YardStatus::Failed);
        assert_eq!(r.active_jobs, 0);
        assert!(!r.has_active_jobs());

        let ok = signal_rail_from_reading(None, 11);
        assert_eq!(ok.yard, YardStatus::Unknown);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_reader_refuses_symlinks_and_oversized_files() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("layover-greeter-io-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.json");
        let link = dir.join("link.json");
        write_atomic_mode(&real, b"{}", 0o640).unwrap();
        symlink(&real, &link).unwrap();
        assert_eq!(read_text_bounded(&real).unwrap(), "{}");
        assert!(read_text_bounded(&link).is_err(), "symlink must be refused");

        let big = dir.join("big.json");
        std::fs::write(&big, vec![b'a'; (MAX_TEXT_BYTES + 1) as usize]).unwrap();
        assert!(read_bounded(&big, MAX_TEXT_BYTES).is_err(), "oversized file must be refused");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
