//! `layover`: the daemon, the saver, the waybar module and the CLI.

// On Windows it is also the .scr, which must not flash a console window;
// `main` borrows the parent's console for the CLI instead.
#![cfg_attr(windows, windows_subsystem = "windows")]

// The daemon, the Wayland saver and everything that reads the desk are
// Linux (Wayland) only; the hacks, the wear test, the thumbnails and the
// windowed saver (`window.rs`, Windows' .scr) build everywhere.
#[cfg(target_os = "linux")]
mod audio_hold;
#[cfg(target_os = "linux")]
mod audition;
#[cfg(target_os = "linux")]
mod backdrop;
#[cfg(target_os = "linux")]
mod brightness;
#[cfg(target_os = "linux")]
mod daemon;
#[cfg(target_os = "linux")]
mod dark;
#[cfg(target_os = "linux")]
mod desk;
#[cfg(target_os = "linux")]
mod doctor;
#[cfg(target_os = "linux")]
mod feeds;
#[cfg(target_os = "linux")]
mod greeter_sync;
#[cfg(target_os = "linux")]
mod hud;
#[cfg(target_os = "linux")]
mod locker;
#[cfg(target_os = "linux")]
mod log;
#[cfg(target_os = "linux")]
mod logind;
#[cfg(target_os = "linux")]
mod looker;
#[cfg(target_os = "linux")]
mod nightlight;
#[cfg(target_os = "linux")]
mod saver;
#[cfg(target_os = "linux")]
mod wayland;
mod window;

use anyhow::{Context, Result, anyhow, bail};
use layover_core::config::{Concern, Config, Weight};
use layover_core::config_edit;
use layover_core::lamp::Lamp;
use layover_core::paths;
use layover_core::protocol::{Reply, Request};
use layover_core::span::{parse_delay, parse_duration};
use layover_hacks::wear::{self, Budget};
use layover_hacks::{HACKS, renderer::CareSettings};
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// The version and the commit it was built from.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), env!("LAYOVER_BUILD"));

const USAGE: &str = "\
layover: a screensaver for Wayland that looks after your monitor

Usage:
  layover daemon                 run the idle line (start it from your compositor)
  layover bar                    the waybar module: one JSON line per change
  layover toggle [--center]      open or close the drawer from the clicked moon
  layover show [--center]        open the drawer
  layover menu [--center]        the quick menu: holds, start, Audition (the lamp's right click)
  layover status [--json]        what the idle line is doing, and why (exits 1 when the
                                 daemon isn't running)
  layover now                    start the saver now
  layover stop                   stop the saver
  layover lock                   lock the session now (line.lock_command)
  layover dark [--delay <duration>]
                                 darken the screens now, until the next input; the delay
                                 (\"600ms\", \"1s\") lets go of the key that asked
  layover hold <duration>        hold the saver, the lock and the dark (\"1h\", \"30m\");
                                 \"+15m\" or \"-15m\" lengthens or shortens a hold
  layover next [<id>]            start the next run with a hack, or skip the one up next
  layover release                end a hold
  layover warm off|on            turn the night light off until morning, or back on
  layover brightness [get]       how bright the monitors are set, and until when
  layover brightness <10..100> [--until-morning]
                                 hold them at a percent until the next fade begins, or
                                 through it until morning
  layover brightness auto        follow the hour again
  layover check                  check the config and list every value looser than shipped
  layover doctor [--json]        check the setup: the daemon, the compositor, Vulkan,
                                 PipeWire, the lock, waybar and the drawer
  layover hacks                  list the hacks (* in the rotation, ** starred)
  layover rotation <id> never|sometimes|often
                                 take a hack out of the rotation, put it back, or star it
  layover audition [--from <id>] step through every hack on the screen: arrows step,
                                 k keeps one in the rotation or leaves it out, s stars it,
                                 space pauses, Esc or a click ends it
  layover saver [--hack <id>]... [--for <duration>]
                                 show hacks now, without the daemon
  layover wear [<id>...] [--minutes <n>] [--out <dir>] [--canvas <W>x<H>]
                                 run the wear test against your config, on your desk or a
                                 canvas of that size, and write heat maps
  layover thumbs [<id>...] [--force] [--first=<id>,<id>] [--gentle]
                                 draw the drawer's thumbnails (only stale ones unless --force),
                                 some of them first, with a pause between
  layover sync-greeter           sync theme, settings, plate and Signal Rail to /var/lib/lamproom/greeter/
  layover --version

The config is ~/.config/layover/layover.toml; `layover check` explains it.
";

fn main() {
    #[cfg(windows)]
    // SAFETY: plain Win32 call with a constant; failure only means no console.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("layover: {e:#}");
            2
        }
    };
    std::process::exit(code);
}

fn load_config() -> Result<Config> {
    Config::load(&paths::config_file())
}

fn run(args: &[String]) -> Result<i32> {
    let Some(cmd) = args.first() else {
        print!("{USAGE}");
        return Ok(0);
    };
    let rest = &args[1..];
    // Before anything runs: asking what a command does must not do it.
    if rest.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return Ok(0);
    }
    // Windows runs a screensaver as `<name>.scr /s` (show), `/p <hwnd>`
    // (the settings' little preview) and `/c` (configure).
    if let Some(code) = screensaver_args(cmd, rest)? {
        return Ok(code);
    }
    #[cfg(not(target_os = "linux"))]
    if matches!(
        cmd.as_str(),
        "daemon"
            | "audition"
            | "bar"
            | "status"
            | "toggle"
            | "show"
            | "menu"
            | "now"
            | "stop"
            | "release"
            | "hold"
            | "next"
            | "warm"
            | "brightness"
            | "lock"
            | "dark"
            | "backdrop"
            | "sync-greeter"
            | "doctor"
    ) {
        return wayland_only(cmd);
    }
    check_args(cmd, rest)?;
    match cmd.as_str() {
        #[cfg(target_os = "linux")]
        "daemon" => daemon_cmd(),
        "saver" => saver_cmd(rest),
        #[cfg(target_os = "linux")]
        "audition" => {
            let cfg = load_config()?;
            let from = match rest {
                [] => None,
                [flag, id] if flag == "--from" => Some(id.as_str()),
                _ => bail!("usage: layover audition [--from <id>]"),
            };
            let start = match from {
                Some(id) => HACKS
                    .iter()
                    .position(|h| h.id == id)
                    .ok_or_else(|| anyhow!("no hack called `{id}` (`layover hacks` lists them)"))?,
                None => 0,
            };
            let hacks = (0..HACKS.len()).map(|i| &HACKS[(start + i) % HACKS.len()]).collect();
            saver::run(&cfg, saver::Options { hacks, run_for: None, audition: true })?;
            Ok(0)
        }
        "bar" => bar(),
        "status" => {
            let json = !rest.is_empty();
            match ask(&Request::Status) {
                Ok(lamp) if json => println!("{}", lamp.to_line()),
                Ok(lamp) => println!("{}", lamp.tooltip),
                Err(_) if json && connect().is_err() => {
                    println!("{}", Lamp::off().to_line());
                    return Ok(1);
                }
                Err(_) if connect().is_err() => {
                    println!("{}", Lamp::off().tooltip);
                    println!(
                        "`layover doctor` says why; its log is {}.",
                        paths::log_file().display()
                    );
                    return Ok(1);
                }
                Err(e) => return Err(e.context("the daemon is running but didn't answer")),
            }
            Ok(0)
        }
        cmd @ ("toggle" | "show" | "menu") => {
            let cfg = load_config().unwrap_or_default();
            // Ask the compositor first: the cursor is still on the icon.
            let hint = layover_core::waybar::load_layout().unwrap_or_default().hint();
            let center = rest.iter().any(|a| a == "--center");
            let anchor = bar_anchor::anchor(&cfg.bar.namespace, hint, center);
            ask(&match cmd {
                "toggle" => Request::Toggle { anchor },
                "menu" => Request::Menu { anchor },
                _ => Request::Show { anchor },
            })?;
            Ok(0)
        }
        "now" => print_reply(ask(&Request::Now)?),
        "stop" => print_reply(ask(&Request::Stop)?),
        "release" => print_reply(ask(&Request::Release)?),
        #[cfg(target_os = "linux")]
        "lock" => {
            if connect().is_ok() {
                ask(&Request::Lock)?;
            } else {
                let mut cmd = Config::load_or_salvage(&paths::config_file()).0.line.lock_command;
                if cmd.is_empty() {
                    cmd = vec![layover_core::session_lock::PROGRAM.into()];
                }
                locker::lock_now(&cmd)?;
            }
            Ok(0)
        }
        #[cfg(target_os = "linux")]
        "dark" => {
            let delay = dark_delay(rest)?;
            if connect().is_ok() {
                ask(&Request::Dark { delay_ms: delay.as_millis() as u64 })?;
            } else {
                dark_alone(delay)?;
            }
            Ok(0)
        }
        "hold" => {
            let d = rest.first().ok_or_else(|| anyhow!("hold how long? e.g. `layover hold 1h`"))?;
            // `+15m` and `-15m` lengthen and shorten a hold (the lamp's wheel).
            let (sign, d) = match d.as_bytes().first() {
                Some(b'+') => (Some(1), &d[1..]),
                Some(b'-') => (Some(-1), &d[1..]),
                _ => (None, d.as_str()),
            };
            let secs = parse_duration(d).map_err(|e| anyhow!(e))?.as_secs();
            print_reply(ask(&match sign {
                Some(s) => Request::Extend { secs: s * secs as i64 },
                None => Request::Hold { secs },
            })?)
        }
        "next" => {
            let hack = rest.first().cloned();
            if let Some(id) = &hack
                && layover_hacks::find(id).is_none()
            {
                bail!("no hack called `{id}` (`layover hacks` lists them)");
            }
            ask(&Request::Next { hack: hack.clone() })?;
            match hack {
                Some(id) => println!("the next run starts with {id}"),
                None => println!("skipped the hack that was next"),
            }
            Ok(0)
        }
        "warm" => {
            let on = match rest.first().map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => bail!("`layover warm off` or `layover warm on`"),
            };
            ask(&Request::Warm { on })?;
            println!(
                "{}",
                if on { "night light back on" } else { "night light off until morning" }
            );
            Ok(0)
        }
        "brightness" => {
            let view = match talk(&brightness_request(rest)?)? {
                Reply::Brightness { brightness } => brightness,
                Reply::Error { error } => bail!(error),
                _ => bail!("the daemon answered something else"),
            };
            println!("{}\n{}", view.headline, view.summary);
            Ok(0)
        }
        "check" => check(),
        #[cfg(target_os = "linux")]
        "doctor" => {
            let checks = doctor::checks();
            if rest.is_empty() {
                for c in &checks {
                    println!("{}", c.line());
                }
            } else {
                println!("{}", layover_core::doctor::json(&checks));
            }
            Ok(if layover_core::doctor::failed(&checks) { 1 } else { 0 })
        }
        "hacks" => {
            let cfg = load_config().unwrap_or_default();
            for h in HACKS {
                let mark = match cfg.saver.weight(h.id) {
                    Weight::Never => " ",
                    Weight::Sometimes => "*",
                    Weight::Often => "**",
                };
                println!("{mark:<2} {:<16} {}", h.id, h.about);
            }
            Ok(0)
        }
        "rotation" => rotation_cmd(rest),
        "wear" => wear_cmd(rest),
        "thumbs" => thumbs_cmd(rest),
        #[cfg(target_os = "linux")]
        "backdrop" => backdrop::cmd(rest),
        #[cfg(target_os = "linux")]
        "sync-greeter" => {
            let (cfg, _) = Config::load_or_salvage(&paths::config_file());
            let r = greeter_sync::sync_all(&cfg, None)?;
            if !r.writable {
                eprintln!(
                    "layover: greeter drop dir {} is not writable by this user (check ownership and /etc/tmpfiles.d/lamproom-greeter.conf)",
                    r.dir
                );
                return Ok(1);
            }
            println!(
                "greeter sync ({}): theme={} config={} plate={} rail={}",
                r.dir, r.wrote_theme, r.wrote_config, r.wrote_plate, r.wrote_rail
            );
            Ok(0)
        }
        "-V" | "--version" | "version" => {
            println!("layover {VERSION}");
            Ok(0)
        }
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(0)
        }
        other => bail!("no command `{other}` (`layover help` lists them)"),
    }
}

/// Refuse arguments a command doesn't take, so a typo is not ignored.
fn check_args(cmd: &str, rest: &[String]) -> Result<()> {
    let (most, flags): (usize, &[&str]) = match cmd {
        "daemon" | "bar" | "now" | "stop" | "release" | "check" | "hacks" | "sync-greeter" => {
            (0, &[])
        }
        "status" | "doctor" => (1, &["--json"]),
        "lock" => (0, &[]),
        "toggle" | "show" | "menu" => (1, &["--center"]),
        "hold" | "next" | "warm" => (1, &[]),
        _ => return Ok(()),
    };
    if let Some(odd) = rest
        .iter()
        .find(|a| rest.len() > most || (!flags.is_empty() && !flags.contains(&a.as_str())))
    {
        bail!("`layover {cmd}` doesn't take `{odd}` (`layover help` lists the commands)");
    }
    Ok(())
}

/// What `layover brightness` asks for.
fn brightness_request(rest: &[String]) -> Result<Request> {
    let usage = || anyhow!("usage: layover brightness [get | auto | <10..100> [--until-morning]]");
    let (mut level, mut auto) = (None, false);
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let until_morning = match words.as_slice() {
        [] | ["get"] => false,
        ["auto"] => {
            auto = true;
            false
        }
        [n] | [n, "--until-morning"] => {
            let percent: u8 = n.trim_end_matches('%').parse().map_err(|_| usage())?;
            if !layover_core::brightness::LEVELS.contains(&percent) {
                bail!("{percent} is not a brightness: 10 to 100");
            }
            level = Some(percent);
            words.len() == 2
        }
        _ => return Err(usage()),
    };
    Ok(Request::Brightness { level, until_morning, auto })
}

/// How long `layover dark` waits first.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn dark_delay(rest: &[String]) -> Result<Duration> {
    let text = match rest {
        [] => return Ok(Duration::ZERO),
        [flag, d] if flag == "--delay" => d.as_str(),
        [one] => one
            .strip_prefix("--delay=")
            .ok_or_else(|| anyhow!("usage: layover dark [--delay <duration>]"))?,
        _ => bail!("usage: layover dark [--delay <duration>]"),
    };
    parse_delay(text).map_err(|e| anyhow!(e))
}

/// `layover dark` without a daemon: turn the outputs off and leave.
#[cfg(target_os = "linux")]
fn dark_alone(delay: Duration) -> Result<()> {
    use layover_core::config::DarkWith;
    let (cfg, _) = Config::load_or_salvage(&paths::config_file());
    // A black dark lasts only while the program that shows it runs, and
    // "black" is set for a monitor that must not lose its link in standby.
    if cfg.line.dark_with == DarkWith::Black {
        bail!(
            "line.dark_with is \"black\", which needs the daemon (`layover daemon` starts it); \
             turning the screens off instead could drop the monitor's link"
        );
    }
    std::thread::sleep(delay);
    match wayland::power_off() {
        Err(_) if dark::roadbed_here() => dark::roadbed_power(false).context("asking roadbed"),
        Err(_) if dark::niri_here() => dark::niri_power(false).context("asking niri"),
        done => done,
    }
}

/// What Windows asks of a screensaver, if this is it: `/s` shows the
/// saver, `/c` says where the config is, `/p` (a preview in the settings'
/// little window) shows nothing.
fn screensaver_args(cmd: &str, rest: &[String]) -> Result<Option<i32>> {
    let flag = cmd.trim_start_matches(['/', '-']).to_ascii_lowercase();
    let flag = flag.split(':').next().unwrap_or_default();
    if !cmd.starts_with('/') || !matches!(flag, "s" | "p" | "c") {
        return Ok(None);
    }
    let _ = rest;
    match flag {
        "s" => {
            let (cfg, _) = Config::load_or_salvage(&paths::config_file());
            let hacks = layover_hacks::run_order(&cfg.saver)
                .or_else(|_| layover_hacks::run_order(&Default::default()))
                .map_err(|e| anyhow!(e))?;
            window::run(&cfg, window::Options { hacks, run_for: None, window: None, shots: None })?;
            Ok(Some(0))
        }
        "c" => {
            println!(
                "Layover's settings are in {}; `layover check` explains them.",
                paths::config_file().display()
            );
            Ok(Some(0))
        }
        _ => Ok(Some(0)),
    }
}

#[cfg(target_os = "linux")]
fn daemon_cmd() -> Result<i32> {
    daemon::run().inspect_err(|e| log::log(&format!("the daemon ended: {e:#}")))?;
    Ok(0)
}

fn print_reply(lamp: Lamp) -> Result<i32> {
    println!("{}", lamp.tooltip);
    Ok(0)
}

#[cfg(unix)]
fn connect() -> Result<UnixStream> {
    UnixStream::connect(paths::socket())
        .context("Layover's daemon isn't running (`layover daemon` starts it)")
}

/// No daemon here: Windows runs Layover as its screensaver (`layover.scr`).
#[cfg(not(unix))]
fn connect() -> Result<std::net::TcpStream> {
    bail!(
        "Layover's daemon runs on Linux (Wayland) only; on {} the system starts the saver",
        platform()
    )
}

/// This platform, in words.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn platform() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "this platform"
    }
}

/// Commands that need the daemon or Wayland, where neither exists.
#[cfg(not(target_os = "linux"))]
fn wayland_only(cmd: &str) -> Result<i32> {
    bail!(
        "`layover {cmd}` needs the daemon, which runs on Linux (Wayland) only; on {} \
         `layover saver` shows the hacks (on Windows, install layover.scr as the screensaver)",
        platform()
    )
}

/// One request to the daemon and its answer.
fn talk(req: &Request) -> Result<Reply> {
    let mut s = connect()?;
    s.set_read_timeout(Some(Duration::from_secs(11)))?;
    writeln!(s, "{}", serde_json::to_string(req)?)?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line)?;
    serde_json::from_str(&line).context("the daemon's answer isn't a reply")
}

fn ask(req: &Request) -> Result<Lamp> {
    match talk(req)? {
        Reply::Lamp(l) => Ok(l),
        Reply::Error { error } => bail!(error),
        _ => bail!("the daemon answered something else"),
    }
}

/// The running daemon's version, for `layover doctor`.
#[cfg(target_os = "linux")]
fn daemon_version() -> Result<String> {
    match talk(&Request::Version)? {
        Reply::Version { version } => Ok(version),
        _ => bail!("an older build"),
    }
}

/// The waybar module: print the lamp on every change, and the off lamp
/// (then try again) whenever the daemon is gone.
fn bar() -> Result<i32> {
    let mut out = std::io::stdout().lock();
    let mut shown_off = false;
    loop {
        if let Ok(mut s) = connect()
            && writeln!(s, "{}", serde_json::to_string(&Request::Watch)?).is_ok()
        {
            shown_off = false;
            for line in BufReader::new(s).lines() {
                let Ok(line) = line else { break };
                let line = match serde_json::from_str::<Lamp>(&line) {
                    Ok(lamp) => markup(lamp).to_line(),
                    Err(_) => line,
                };
                writeln!(out, "{line}")?;
                out.flush()?;
            }
        }
        if !shown_off {
            writeln!(out, "{}", Lamp::off().to_line())?;
            out.flush()?;
            shown_off = true;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Waybar shows a custom module's tooltip as Pango markup: escape it, and
/// set the first line (the state and why) in bold.
fn markup(mut lamp: Lamp) -> Lamp {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut lines = lamp.tooltip.lines();
    let first = lines.next().map(|l| format!("<b>{}</b>", esc(l))).unwrap_or_default();
    let rest: Vec<String> = lines.map(esc).collect();
    lamp.tooltip = std::iter::once(first).chain(rest).collect::<Vec<_>>().join("\n");
    lamp
}

fn check() -> Result<i32> {
    let path = paths::config_file();
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            println!("{}: {e:#}", path.display());
            let (cfg, problems) = Config::load_or_salvage(&path);
            println!("\nNot used, until you fix it:");
            for p in problems {
                println!("  {p}");
            }
            println!("The daemon runs on the rest: {}", cfg.summary());
            return Ok(1);
        }
    };
    println!(
        "{}",
        if path.exists() {
            path.display().to_string()
        } else {
            format!("{} (not found: shipped defaults)", path.display())
        }
    );
    println!("{}", cfg.summary());
    if let Err(e) = layover_hacks::run_order(&cfg.saver) {
        println!("[saver] {e}");
        return Ok(1);
    }
    for n in cfg.notes().into_iter().chain(layover_hacks::unknown_ids(&cfg.saver)) {
        println!("note: {n}");
    }
    let loose = cfg.loosened();
    if loose.is_empty() {
        println!("Every limit is at or inside the shipped value.");
        return Ok(0);
    }
    for (concern, title) in
        [(Concern::Panel, "puts your monitor at risk"), (Concern::Power, "costs power")]
    {
        let group: Vec<_> = loose.iter().filter(|l| l.concern == concern).collect();
        if group.is_empty() {
            continue;
        }
        println!("\nLooser than shipped, {title}:");
        for l in group {
            println!("  {} = {} (shipped {})\n    {}", l.key, l.value, l.shipped, l.why);
        }
    }
    Ok(0)
}

/// `layover rotation <id> <weight>`: through the daemon, so its rotation
/// changes at once; straight into the config when no daemon runs.
fn rotation_cmd(rest: &[String]) -> Result<i32> {
    let [id, weight] = rest else {
        bail!("usage: layover rotation <id> never|sometimes|often");
    };
    let weight: Weight = weight.parse().map_err(|e: String| anyhow!(e))?;
    if layover_hacks::find(id).is_none() {
        bail!("no hack called `{id}` (`layover hacks` lists them)");
    }
    let req = Request::Rotation { hack: id.clone(), weight };
    if connect().is_ok() {
        ask(&req)?;
    } else {
        let path = paths::config_file();
        let (text, cfg) = config_edit::plan_weight(&path, id, weight)?;
        layover_hacks::run_order(&cfg.saver).map_err(|e| anyhow!(e))?;
        config_edit::write(&path, &text)?;
    }
    println!(
        "{id}: {}",
        match weight {
            Weight::Never => "out of the rotation",
            Weight::Sometimes => "in the rotation",
            Weight::Often => "starred, twice a round",
        }
    );
    Ok(0)
}

fn saver_cmd(rest: &[String]) -> Result<i32> {
    // A config broken while the daemon runs must not cost the saver.
    let (cfg, problems) = Config::load_or_salvage(&paths::config_file());
    for p in problems {
        eprintln!("layover saver: config: {p}; that setting is not used");
    }
    let mut ids = Vec::new();
    let mut run_for = None;
    let mut window = None;
    let mut shots = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--hack" => ids.push(it.next().ok_or_else(|| anyhow!("--hack needs an id"))?.clone()),
            "--for" => {
                let d = it.next().ok_or_else(|| anyhow!("--for needs a duration"))?;
                run_for = Some(parse_duration(d).map_err(|e| anyhow!(e))?);
            }
            // The windowed saver Windows and macOS use, in a window here.
            "--window" => {
                let s = it.next().ok_or_else(|| anyhow!("--window needs a size, e.g. 1280x720"))?;
                let (w, h) = s.split_once('x').ok_or_else(|| anyhow!("--window takes WxH"))?;
                window = Some([w.parse()?, h.parse()?]);
            }
            // A PNG of the first output every few seconds, into a folder.
            "--shots" => {
                let dir = it.next().ok_or_else(|| anyhow!("--shots needs a folder"))?;
                std::fs::create_dir_all(dir)?;
                shots = Some((PathBuf::from(dir), 5.0));
            }
            other => bail!("unknown option `{other}`"),
        }
    }
    let hacks = if ids.is_empty() {
        layover_hacks::run_order(&cfg.saver)
            .or_else(|_| layover_hacks::run_order(&Default::default()))
    } else {
        layover_hacks::rotation(&ids)
    }
    .map_err(|e| anyhow!(e))?;
    #[cfg(target_os = "linux")]
    if window.is_none() {
        saver::run(&cfg, saver::Options { hacks, run_for, audition: false })?;
        return Ok(0);
    }
    window::run(&cfg, window::Options { hacks, run_for, window, shots })?;
    Ok(0)
}

/// Thumbnails this wide, in pixels.
const THUMB_WIDTH: u32 = 384;

/// `layover thumbs`: draws each hack's pictures for the drawer into the
/// cache, skipping ones already drawn from the same shader and canvas. The
/// drawer adds `--first=<id>,<id>` (what it needs soonest) and `--gentle` (a
/// pause after each hack, so the GPU has room for everything else).
fn thumbs_cmd(rest: &[String]) -> Result<i32> {
    use layover_core::thumbs::{Shot, ThumbIndex, size_for};
    use layover_hacks::thumbs;
    let cfg = load_config()?;
    let force = rest.iter().any(|a| a == "--force");
    let ids: Vec<String> = rest.iter().filter(|a| !a.starts_with("--")).cloned().collect();
    let gentle = rest.iter().any(|a| a == "--gentle");
    let mut hacks = layover_hacks::rotation(&ids).map_err(|e| anyhow!(e))?;
    let first: Vec<&str> = rest
        .iter()
        .filter_map(|a| a.strip_prefix("--first="))
        .flat_map(|list| list.split(','))
        .collect();
    // Stable: the rest keep their order.
    hacks.sort_by_key(|h| first.iter().position(|id| *id == h.id).unwrap_or(first.len()));
    let canvas = bar_anchor::wm::monitors()
        .ok()
        .and_then(|m| canvas_from_monitors(&m))
        .unwrap_or([2560.0, 1440.0]);
    let size = size_for(canvas, THUMB_WIDTH);
    let dir = paths::thumbs_dir();
    let mut index = ThumbIndex::load(&dir).unwrap_or_default();
    // Another canvas makes every key stale, but the pictures stay until each
    // is drawn again: the drawer shows the old ones meanwhile.
    index.canvas = canvas;
    index.size = size;
    index.hacks.retain(|id, _| layover_hacks::find(id).is_some());
    index.loop_frames = thumbs::LOOP_FRAMES;
    index.loop_fps = thumbs::LOOP_FPS;
    let todo: Vec<_> = hacks
        .into_iter()
        .filter(|h| force || !index.fresh(&dir, h.id, &thumbs::key(h, canvas, size)))
        .collect();
    if todo.is_empty() {
        println!("every thumbnail is up to date ({})", dir.display());
        return Ok(0);
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let gpu = layover_hacks::gpu::Gpu::headless()?;
    let care = CareSettings::from_config(&cfg.care);
    for (i, hack) in todo.into_iter().enumerate() {
        if gentle && i > 0 {
            std::thread::sleep(Duration::from_millis(400));
        }
        let t = thumbs::render(&gpu, hack, &care, size, canvas)
            .with_context(|| format!("drawing {}", hack.id))?;
        for (shot, data) in
            [(Shot::Early, &t.early), (Shot::Still, &t.still), (Shot::Loop, &t.strip)]
        {
            thumbs::write_png(&ThumbIndex::file(&dir, hack.id, shot), data, size[0])?;
        }
        index.hacks.insert(hack.id.into(), thumbs::key(hack, canvas, size));
        // Saved after each hack, so the drawer fills in as they come.
        index.save(&dir)?;
        println!("{}", hack.id);
    }
    Ok(0)
}

fn wear_cmd(rest: &[String]) -> Result<i32> {
    let cfg = load_config()?;
    let args = WearArgs::parse(rest)?;
    let out = args.out.unwrap_or_else(|| paths::state_dir().join("wear"));
    let hacks = layover_hacks::rotation(&args.ids).map_err(|e| anyhow!(e))?;
    let desk = args
        .desk
        .or_else(|| bar_anchor::wm::monitors().ok().and_then(|m| desk_from_monitors(&m)))
        .unwrap_or_else(wear::Desk::g9);
    std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
    let gpu = layover_hacks::gpu::Gpu::headless()?;
    let care = CareSettings::from_config(&cfg.care);
    let budget = Budget::from_care(&cfg.care);
    let runs = wear::desk_runs(&desk, args.minutes, cfg.power.render_scale);
    let mut failed = 0;
    let mut cache =
        layover_core::wear_cache::WearCache::load(&paths::wear_cache()).unwrap_or_default();
    for hack in hacks {
        let mut reports = Vec::new();
        for r in &runs {
            let report = wear::run(&gpu, hack, &care, &budget, r)?;
            println!("{}", report.summary());
            reports.push(report);
        }
        // The long run comes first: light adding up is what it measures.
        let long = &reports[0];
        let png = out.join(format!("{}.png", hack.id));
        long.write_heat_png(&png, 1024)?;
        let mut f: Vec<String> = Vec::new();
        for line in reports.iter().flat_map(|r| r.failures(&budget)) {
            if !f.contains(&line) {
                f.push(line);
            }
        }
        cache.set(layover_core::wear_cache::WearRow {
            id: hack.id.into(),
            key: wear::key(hack, &cfg.care),
            minutes: args.minutes,
            measured_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or_default(),
            average: reports.iter().map(|r| r.average).fold(0.0, f32::max),
            max_dwell_secs: reports.iter().map(|r| r.max_dwell_secs).max().unwrap_or(0),
            hot_spot: long.hot_spot,
            share: long.share,
            peak: reports.iter().map(|r| r.peak).fold(0.0, f32::max),
            failures: f.clone(),
        });
        // After each hack, so stopping early keeps what was measured.
        cache.save(&paths::wear_cache())?;
        if f.is_empty() {
            println!("  passes · heat map {}", png.display());
        } else {
            failed += 1;
            for line in f {
                println!("  FAILS: {line}");
            }
            println!("  heat map {}", png.display());
        }
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

/// `layover wear`'s arguments.
#[derive(Debug)]
struct WearArgs {
    ids: Vec<String>,
    minutes: u32,
    out: Option<PathBuf>,
    /// The desk to measure instead of this one's.
    desk: Option<wear::Desk>,
}

impl WearArgs {
    fn parse(rest: &[String]) -> Result<WearArgs> {
        let mut args = WearArgs { ids: Vec::new(), minutes: 60, out: None, desk: None };
        let mut it = rest.iter();
        while let Some(a) = it.next() {
            let mut value = |what| it.next().ok_or_else(|| anyhow!("{a} needs {what}"));
            match a.as_str() {
                "--minutes" => {
                    args.minutes = value("a number")?
                        .parse()
                        .ok()
                        .filter(|m| (1..=24 * 60).contains(m))
                        .ok_or_else(|| anyhow!("--minutes needs 1 to 1440"))?;
                }
                "--out" => args.out = Some(PathBuf::from(value("a directory")?)),
                "--canvas" => {
                    let v = value("a size, like 2560x1440")?;
                    let side = |s: &str| s.parse::<u32>().ok().filter(|p| (64..=32768).contains(p));
                    let (w, h) = v
                        .split_once('x')
                        .and_then(|(w, h)| Some((side(w)?, side(h)?)))
                        .ok_or_else(|| anyhow!("--canvas {v}: expected a size, like 2560x1440"))?;
                    args.desk = Some(wear::Desk::single(w as f32, h as f32));
                }
                id if id.starts_with('-') => bail!("layover wear has no {id}"),
                id => args.ids.push(id.to_string()),
            }
        }
        Ok(args)
    }
}

/// The desktop's canvas from compositor monitors: the bounding box of
/// every monitor in logical pixels. None when empty.
fn canvas_from_monitors(monitors: &[bar_anchor::wm::Monitor]) -> Option<[f32; 2]> {
    let mut bounds: Option<[f32; 4]> = None;
    for m in monitors {
        if m.width <= 0.0 || m.height <= 0.0 {
            continue;
        }
        let r = [m.x as f32, m.y as f32, (m.x + m.width) as f32, (m.y + m.height) as f32];
        bounds = Some(match bounds {
            None => r,
            Some(b) => [b[0].min(r[0]), b[1].min(r[1]), b[2].max(r[2]), b[3].max(r[3])],
        });
    }
    let b = bounds?;
    let (w, h) = (b[2] - b[0], b[3] - b[1]);
    (w > 0.0 && h > 0.0).then_some([w, h])
}

/// The desk as compositor monitors describe it: every monitor where it
/// sits on the canvas, in logical pixels.
fn desk_from_monitors(monitors: &[bar_anchor::wm::Monitor]) -> Option<wear::Desk> {
    let canvas = canvas_from_monitors(monitors)?;
    let mut rects: Vec<[f32; 4]> = monitors
        .iter()
        .filter(|m| m.width > 0.0 && m.height > 0.0)
        .map(|m| [m.x as f32, m.y as f32, m.width as f32, m.height as f32])
        .collect();
    let left = rects.iter().map(|r| r[0]).fold(f32::INFINITY, f32::min);
    let top = rects.iter().map(|r| r[1]).fold(f32::INFINITY, f32::min);
    for r in &mut rects {
        (r[0], r[1]) = (r[0] - left, r[1] - top);
    }
    Some(wear::Desk { name: "desk".into(), canvas, outputs: rects })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_refuses_what_it_does_not_take() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(check_args("now", &args(&[])).is_ok());
        assert!(check_args("now", &args(&["please"])).is_err());
        assert!(check_args("toggle", &args(&["--center"])).is_ok());
        assert!(check_args("toggle", &args(&["--centre"])).is_err());
        assert!(check_args("doctor", &args(&["--json"])).is_ok());
        assert!(check_args("status", &args(&["--jsn"])).is_err());
        assert!(check_args("hold", &args(&["-15m"])).is_ok());
        assert!(check_args("hold", &args(&["1h", "2h"])).is_err());
        assert!(check_args("wear", &args(&["starfield", "--minutes", "1"])).is_ok());
    }

    #[test]
    fn brightness_takes_a_percent_auto_or_nothing() {
        let parse = |a: &[&str]| match brightness_request(
            &a.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        ) {
            Ok(Request::Brightness { level, until_morning, auto }) => {
                Some((level, until_morning, auto))
            }
            _ => None,
        };
        assert_eq!(parse(&[]), Some((None, false, false)));
        assert_eq!(parse(&["get"]), Some((None, false, false)));
        assert_eq!(parse(&["auto"]), Some((None, false, true)));
        assert_eq!(parse(&["60"]), Some((Some(60), false, false)));
        assert_eq!(parse(&["100%", "--until-morning"]), Some((Some(100), true, false)));
        for bad in [
            &["9"][..],
            &["101"],
            &["300"],
            &["-20"],
            &["dim"],
            &["--until-morning"],
            &["auto", "--until-morning"],
            &["60", "70"],
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn dark_takes_a_delay_and_nothing_else() {
        let parse =
            |a: &[&str]| dark_delay(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()).ok();
        assert_eq!(parse(&[]), Some(Duration::ZERO));
        assert_eq!(parse(&["--delay", "600ms"]), Some(Duration::from_millis(600)));
        assert_eq!(parse(&["--delay=1s"]), Some(Duration::from_secs(1)));
        assert_eq!(parse(&["--delay", "0"]), Some(Duration::ZERO));
        for bad in [&["--delay"][..], &["600ms"], &["--delay", "600"], &["--delay", "1s", "2s"]] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_tooltip_is_escaped_markup_with_the_state_in_bold() {
        let lamp = Lamp::new("held", "Held by you for 1h more.\nmpv & <friends> keep it on".into());
        let t = markup(lamp).tooltip;
        assert_eq!(t, "<b>Held by you for 1h more.</b>\nmpv &amp; &lt;friends&gt; keep it on");
    }

    #[test]
    fn wear_takes_minutes_a_canvas_and_hacks_and_nothing_else() {
        let parse =
            |a: &[&str]| WearArgs::parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let a = parse(&["starfield", "--minutes", "5", "--canvas", "1440x2560"]).unwrap();
        assert_eq!((a.ids.as_slice(), a.minutes), (["starfield".to_string()].as_slice(), 5));
        assert_eq!(a.desk.unwrap().outputs, [[0.0, 0.0, 1440.0, 2560.0]]);
        let a = parse(&[]).unwrap();
        assert!(a.ids.is_empty() && a.minutes == 60 && a.desk.is_none());
        for bad in [
            ["--minutes", "0"],
            ["--minutes", "soon"],
            ["--canvas", "0x0"],
            ["--canvas", "2560"],
            ["--fast", "1"],
        ] {
            assert!(parse(&bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["--minutes"]).is_err());
    }

    #[test]
    fn the_desk_is_every_monitor_where_it_sits() {
        let mon = |name: &str, x, y, width, height| bar_anchor::wm::Monitor {
            id: None,
            name: name.into(),
            x,
            y,
            width,
            height,
            scale: 1.0,
            reserved: [0.0; 4],
            focused: false,
            active_workspace: None,
            special_workspace: None,
        };
        let monitors =
            [mon("DP-1", 0.0, 0.0, 2560.0, 1440.0), mon("DP-2", -1080.0, 0.0, 1080.0, 1920.0)];
        let d = desk_from_monitors(&monitors).unwrap();
        assert_eq!(d.canvas, [3640.0, 1920.0]);
        assert_eq!(d.outputs, [[1080.0, 0.0, 2560.0, 1440.0], [0.0, 0.0, 1080.0, 1920.0]]);
        assert_eq!(desk_from_monitors(&[]), None);
    }
}
