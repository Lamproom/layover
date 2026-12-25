//! Asking the desk: Hyprland's socket and other programs' output. Portable:
//! where there is no Hyprland (Windows, macOS) every answer is None.

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::mpsc;
#[cfg(unix)]
use std::time::{Duration, Instant};

/// Where Hyprland's request socket is, for a session it runs.
#[cfg(unix)]
pub(crate) fn hyprland_socket() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
    Some(std::path::Path::new(&runtime).join("hypr").join(sig).join(".socket.sock"))
}

/// Ask Hyprland's socket. None when not under Hyprland or it doesn't answer
/// within 2 seconds.
#[cfg(unix)]
pub(crate) fn hyprland_request(req: &str) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut s = UnixStream::connect(hyprland_socket()?).ok()?;
    s.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    s.write_all(req.as_bytes()).ok()?;
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let left = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())?;
        s.set_read_timeout(Some(left)).ok()?;
        match s.read(&mut buf).ok()? {
            0 => return String::from_utf8(out).ok(),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// A program's stdout, or None if it is missing, fails or takes over 3 s.
#[cfg(target_os = "linux")]
pub(crate) fn command_output(prog: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // A descendant can keep stdout open after the program ends, so the
    // reader is waited for no longer than the program.
    let (tx, text) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                let left = deadline.saturating_duration_since(Instant::now());
                return text.recv_timeout(left.max(Duration::from_millis(100))).ok();
            }
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// No Hyprland here.
#[cfg(not(unix))]
pub(crate) fn hyprland_request(_req: &str) -> Option<String> {
    None
}
