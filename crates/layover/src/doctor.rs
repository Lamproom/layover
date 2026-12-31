//! `layover doctor`: gathers what the compositor, the GPU, PipeWire, Roadbed,
//! Hyprland, the daemon and waybar say, and prints one line per check.
//! Everything here reads; `pactl` is only run if native PipeWire probing fails.

use anyhow::{Context, Result};
use layover_core::config::Config;
use layover_core::doctor::{self, Check};
use layover_core::feeds::Feed;
use layover_core::paths;
use layover_core::protocol::Reply;
use std::path::Path;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry,
};

/// The path with the home folder written as `~`.
fn tilde(p: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    match p.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

struct Registry;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Registry {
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

/// Every global the compositor offers, as `(interface, version)`.
fn globals() -> Result<Vec<(String, u32)>> {
    let conn =
        Connection::connect_to_env().context("no Wayland display (is WAYLAND_DISPLAY set?)")?;
    let (globals, _queue) =
        registry_queue_init::<Registry>(&conn).context("reading Wayland globals")?;
    Ok(globals.contents().clone_list().into_iter().map(|g| (g.interface, g.version)).collect())
}

fn config(checks: &mut Vec<Check>) -> Config {
    let path = paths::config_file();
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            checks.push(Check::fail("config", format!("{}: {e:#}", tilde(&path))));
            return Config::load_or_salvage(&path).0;
        }
    };
    checks.push(if path.exists() {
        Check::ok("config", tilde(&path))
    } else {
        Check::info("config", "no config file, using the shipped defaults")
    });
    if let Err(e) = layover_hacks::run_order(&cfg.saver) {
        checks.push(Check::fail("hacks", format!("[saver] {e}")));
    }
    for u in layover_hacks::unknown_ids(&cfg.saver) {
        checks.push(Check::info("hacks", u));
    }
    checks.push(pictures(&cfg.saver));
    match cfg.loosened().len() {
        0 => {}
        n => checks.push(Check::info(
            "limits",
            format!(
                "{n} value{} looser than shipped (`layover check` lists them)",
                if n == 1 { " is" } else { "s are" }
            ),
        )),
    }
    cfg
}

/// The picture source (`[saver.immich]` or `[saver] images`): how many
/// pictures the picture hacks have, or why they sit out.
fn pictures(saver: &layover_core::config::Saver) -> Check {
    if let Some(host) = saver.immich.base_url() {
        return match layover_hacks::immich::inspect(&saver.immich) {
            Err(e) => Check::fail("pictures", format!("immich: {e:#}")),
            Ok(report) => {
                let mut unmatched = String::new();
                if !report.missing_people.is_empty() {
                    unmatched.push_str(&format!(
                        "; unmatched people: {}",
                        report.missing_people.join(", ")
                    ));
                }
                if !report.missing_albums.is_empty() {
                    unmatched.push_str(&format!(
                        "; unmatched albums: {}",
                        report.missing_albums.join(", ")
                    ));
                }
                if report.count == 0 {
                    Check::info(
                        "pictures",
                        format!(
                            "0 matching pictures from {host}: the picture hacks sit out{unmatched}"
                        ),
                    )
                } else {
                    Check::ok("pictures", format!("{} from {host}{unmatched}", report.count))
                }
            }
        };
    }
    let Some(dir) = saver.images_dir() else {
        return Check::info(
            "pictures",
            "no [saver] images folder or [saver.immich]: the picture hacks sit out",
        );
    };
    if !dir.is_dir() {
        return Check::fail("pictures", format!("[saver] images: {} is not a folder", tilde(&dir)));
    }
    match layover_hacks::pictures::scan(&dir).len() {
        0 => Check::info(
            "pictures",
            format!("no JPEG, PNG or WebP in {}: the picture hacks sit out", tilde(&dir)),
        ),
        n => Check::ok("pictures", format!("{n} in {}", tilde(&dir))),
    }
}

fn daemon() -> Vec<Check> {
    let mut out = vec![];
    let alive = crate::ask(&layover_core::protocol::Request::Status);
    out.push(match &alive {
        Ok(lamp) => Check::ok(
            "daemon",
            format!("running: {}", lamp.tooltip.lines().next().unwrap_or_default()),
        ),
        Err(_) => Check::fail(
            "daemon",
            "not running (`systemctl --user start layover.service`, or `layover daemon`)",
        ),
    });
    if alive.is_ok() {
        let running = crate::daemon_version();
        out.push(match running {
            Ok(v) if v == crate::VERSION => Check::ok("version", v),
            Ok(v) => Check::fail(
                "version",
                format!("the daemon is {v} and this is {}: restart the daemon", crate::VERSION),
            ),
            Err(_) => Check::fail(
                "version",
                format!("the daemon is an older build than {}: restart the daemon", crate::VERSION),
            ),
        });
    }
    let state = std::process::Command::new("systemctl")
        .args(["--user", "is-active", "layover.service"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    match state.as_deref() {
        Ok("active") => out.push(Check::ok("layover.service", "active")),
        Ok("failed") => out.push(Check::fail(
            "layover.service",
            format!("failed (see {})", tilde(&paths::log_file())),
        )),
        Ok(s) if alive.is_ok() => out.push(Check::info(
            "layover.service",
            format!("{s}; the daemon was started some other way"),
        )),
        Ok(s) => out.push(Check::info("layover.service", s.to_string())),
        Err(_) => {}
    }
    out
}

fn audio() -> Check {
    let pw_err = match crate::audio_hold::probe(std::time::Duration::from_secs(2)) {
        Ok(st) => {
            return Check::ok(
                "PipeWire",
                format!(
                    "native audio and microphone holds (audio {}, mic {})",
                    if st.audio_playing { "playing" } else { "quiet" },
                    if st.mic_recording { "recording" } else { "quiet" }
                ),
            );
        }
        Err(e) => e,
    };

    match crate::daemon::command_output("pactl", &["-f", "json", "list", "sink-inputs"]) {
        Some(json) => match layover_core::holds::audio_playing(&json) {
            Ok(playing) => Check::ok(
                "pactl",
                format!(
                    "fallback audio and microphone holds (audio {})",
                    if playing { "playing" } else { "quiet" }
                ),
            ),
            Err(e) => Check::fail("pactl", format!("{e:#}")),
        },
        None => Check::fail("PipeWire", format!("{pw_err:#}")),
    }
}

/// Whether the monitors' brightness can be set, as the daemon found it: two
/// programs asking the monitors at once would only get in each other's way.
fn brightness(cfg: &Config) -> Check {
    let what = "brightness";
    if !cfg.brightness.enabled {
        return Check::info(
            what,
            match crate::brightness::ready() {
                Ok(_) => "off (brightness.enabled); ddcutil can use the bus".into(),
                Err(why) => format!("off (brightness.enabled); {why}"),
            },
        );
    }
    if let Err(why) = crate::brightness::ready() {
        return Check::fail(what, format!("the monitors keep the level they have: {why}"));
    }
    let read = layover_core::protocol::Request::Brightness {
        level: None,
        until_morning: false,
        auto: false,
    };
    match crate::talk(&read) {
        Ok(Reply::Brightness { brightness: b }) if b.unavailable => Check::info(what, b.headline),
        Ok(Reply::Brightness { brightness: b }) => Check::ok(what, b.headline),
        Ok(Reply::Error { error }) => Check::info(what, error),
        _ => Check::info(what, "ddcutil can use the bus; the daemon doesn't say more"),
    }
}

fn feeds(cfg: &Config) -> Check {
    let (mut reading, mut missing) = (vec![], vec![]);
    for feed in Feed::ALL {
        let Some(prog) = cfg.feeds.command(feed).first() else { continue };
        if crate::feeds::resolve(prog).is_some() {
            reading.push(feed.key());
        } else {
            missing.push(feed.key());
        }
    }
    let mut detail = if reading.is_empty() {
        "reading none".to_string()
    } else {
        format!("reading {}", reading.join(", "))
    };
    if !missing.is_empty() {
        detail.push_str(&format!(" (not installed: {})", missing.join(", ")));
    }
    Check::info("feeds", detail)
}

/// Check whether `gantry-bar` is running, or fall back to Waybar config.
fn bar_check() -> Check {
    if gantry_running() {
        return Check::ok("bar", "gantry-bar is running");
    }
    match layover_core::waybar::config_path() {
        Some(p) => {
            // The module may sit in a file the config includes.
            let has = p
                .parent()
                .and_then(|d| std::fs::read_dir(d).ok())
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.path())
                .chain([p.clone()])
                .filter_map(|f| std::fs::read_to_string(f).ok())
                .any(|text| doctor::module_in(&text));
            if has {
                Check::ok("waybar config", format!("{}: has `layover bar`", tilde(&p)))
            } else {
                Check::info(
                    "waybar config",
                    format!(
                        "no module next to {} runs `layover bar`, so there is no lamp",
                        tilde(&p)
                    ),
                )
            }
        }
        None => Check::info("waybar config", "not found"),
    }
}

fn gantry_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|e| {
        let name = e.file_name();
        let Some(s) = name.to_str() else {
            return false;
        };
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "gantry-bar")
    })
}

/// Everything `layover doctor` checks, in the order it prints them.
pub fn checks() -> Vec<Check> {
    let mut out = vec![];
    let cfg = config(&mut out);
    out.extend(daemon());
    let roadbed = crate::dark::roadbed_here();
    match globals() {
        Ok(g) => out.extend(doctor::compositor(
            &g,
            &cfg,
            crate::looker::hyprland_here(),
            roadbed,
            crate::dark::niri_here(),
        )),
        Err(e) => out.push(Check::fail("Wayland", format!("{e:#}"))),
    }
    out.push(match layover_hacks::gpu::Gpu::headless() {
        Ok(gpu) => Check::ok("Vulkan", gpu.describe()),
        Err(e) => Check::fail("Vulkan", format!("{e:#}")),
    });
    out.push(brightness(&cfg));
    out.push(audio());
    if roadbed {
        if cfg.holds.inhibitors {
            out.push(match bar_anchor::roadbed::idle_inhibitors() {
                Ok(_) => Check::ok(
                    "Roadbed IPC",
                    "idle inhibitors are read over IPC; atomic KMS solid-black OLED blanking is available",
                ),
                Err(_) => Check::fail("Roadbed IPC", "its socket is there but doesn't answer"),
            });
        } else {
            out.push(match bar_anchor::roadbed::info() {
                Ok(_) => Check::ok(
                    "Roadbed IPC",
                    "atomic KMS solid-black OLED blanking is available; holds.inhibitors is off",
                ),
                Err(_) => Check::fail("Roadbed IPC", "its socket is there but doesn't answer"),
            });
        }
    } else if cfg.holds.inhibitors {
        out.push(match bar_anchor::hypr::query("j/clients").ok() {
            Some(_) => Check::ok("Hyprland IPC", "idle inhibitors are read from its clients"),
            None if crate::looker::hyprland_here() => {
                Check::fail("Hyprland IPC", "its socket is there but doesn't answer")
            }
            None => Check::info(
                "compositor IPC",
                "not Roadbed or Hyprland; the compositor counts inhibitors",
            ),
        });
    }
    let prog = cfg.line.lock_command.first().map(String::as_str).unwrap_or("");
    out.push(doctor::lock(&cfg, crate::locker::find(prog), doctor::hyprlock_config()));
    if layover_core::session_lock::is_own(&cfg.line.lock_command) {
        let service = |name: &str| Path::new("/etc/pam.d").join(name).is_file();
        out.push(doctor::pam(service("layover"), service("login")));
    }
    out.push(match crate::logind::check() {
        Ok(()) if !cfg.line.lock_before_sleep => {
            Check::info("logind", "answers; line.lock_before_sleep is off")
        }
        Ok(()) => Check::ok("logind", "locks before sleep and on `loginctl lock-session`"),
        Err(e) => {
            Check::info("logind", format!("no answer, so nothing locks before sleep ({e:#})"))
        }
    });
    for (key, cmd) in
        [("dark_command", &cfg.line.dark_command), ("wake_command", &cfg.line.wake_command)]
    {
        if let Some(prog) = cmd.first()
            && crate::feeds::resolve(prog).is_none()
        {
            out.push(Check::fail(key, format!("line.{key} runs `{prog}`, which is not installed")));
        }
    }
    out.push(feeds(&cfg));
    out.push(bar_check());
    out.push(match bar_anchor::compositor() {
        Some(wm) => {
            Check::ok("compositor", format!("{wm}: the drawer opens from the clicked moon"))
        }
        None => Check::info(
            "compositor",
            "not Hyprland, Roadbed, sway or niri; the drawer opens centered",
        ),
    });
    let board = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("layover-board")))
        .filter(|p| p.exists());
    out.push(match board {
        Some(p) => Check::ok("drawer", tilde(&p)),
        None => Check::info("drawer", "layover-board is not next to layover; it must be on PATH"),
    });
    out.extend(greeter_checks());
    out.extend(doctor::libraries());
    out
}

fn greeter_checks() -> Vec<Check> {
    let mut out = Vec::new();
    let greeter_bin = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("layover-greeter")))
        .filter(|p| p.exists())
        .or_else(|| crate::feeds::resolve("layover-greeter"));
    out.push(match greeter_bin {
        Some(p) => Check::ok("greeter", tilde(&p)),
        None => Check::info("greeter", "layover-greeter is not installed"),
    });
    let drop_dir = paths::greeter_dir();
    if drop_dir.is_dir() {
        if !crate::greeter_sync::dir_writable(&drop_dir) {
            out.push(Check::fail(
                "greeter drop",
                format!(
                    "{} is not writable by this user (check ownership and /etc/tmpfiles.d/lamproom-greeter.conf)",
                    drop_dir.display()
                ),
            ));
        } else {
            let have: Vec<&str> = ["theme.json", "greeter.toml", "signal-rail.json"]
                .into_iter()
                .filter(|f| drop_dir.join(f).is_file())
                .collect();
            out.push(if have.len() == 3 {
                Check::ok("greeter drop", format!("{} ({})", drop_dir.display(), have.join(", ")))
            } else {
                Check::info(
                    "greeter drop",
                    format!("{} missing files (run `layover sync-greeter`)", drop_dir.display()),
                )
            });
        }
    } else {
        out.push(Check::info("greeter drop", format!("{} not created yet", drop_dir.display())));
    }
    let enabled = std::process::Command::new("systemctl")
        .args(["is-enabled", "greetd.service"])
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        });
    out.push(match enabled.as_deref() {
        Some("enabled") => Check::ok("greetd", "enabled"),
        Some(other) => Check::info("greetd", other),
        None => Check::info("greetd", "not installed"),
    });
    out
}
