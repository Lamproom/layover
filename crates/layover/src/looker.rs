//! Reads what holds the line and whether the session is locked, on a thread
//! of its own: PipeWire, `pactl` fallback, and Hyprland can stall, and the
//! daemon's loop must not wait for them.

use crate::daemon::{Msg, command_output};
use crate::log::log;
use layover_core::config::{AudioHold, Config};
use layover_core::holds::{self, HoldSnapshot, Outage};
use layover_core::paths;
use layover_core::protocol::Reply;
use layover_core::session_lock;
use layover_core::state::Station;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};

/// Why the daemon wants to know.
pub enum Look {
    /// A station was reached.
    Station(Station),
    /// A held station is due another look.
    Retry,
    /// A drawer is open.
    Board,
    /// Only whether the session is locked.
    Lock,
    /// `layover now`, answered once the lock is known.
    Now(Sender<Reply>),
}

impl Look {
    fn wants_holds(&self) -> bool {
        !matches!(self, Look::Lock | Look::Now(_))
    }
}

/// Starts the thread. `generation` goes back with each answer, so one that
/// was asked before input came back can be told from a fresh one.
pub fn start(cfg: &Config, lock: LockPids, tx: Sender<Msg>) -> Sender<(u64, Look)> {
    let (ask, asked) = mpsc::channel::<(u64, Look)>();
    let cfg = cfg.clone();
    let _ = std::thread::Builder::new().name("looker".into()).spawn(move || {
        let mut hyprland = Outage::default();
        let mut sound = Outage::default();
        #[cfg(target_os = "linux")]
        let audio_watcher = (cfg.holds.audio != AudioHold::Off || cfg.holds.mic)
            .then(crate::audio_hold::AudioWatcher::start);
        for (generation, look) in asked {
            let holds = look
                .wants_holds()
                .then(|| read(&cfg, &mut hyprland, &mut sound, audio_watcher.as_ref()));
            let locked = session_locked(&cfg.line.lock_command, &lock);
            if tx.send(Msg::Looked { generation, look, holds, locked }).is_err() {
                return;
            }
        }
    });
    ask
}

fn read(
    cfg: &Config,
    hyprland: &mut Outage,
    sound: &mut Outage,
    audio_watcher: Option<&crate::audio_hold::AudioWatcher>,
) -> HoldSnapshot {
    let mut h = HoldSnapshot::default();
    if cfg.holds.inhibitors && hyprland_here() {
        let read = bar_anchor::hypr::query("j/clients")
            .ok()
            .and_then(|json| holds::inhibiting_classes(&json, &cfg.holds.ignore).ok());
        if hyprland.read(read.is_some()) {
            h.unreadable = Some("Hyprland".into());
        }
        if hyprland.began() {
            log("Hyprland didn't say which windows keep the screen on");
        }
        h.inhibitors = read.unwrap_or_default();
    }
    let wants_audio = cfg.holds.audio != AudioHold::Off;
    if wants_audio || cfg.holds.mic {
        let native = audio_watcher.and_then(|w| w.snapshot());

        if let Some(st) = native {
            sound.read(true);
            h.audio = wants_audio && st.audio_playing;
            h.mic = cfg.holds.mic && st.mic_recording;
        } else if crate::feeds::resolve("pactl").is_some() {
            let list = |what: &str| command_output("pactl", &["-f", "json", "list", what]);
            let audio = if wants_audio {
                list("sink-inputs").and_then(|j| holds::audio_playing(&j).ok())
            } else {
                Some(false)
            };
            // A sound server that just failed to answer would only hang again.
            let mic = match (cfg.holds.mic, audio) {
                (true, Some(_)) => {
                    list("source-outputs").and_then(|j| holds::mic_recording(&j).ok())
                }
                (true, None) => None,
                (false, _) => Some(false),
            };
            if sound.read(audio.is_some() && mic.is_some()) {
                h.unreadable = Some("The sound server".into());
            }
            if sound.began() {
                log("PipeWire was unavailable and pactl didn't say what is playing or recording");
            }
            h.audio = audio.unwrap_or(false);
            h.mic = mic.unwrap_or(false);
        } else {
            if sound.read(false) {
                h.unreadable = Some("The sound server".into());
            }
            if sound.began() {
                log("PipeWire wasn't connected and pactl isn't installed");
            }
        }
    }
    h
}

/// Whether this session runs under Hyprland with its socket in place.
pub fn hyprland_here() -> bool {
    bar_anchor::hypr::socket().is_some()
}

/// The lock programs the daemon knows of, by pid (0: none).
#[derive(Clone, Default)]
pub struct LockPids {
    /// The one this daemon started, while it runs.
    pub started: Arc<AtomicU32>,
    /// The `layover-lock` that said it locked the session.
    pub told: Arc<AtomicU32>,
}

/// Whether the session is locked: first what `layover-lock` says, whoever
/// started it. With another lock command, then the compositor's word when it
/// gives one, else whether that command runs.
pub fn session_locked(lock_command: &[String], lock: &LockPids) -> bool {
    if own_locked(lock) {
        return true;
    }
    if session_lock::is_own(lock_command) {
        return false;
    }
    compositor_locked()
        .unwrap_or_else(|| lock.started.load(Ordering::Relaxed) != 0 || lock_running(lock_command))
}

/// Whether a `layover-lock` has the session locked: one holds the lock file
/// and wrote there that the compositor locked, or told the daemon so and
/// still runs. Never waits.
pub fn own_locked(lock: &LockPids) -> bool {
    let told = lock.told.load(Ordering::Relaxed);
    session_lock::running_holder(&paths::lock_file()).is_some_and(|h| h.locked)
        || (told != 0 && session_lock::is_running(told))
}

/// Whether the compositor says the session is locked, when it can.
pub fn compositor_locked() -> Option<bool> {
    bar_anchor::wm::session_locked().ok()
}

/// Whether the lock program is running, by process name.
fn lock_running(lock_command: &[String]) -> bool {
    let Some(prog) = lock_command.first() else { return false };
    let name = std::path::Path::new(prog).file_name().and_then(|n| n.to_str()).unwrap_or(prog);
    let comm: String = name.chars().take(15).collect();
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim_end() == comm)
    })
}
