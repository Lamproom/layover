//! `layover-lock`: Layover's lock screen. It locks the session through
//! `ext-session-lock-v1`, draws black with a dim clock and a password field
//! on every output, and unlocks once PAM takes the password.
//!
//! Two rules hold everywhere in this crate:
//!
//! - It fails closed. The compositor keeps the session locked when this
//!   program ends without unlocking, and only a password PAM accepted
//!   unlocks (`app::App::unlock`).
//! - It must not fail. A locker that ends while the session is locked leaves
//!   the compositor's fallback screen and nowhere to type, so nothing here
//!   may panic: drawing that goes wrong is drawn simpler, and everything
//!   that can be checked is checked before the session locks.

// A panic in the event loop would strand a locked session.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod draw;
#[cfg(target_os = "linux")]
mod notify;
#[cfg(target_os = "linux")]
mod pam;
#[cfg(target_os = "linux")]
mod prompt;

use std::io::Write;

const VERSION: &str = concat!("layover-lock ", env!("CARGO_PKG_VERSION"));

fn main() {
    // Before anything touches Wayland, PAM or D-Bus.
    let first = std::env::args().nth(1);
    match first.as_deref() {
        Some("-V" | "--version" | "version") => {
            let _ = writeln!(std::io::stdout(), "{VERSION}");
            return;
        }
        Some("-h" | "--help" | "help") => {
            let _ = writeln!(
                std::io::stdout(),
                "{VERSION}\nLocks the session until you type your password. It takes no options."
            );
            return;
        }
        // Locking matters more than an argument it doesn't know.
        Some(odd) => say(&format!("ignoring `{odd}`: it takes no options")),
        None => {}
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

/// One line to stderr, the daemon's log when it started this. `eprintln!`
/// panics when stderr is gone, and this must not.
fn say(what: &str) {
    let _ = writeln!(std::io::stderr(), "layover-lock: {what}");
}
