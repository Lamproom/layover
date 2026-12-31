//! `layover doctor`'s checks that are plain data: what the compositor
//! offers against what the config asks of it, the waybar module, the lock
//! command and where a library is. The CLI gathers the facts (Wayland
//! globals, the GPU, pactl, the daemon) and prints the checks.
//!
//! Each check is one line: `ok`, `fail` (something Layover needs is missing
//! or broken) or `info` (optional, or only worth knowing).

use crate::config::{Config, DarkWith, LockAt};
use crate::span::Span;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Fail,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub status: Status,
    pub what: String,
    pub detail: String,
}

impl Check {
    pub fn new(status: Status, what: &str, detail: impl Into<String>) -> Check {
        Check { status, what: what.into(), detail: detail.into() }
    }

    pub fn ok(what: &str, detail: impl Into<String>) -> Check {
        Check::new(Status::Ok, what, detail)
    }

    pub fn fail(what: &str, detail: impl Into<String>) -> Check {
        Check::new(Status::Fail, what, detail)
    }

    pub fn info(what: &str, detail: impl Into<String>) -> Check {
        Check::new(Status::Info, what, detail)
    }

    /// `ok   what: detail`, the way the sibling apps' doctors print.
    pub fn line(&self) -> String {
        let tag = match self.status {
            Status::Ok => "ok  ",
            Status::Fail => "fail",
            Status::Info => "info",
        };
        if self.detail.is_empty() {
            format!("{tag} {}", self.what)
        } else {
            format!("{tag} {}: {}", self.what, self.detail)
        }
    }
}

/// The checks as one JSON object, shaped like the sibling apps'.
pub fn json(checks: &[Check]) -> String {
    let list: Vec<_> = checks
        .iter()
        .map(|c| {
            let level = match c.status {
                Status::Ok => "ok",
                Status::Fail => "fail",
                Status::Info => "info",
            };
            serde_json::json!({ "name": c.what, "level": level, "detail": c.detail })
        })
        .collect();
    serde_json::json!({ "ok": !failed(checks), "checks": list }).to_string()
}

/// Any check failed: `layover doctor` exits 1.
pub fn failed(checks: &[Check]) -> bool {
    checks.iter().any(|c| c.status == Status::Fail)
}

pub const IDLE: &str = "ext_idle_notifier_v1";
pub const LAYER_SHELL: &str = "zwlr_layer_shell_v1";
pub const OUTPUT_POWER: &str = "zwlr_output_power_manager_v1";
pub const SESSION_LOCK: &str = "ext_session_lock_manager_v1";
const GAMMA: &str = "zwlr_gamma_control_manager_v1";

/// What the compositor's globals (`(interface, version)`) mean for this
/// config: idle notifications for the line, layer-shell for the saver and
/// output power for the dark. `roadbed`: it exposes per-app idle inhibitors
/// and atomic KMS solid-black OLED blanking over IPC. `niri`: it can be asked
/// to turn the monitors off.
pub fn compositor(
    globals: &[(String, u32)],
    cfg: &Config,
    hyprland: bool,
    roadbed: bool,
    niri: bool,
) -> Vec<Check> {
    let version = |name: &str| globals.iter().filter(|(i, _)| i == name).map(|(_, v)| *v).max();
    let mut out = vec![];
    out.push(match version(IDLE) {
        Some(v) if v >= 2 && !cfg.holds.inhibitors => Check::ok(
            "ext-idle-notify-v1",
            format!("version {v}: idle counts input; holds.inhibitors is off"),
        ),
        Some(v) if v >= 2 && roadbed => Check::ok(
            "ext-idle-notify-v1",
            format!("version {v}: idle counts input; inhibitors are read from Roadbed"),
        ),
        Some(v) if v >= 2 && hyprland => Check::ok(
            "ext-idle-notify-v1",
            format!("version {v}: idle counts input; inhibitors are read from Hyprland"),
        ),
        Some(v) if v >= 2 => Check::ok(
            "ext-idle-notify-v1",
            format!(
                "version {v}: every idle inhibitor holds the line (no Roadbed or Hyprland to read them from, so holds.ignore can't apply)"
            ),
        ),
        Some(v) => Check::ok(
            "ext-idle-notify-v1",
            format!(
                "version {v} only: every idle inhibitor holds the line, holds.ignore can't apply"
            ),
        ),
        None => Check::fail("ext-idle-notify-v1", "missing: Layover can't tell when you're idle"),
    });
    out.push(match version(LAYER_SHELL) {
        Some(v) => {
            Check::ok("wlr-layer-shell", format!("version {v}: the saver covers each screen"))
        }
        None => Check::fail("wlr-layer-shell", "missing: the saver can't cover the screens"),
    });
    let dark = !matches!(cfg.line.dark, Span::Off) || !matches!(cfg.line.locked_dark, Span::Off);
    let black = cfg.line.dark_with == DarkWith::Black;
    out.push(match (version(OUTPUT_POWER), cfg.line.dark_command.is_empty()) {
        (Some(v), _) => Check::ok(
            "wlr-output-power-management",
            format!("version {v}: the dark turns the screens off"),
        ),
        (None, _) if black && version(GAMMA).is_some() => Check::info(
            "wlr-output-power-management",
            "missing, and not needed: the dark shows black (line.dark_with)",
        ),
        (None, false) => Check::info(
            "wlr-output-power-management",
            "missing: the dark runs line.dark_command and line.wake_command",
        ),
        (None, true) if roadbed => Check::info(
            "wlr-output-power-management",
            "missing: the dark uses Roadbed atomic KMS solid-black OLED blanking (DisplayPort links stay alive)",
        ),
        (None, true) if niri && !black => Check::info(
            "wlr-output-power-management",
            "missing: the dark asks niri to turn the monitors off",
        ),
        (None, true) if dark => Check::fail(
            "wlr-output-power-management",
            "missing and line.dark_command is empty: Layover can't turn the screens off",
        ),
        (None, true) => Check::info("wlr-output-power-management", "missing; the dark is off"),
    });
    let own = crate::session_lock::is_own(&cfg.line.lock_command);
    out.push(match version(SESSION_LOCK) {
        Some(v) => Check::ok(
            "ext-session-lock-v1",
            format!("version {v}: a lock screen can cover every screen"),
        ),
        None if own => Check::fail(
            "ext-session-lock-v1",
            "missing: layover-lock can't lock this compositor (set line.lock_command)",
        ),
        None => Check::info("ext-session-lock-v1", "missing; layover-lock can't run here"),
    });
    if cfg.line.dark_with == DarkWith::Black && dark {
        out.push(match version(GAMMA) {
            Some(v) => Check::ok(
                "wlr-gamma-control",
                format!(
                    "version {v}: the dark shows black (line.dark_with) and the screens stay on"
                ),
            ),
            None if roadbed => Check::info(
                "wlr-gamma-control",
                "missing: line.dark_with is \"black\"; Roadbed atomic KMS solid-black OLED blanking stands in",
            ),
            None => Check::info(
                "wlr-gamma-control",
                "missing: line.dark_with is \"black\" but the dark turns the screens off instead",
            ),
        });
    }
    if cfg.warm.enabled {
        out.push(match version(GAMMA) {
            Some(v) => Check::ok(
                "wlr-gamma-control",
                format!("version {v}: the night light warms the screens"),
            ),
            None => Check::fail(
                "wlr-gamma-control",
                "missing: the night light (warm.enabled) can't warm the screens",
            ),
        });
    }
    out
}

/// Whether a waybar config runs `layover bar`.
pub fn module_in(text: &str) -> bool {
    text.contains("layover bar")
}

/// Where hyprlock looks for its config: `$XDG_CONFIG_HOME`, then each of
/// `$XDG_CONFIG_DIRS`. It exits at once without one.
pub fn hyprlock_config() -> Option<PathBuf> {
    let dir = |v: &str| std::env::var_os(v).filter(|d| !d.is_empty());
    let home = dir("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dir("HOME").map(|h| PathBuf::from(h).join(".config")));
    let system = dir("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into());
    home.into_iter()
        .chain(std::env::split_paths(&system))
        .map(|d| d.join("hypr/hyprlock.conf"))
        .find(|p| p.is_file())
}

/// The lock command, given where its program was found (`None`: nowhere)
/// and where hyprlock's config is.
pub fn lock(cfg: &Config, found: Option<PathBuf>, hyprlock: Option<PathBuf>) -> Check {
    let prog = cfg.line.lock_command.first().map(String::as_str).unwrap_or("");
    let is_hyprlock = prog.rsplit('/').next() == Some("hyprlock");
    let own_config = cfg.line.lock_command.iter().any(|a| a == "-c" || a.starts_with("--config"));
    match (cfg.line.lock, found) {
        (LockAt::Off, _) => Check::info("lock", "line.lock is off; Layover never locks on idle"),
        (_, Some(_)) if is_hyprlock && !own_config && hyprlock.is_none() => Check::fail(
            "lock",
            "hyprlock has no hyprlock.conf, so it exits and nothing locks (see the hyprlock wiki)",
        ),
        (_, Some(p)) => Check::ok("lock", format!("{prog} ({})", p.display())),
        (_, None) => {
            Check::fail("lock", format!("`{prog}` is not installed; the session can't lock"))
        }
    }
}

/// Which PAM service `layover-lock` checks the password with, given which of
/// `/etc/pam.d/layover` and `/etc/pam.d/login` exist.
pub fn pam(layover: bool, login: bool) -> Check {
    match (layover, login) {
        (true, _) => Check::ok("PAM", "/etc/pam.d/layover checks the password"),
        (false, true) => Check::info(
            "PAM",
            "no /etc/pam.d/layover, so layover-lock checks the password with /etc/pam.d/login",
        ),
        (false, false) => Check::fail(
            "PAM",
            "neither /etc/pam.d/layover nor /etc/pam.d/login: no password would unlock layover-lock",
        ),
    }
}

/// Directories the dynamic linker looks in for a library.
fn lib_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("LD_LIBRARY_PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    for d in [
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/lib64",
        "/usr/local/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
    ] {
        dirs.push(PathBuf::from(d));
    }
    dirs
}

/// The first `<stem>.so*` in the linker's directories.
pub fn find_lib(stem: &str) -> Option<PathBuf> {
    let prefix = format!("{stem}.so");
    lib_dirs().into_iter().find_map(|d| {
        std::fs::read_dir(&d)
            .into_iter()
            .flatten()
            .flatten()
            .find(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(&prefix)))
            .map(|e| e.path())
    })
}

/// The drawer's libraries: GTK 4 and gtk4-layer-shell.
pub fn libraries() -> Vec<Check> {
    [("GTK 4", "libgtk-4"), ("gtk4-layer-shell", "libgtk4-layer-shell")]
        .into_iter()
        .map(|(what, stem)| match find_lib(stem) {
            Some(p) => Check::ok(what, format!("{} (the drawer)", p.display())),
            None => Check::fail(what, format!("{stem}.so not found; the drawer needs it")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn globals(list: &[(&str, u32)]) -> Vec<(String, u32)> {
        list.iter().map(|(i, v)| (i.to_string(), *v)).collect()
    }

    fn status(checks: &[Check], what: &str) -> Status {
        checks.iter().find(|c| c.what == what).expect(what).status
    }

    #[test]
    fn lines_match_the_siblings() {
        assert_eq!(Check::ok("config", "~/x").line(), "ok   config: ~/x");
        assert_eq!(Check::fail("daemon", "").line(), "fail daemon");
        assert_eq!(Check::info("feeds", "none").line(), "info feeds: none");
        assert!(!failed(&[Check::ok("a", ""), Check::info("b", "")]));
        assert!(failed(&[Check::ok("a", ""), Check::fail("b", "")]));
    }

    #[test]
    fn a_full_compositor_passes() {
        let g = globals(&[
            ("wl_compositor", 6),
            (IDLE, 2),
            (LAYER_SHELL, 5),
            (OUTPUT_POWER, 1),
            (SESSION_LOCK, 1),
        ]);
        let checks = compositor(&g, &Config::default(), true, false, false);
        assert!(!failed(&checks), "{checks:?}");
        assert!(checks[0].detail.contains("read from Hyprland"));
        let roadbed = compositor(&g, &Config::default(), false, true, true);
        assert!(!failed(&roadbed), "{roadbed:?}");
        assert!(roadbed[0].detail.contains("read from Roadbed"));
        let sway = compositor(&g, &Config::default(), false, false, false);
        assert!(sway[0].detail.contains("every idle inhibitor"), "{}", sway[0].detail);
    }

    #[test]
    fn roadbed_reports_ipc_inhibitors_and_oled_blanking_ahead_of_niri() {
        let g = globals(&[(IDLE, 2), (LAYER_SHELL, 4), (SESSION_LOCK, 1)]);
        let standby = compositor(&g, &Config::default(), false, true, true);
        assert!(!failed(&standby), "{standby:?}");
        assert!(standby[0].detail.contains("read from Roadbed"));
        let power = standby.iter().find(|c| c.what == "wlr-output-power-management").unwrap();
        assert_eq!(power.status, Status::Info);
        assert!(power.detail.contains("atomic KMS solid-black OLED blanking"));

        let black_cfg = Config::parse("[line]\ndark_with = \"black\"").unwrap();
        let black = compositor(&g, &black_cfg, false, true, true);
        assert!(!failed(&black), "{black:?}");
        let power = black.iter().find(|c| c.what == "wlr-output-power-management").unwrap();
        assert_eq!(power.status, Status::Info);
        assert!(power.detail.contains("atomic KMS solid-black OLED blanking"));
        let gamma = black.iter().find(|c| c.what == "wlr-gamma-control").unwrap();
        assert_eq!(gamma.status, Status::Info);
        assert!(gamma.detail.contains("Roadbed atomic KMS solid-black OLED blanking"));
    }

    #[test]
    fn what_a_missing_protocol_costs() {
        let cfg = Config::default();
        let checks =
            compositor(&globals(&[(LAYER_SHELL, 4), (OUTPUT_POWER, 1)]), &cfg, true, false, false);
        assert_eq!(status(&checks, "ext-idle-notify-v1"), Status::Fail);

        let checks =
            compositor(&globals(&[(IDLE, 1), (OUTPUT_POWER, 1)]), &cfg, true, false, false);
        assert_eq!(status(&checks, "ext-idle-notify-v1"), Status::Ok);
        assert!(checks[0].detail.contains("version 1 only"));
        assert_eq!(status(&checks, "wlr-layer-shell"), Status::Fail);

        assert_eq!(status(&checks, "ext-session-lock-v1"), Status::Fail);
        let other = Config::parse("[line]\nlock_command = [\"swaylock\"]").unwrap();
        let checks = compositor(&globals(&[(IDLE, 2)]), &other, true, false, false);
        assert_eq!(status(&checks, "ext-session-lock-v1"), Status::Info);

        // A black dark needs only the gamma, and niri can be asked.
        let black = Config::parse("[line]\ndark_with = \"black\"").unwrap();
        let g = [(IDLE, 2), (LAYER_SHELL, 4), (SESSION_LOCK, 1), (GAMMA, 1)];
        let power = |g: &[(&str, u32)], cfg: &Config, niri| {
            status(&compositor(&globals(g), cfg, false, false, niri), "wlr-output-power-management")
        };
        assert_eq!(power(&g, &black, true), Status::Info);
        assert_eq!(power(&g[..3], &black, true), Status::Fail, "standby is what it must not do");
        assert_eq!(power(&g, &cfg, true), Status::Info);
        assert_eq!(power(&g, &cfg, false), Status::Fail);

        // No output power: a dark command stands in, else the dark can't work.
        let g = globals(&[(IDLE, 2), (LAYER_SHELL, 4)]);
        assert_eq!(
            status(&compositor(&g, &cfg, true, false, false), "wlr-output-power-management"),
            Status::Fail
        );
        let with_command =
            Config::parse("[line]\ndark_command = [\"true\"]\nwake_command = [\"true\"]").unwrap();
        assert_eq!(
            status(
                &compositor(&g, &with_command, true, false, false),
                "wlr-output-power-management",
            ),
            Status::Info
        );
    }

    #[test]
    fn the_waybar_module() {
        assert!(module_in(r#""custom/layover": { "exec": "~/.local/bin/layover bar" }"#));
        assert!(!module_in(r#""custom/layover": { "exec": "layover status" }"#));
    }

    #[test]
    fn a_password_can_always_be_checked() {
        assert_eq!(pam(true, true).status, Status::Ok);
        assert_eq!(pam(false, true).status, Status::Info);
        assert_eq!(pam(false, false).status, Status::Fail);
    }

    #[test]
    fn the_lock_command() {
        let ours = lock(&Config::default(), None, None);
        assert_eq!(ours.status, Status::Fail);
        assert!(ours.detail.contains("layover-lock"));
        let cfg = Config::parse("[line]\nlock_command = [\"hyprlock\"]").unwrap();
        let found = || Some(PathBuf::from("/usr/bin/hyprlock"));
        let conf = || Some(PathBuf::from("/home/me/.config/hypr/hyprlock.conf"));
        assert_eq!(lock(&cfg, found(), conf()).status, Status::Ok);
        let bare = lock(&cfg, found(), None);
        assert_eq!(bare.status, Status::Fail, "hyprlock exits without a config");
        let own = Config::parse("[line]\nlock_command = [\"hyprlock\", \"-c\", \"x\"]").unwrap();
        assert_eq!(lock(&own, found(), None).status, Status::Ok);
        let sway = Config::parse("[line]\nlock_command = [\"swaylock\"]").unwrap();
        assert_eq!(lock(&sway, found(), None).status, Status::Ok);
        let missing = lock(&cfg, None, None);
        assert_eq!(missing.status, Status::Fail);
        assert!(missing.detail.contains("hyprlock"));
        let off = Config::parse("[line]\nlock = \"off\"").unwrap();
        assert_eq!(lock(&off, None, None).status, Status::Info);
    }
}
