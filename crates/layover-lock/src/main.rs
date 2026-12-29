//! `layover-lock`: Layover's lock screen. Uses the shared pure-CPU
//! `layover-ui` renderer so it matches `layover-greeter` identically (minus the
//! pre-login session picker), while keeping zero GPU/Vulkan TCB in-process and
//! failing closed on `ext-session-lock-v1`.

// A panic in the event loop would strand a locked session.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod backdrop_client;
#[cfg(target_os = "linux")]
mod notify;
#[cfg(target_os = "linux")]
mod pam;

use std::io::Write;

const VERSION: &str = concat!("layover-lock ", env!("CARGO_PKG_VERSION"));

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
                    "{VERSION}\nLocks the session until you authenticate. Supports --shot <png> [--state <name>]."
                );
                return;
            }
            "--shot" => {
                #[cfg(target_os = "linux")]
                {
                    std::process::exit(app::shot_cmd(&args[1..]));
                }
                #[cfg(not(target_os = "linux"))]
                {
                    say("--shot runs on Linux only");
                    std::process::exit(1);
                }
            }
            odd => say(&format!("ignoring `{odd}`")),
        }
    }
    std::process::exit(run());
}

#[cfg(target_os = "linux")]
fn run() -> i32 {
    match app::run() {
        Ok(code) => code,
        Err(e) => {
            say(&format!("{e:#}"));
            1
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run() -> i32 {
    say("the lock screen runs on Linux (Wayland) only");
    1
}

/// One line to stderr without panicking if stderr is closed.
fn say(what: &str) {
    let _ = writeln!(std::io::stderr(), "layover-lock: {what}");
}
