//! The wait before a dark you asked for (`layover dark --delay`), and when
//! input during it counts.

use std::time::{Duration, Instant};

/// This session is Roadbed's, which supports atomic KMS solid-black OLED
/// blanking (keeping DisplayPort links alive) and per-app idle inhibitors
/// over IPC.
pub fn roadbed_here() -> bool {
    match bar_anchor::compositor_kind() {
        Some(bar_anchor::Compositor::Roadbed) => true,
        Some(_) => false,
        None => bar_anchor::roadbed::socket().is_some(),
    }
}

/// Ask Roadbed to blank or unblank every output via atomic KMS solid-black
/// OLED blanking (zero subprocess spawn, keeping DisplayPort links alive).
pub fn roadbed_power(on: bool) -> anyhow::Result<()> {
    bar_anchor::roadbed::oled_blank(None, !on)
}

/// This session is niri's, which has no output power protocol but can be
/// asked.
pub fn niri_here() -> bool {
    std::env::var_os("NIRI_SOCKET").is_some_and(|s| !s.is_empty())
        && crate::feeds::resolve("niri").is_some()
}

/// Ask niri to turn every monitor off or on. It turns them on by itself with
/// the next input too.
pub fn niri_power(on: bool) -> std::io::Result<()> {
    let act = if on { "power-on-monitors" } else { "power-off-monitors" };
    let cmd = ["niri", "msg", "action", act].map(String::from);
    crate::daemon::spawn_detached(&cmd)
}

/// How long input after the request is the shortcut's own keys being let go,
/// and doesn't cancel the dark.
pub const GRACE: Duration = Duration::from_millis(750);

pub struct Wait {
    at: Instant,
    /// When to start listening for input: past the grace, and only for a
    /// delay longer than it. None once it listens.
    listen_at: Option<Instant>,
    listening: bool,
}

/// What is due now.
#[derive(Debug, PartialEq)]
pub enum Due {
    Nothing,
    /// Listen for the input that cancels the wait.
    Listen,
    /// Darken, and listen for the input that wakes unless that is already
    /// so: listening anew would miss what comes in its first moment.
    Dark {
        listen: bool,
    },
}

impl Wait {
    pub fn new(now: Instant, delay: Duration) -> Wait {
        let listen_at = (delay > GRACE).then(|| now + GRACE);
        Wait { at: now + delay, listen_at, listening: false }
    }

    /// When something is due next.
    pub fn next(&self) -> Instant {
        self.listen_at.unwrap_or(self.at)
    }

    pub fn due(&mut self, now: Instant) -> Due {
        if now >= self.at {
            Due::Dark { listen: !self.listening }
        } else if self.listen_at.is_some_and(|at| now >= at) {
            self.listen_at = None;
            self.listening = true;
            Due::Listen
        } else {
            Due::Nothing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_long_wait_listens_once_the_keys_are_let_go() {
        let t = Instant::now();
        let mut w = Wait::new(t, 2000 * MS);
        assert_eq!(w.next(), t + GRACE);
        assert_eq!(w.due(t + 749 * MS), Due::Nothing);
        assert_eq!(w.due(t + 750 * MS), Due::Listen);
        assert_eq!(w.next(), t + 2000 * MS);
        assert_eq!(w.due(t + 1999 * MS), Due::Nothing);
        assert_eq!(w.due(t + 2000 * MS), Due::Dark { listen: false });
    }

    #[test]
    fn a_short_wait_listens_as_it_darkens() {
        let t = Instant::now();
        for delay in [0, 600, 750] {
            let mut w = Wait::new(t, delay * MS);
            assert_eq!(w.next(), t + delay * MS);
            assert_eq!(w.due(t + delay * MS), Due::Dark { listen: true });
        }
        let mut late = Wait::new(t, 800 * MS);
        assert_eq!(late.due(t + 900 * MS), Due::Dark { listen: true }, "it never got to listen");
    }
}
