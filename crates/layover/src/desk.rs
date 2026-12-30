//! Running external commands (`pactl`, `ddcutil`) with a timeout.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How a program that ended went.
pub(crate) struct Ran {
    pub ok: bool,
    pub out: String,
    pub err: String,
}

impl Ran {
    /// The last thing it said, for a log line.
    pub fn said(&self) -> String {
        let last = |s: &str| s.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string);
        last(&self.err).or_else(|| last(&self.out)).unwrap_or_else(|| "it said nothing".into())
    }
}

/// Runs a program to its end, for at most `limit`.
pub(crate) fn run(prog: &str, args: &[&str], limit: Duration) -> Result<Ran, String> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{prog}: {e}"))?;
    // A descendant can keep the pipes open after the program ends, so the
    // readers are waited for no longer than the program.
    fn read(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
        let (tx, text) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut bytes);
            }
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        text
    }
    let (out, err) = (read(child.stdout.take()), read(child.stderr.take()));
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = |from: mpsc::Receiver<String>| {
                    let left = deadline.saturating_duration_since(Instant::now());
                    from.recv_timeout(left.max(Duration::from_millis(100))).ok()
                };
                let out = text(out).ok_or_else(|| format!("{prog} kept its output open"))?;
                return Ok(Ran { ok: status.success(), out, err: text(err).unwrap_or_default() });
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{prog} took over {} s", limit.as_secs()));
            }
        }
    }
}

/// A program's stdout, or None if it is missing, fails or takes over 3 s.
pub(crate) fn command_output(prog: &str, args: &[&str]) -> Option<String> {
    run(prog, args, Duration::from_secs(3)).ok().filter(|r| r.ok).map(|r| r.out)
}
