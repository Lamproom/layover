//! `layover-greeter`: Lamproom's Wayland login greeter for `greetd`.
//! Uses shared `layover-ui` for exact visual parity with `layover-lock`, adds
//! the pre-login Session & Arch Recovery picker, and drives OLED-safe 32:9
//! backdrops via `layover-hacks` with automatic CPU/black fallback.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod greetd;
#[cfg(target_os = "linux")]
mod idle;
#[cfg(target_os = "linux")]
mod sessions;
#[cfg(target_os = "linux")]
mod users;

use std::io::Write;

const VERSION: &str = concat!("layover-greeter ", env!("CARGO_PKG_VERSION"));

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first() {
        match first.as_str() {
            "-V" | "--version" | "version" => {
                let _ = writeln!(std::io::stdout(), "{VERSION}");
                return;
            }
            "-h" | "--help" | "help" => {
                let _ = writeln!(
                    std::io::stdout(),
                    "{VERSION}\nWayland login greeter for greetd. Options: --mock-greetd <sock>, --shot <png> [--state <name>]."
                );
                return;
            }
            _ => {}
        }
    }
    std::process::exit(run(&args));
}

#[cfg(target_os = "linux")]
fn run(args: &[String]) -> i32 {
    if args.first().map(String::as_str) == Some("--shot") {
        return app::shot_cmd(&args[1..]);
    }
    let mut mock_sock: Option<std::path::PathBuf> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--mock-greetd"
            && let Some(p) = it.next()
        {
            mock_sock = Some(std::path::PathBuf::from(p));
        }
    }
    match app::run(mock_sock) {
        Ok(code) => code,
        Err(e) => {
            say(&format!("{e:#}"));
            1
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run(_args: &[String]) -> i32 {
    say("the greeter runs on Linux (Wayland) only");
    1
}

fn say(what: &str) {
    let _ = writeln!(std::io::stderr(), "layover-greeter: {what}");
}
