//! Runs the lock command and watches how it goes. `layover-lock` says on a
//! pipe when the compositor has locked the session. Any other lock counts as
//! up once the compositor says the session is locked, or, where it can't
//! say, once the program has stayed up for a moment. One that exits early,
//! or crashes later, is reported as a failure.

use crate::daemon::Msg;
use crate::log::log;
use crate::looker::compositor_locked;
use anyhow::{Context, Result, bail};
use layover_core::paths;
use layover_core::session_lock::{self, Said, read_status};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(100);
/// A lock program that has run this long is up, where the compositor can't
/// say whether the session is locked.
const UP_AFTER: Duration = Duration::from_secs(2);
/// Where the compositor can say: how long the program gets to lock.
const LOCKS_WITHIN: Duration = Duration::from_secs(10);
/// How long a command that only asks for the lock (and exits 0) gets.
const ASKED_WITHIN: Duration = Duration::from_secs(3);
/// How long `layover-lock` gets to say it locked.
const READY_WITHIN: Duration = Duration::from_secs(5);

/// How one look at a starting lock reads.
#[derive(Debug, PartialEq)]
enum Verdict {
    Wait,
    Up,
    Failed(String),
}

/// What to make of a lock `age` after it was started: whether its program
/// has exited (and well), and what the compositor says.
fn verdict(
    prog: &str,
    age: Duration,
    exited: Option<(bool, String)>,
    compositor: Option<bool>,
) -> Verdict {
    match (exited, compositor) {
        (_, Some(true)) => Verdict::Up,
        (Some((false, how)), _) => Verdict::Failed(format!("`{prog}` ended with {how}")),
        // It exited well and nothing can say more: it asked something else.
        (Some((true, _)), None) => Verdict::Up,
        (Some((true, _)), Some(false)) if age < ASKED_WITHIN => Verdict::Wait,
        (Some((true, _)), Some(false)) => {
            Verdict::Failed(format!("`{prog}` ended and the session is not locked"))
        }
        (None, None) if age >= UP_AFTER => Verdict::Up,
        (None, Some(false)) if age >= LOCKS_WITHIN => {
            Verdict::Failed(format!("`{prog}` is running but the session is not locked"))
        }
        (None, _) => Verdict::Wait,
    }
}

/// How long a lock that is on its way out gets before a new one is given up.
const LEAVES_WITHIN: Duration = Duration::from_secs(2);

/// Starts the lock. While the one started before still runs, wait a moment
/// for it to leave: a session unlocked and locked again at once would
/// otherwise wait forever for a lock nobody started. No death signal (a lock must outlive the daemon) and
/// its own session.
pub fn start(cmd: &[String], pid: &Arc<AtomicU32>, tx: &Sender<Msg>) {
    let Some((prog, args)) = cmd.split_first() else { return };
    if pid.load(Ordering::Relaxed) != 0 {
        static WAITING: AtomicBool = AtomicBool::new(false);
        if WAITING.swap(true, Ordering::Relaxed) {
            return;
        }
        log("the last lock is still running; waiting for it to end");
        let (cmd, pid, tx) = (cmd.to_vec(), pid.clone(), tx.clone());
        std::thread::spawn(move || {
            let by = Instant::now() + LEAVES_WITHIN;
            while pid.load(Ordering::Relaxed) != 0 && Instant::now() < by {
                std::thread::sleep(POLL);
            }
            WAITING.store(false, Ordering::Relaxed);
            if pid.load(Ordering::Relaxed) == 0 {
                start(&cmd, &pid, &tx);
            } else if session_locked() {
                let _ = tx.send(Msg::LockUp);
            } else {
                let why = format!("the last `{}` is still running", cmd[0]);
                let _ = tx.send(Msg::LockFailed(why));
            }
        });
        return;
    }
    match spawn(prog, args, session_lock::is_own(cmd)) {
        Ok((child, ready)) => {
            pid.store(child.id(), Ordering::Relaxed);
            let (prog, pid, tx) = (prog.clone(), pid.clone(), tx.clone());
            std::thread::spawn(move || match ready {
                Some(ready) => watch_own(child, ready, &pid, &tx),
                None => watch(&prog, child, &pid, &tx),
            });
        }
        Err(e) => {
            let _ = tx.send(Msg::LockFailed(format!("`{prog}` can't run: {e}")));
        }
    }
}

/// Whether a `layover-lock` or the compositor says the session is locked.
fn session_locked() -> bool {
    session_lock::running_holder(&paths::lock_file()).is_some_and(|h| h.locked)
        || compositor_locked() == Some(true)
}

/// Runs the lock with no daemon to watch it, for `layover lock`. Returns
/// once `layover-lock` says the session is locked; another locker is only
/// started.
pub fn lock_now(cmd: &[String]) -> Result<()> {
    let Some((prog, args)) = cmd.split_first() else { bail!("line.lock_command is empty") };
    let (mut child, ready) = spawn(prog, args, session_lock::is_own(cmd))
        .with_context(|| format!("`{prog}` can't run"))?;
    let Some(mut ready) = ready else { return Ok(()) };
    match ready.wait(Some(READY_WITHIN)) {
        Ready::Locked => Ok(()),
        Ready::Late => bail!("`{prog}` is running but the session is not locked"),
        Ready::Gone => {
            gave_way(child.wait()).map_err(|why| anyhow::anyhow!("the lock failed: {why}"))
        }
    }
}

/// Where the lock program is: `layover-lock` from next to this binary when
/// it is there, so both are the same build, else as any command is found.
pub fn find(prog: &str) -> Option<PathBuf> {
    let beside = || {
        let p = std::env::current_exe().ok()?.with_file_name(prog);
        p.is_file().then_some(p)
    };
    if prog == session_lock::PROGRAM
        && let Some(p) = beside()
    {
        return Some(p);
    }
    crate::feeds::resolve(prog)
}

/// Starts the lock program in a session of its own, with no death signal: a
/// lock must outlive the daemon. With `own` it gets the readiness pipe.
fn spawn(prog: &str, args: &[String], own: bool) -> std::io::Result<(Child, Option<Readiness>)> {
    let mut c = Command::new(find(prog).unwrap_or_else(|| prog.into()));
    let (out, err) = crate::log::child_output();
    c.args(args).stdin(Stdio::null()).stdout(out).stderr(err);
    let pipe = if own { Some(pipe()?) } else { None };
    let say = pipe.as_ref().map(|(_, w)| w.as_raw_fd());
    match say {
        Some(fd) => c.env(session_lock::STATUS_FD, fd.to_string()),
        None => c.env_remove(session_lock::STATUS_FD),
    };
    // SAFETY: setsid and fcntl only, both safe between fork and exec. The
    // write end stays open in the parent until spawn returns.
    unsafe {
        c.pre_exec(move || {
            libc::setsid();
            // Only this child keeps the write end across exec.
            if let Some(fd) = say
                && libc::fcntl(fd, libc::F_SETFD, 0) < 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = c.spawn()?;
    // Our copy of the write end closes here, so the pipe ends with the child.
    Ok((child, pipe.map(|(r, _w)| Readiness { pipe: r.into(), heard: Vec::new() })))
}

/// A pipe no other child inherits: the read end, then the write end.
fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: pipe2 writes two descriptors into our own array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both are new descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// The read end of the readiness pipe, and what came through it.
struct Readiness {
    pipe: File,
    heard: Vec<u8>,
}

#[derive(Debug, PartialEq)]
enum Ready {
    Locked,
    /// It closed the pipe (it ended) without locking.
    Gone,
    /// Time ran out and it still runs.
    Late,
}

impl Readiness {
    /// Wait for the locker's word, `within` this long or until it ends.
    fn wait(&mut self, within: Option<Duration>) -> Ready {
        let by = within.map(|w| Instant::now() + w);
        loop {
            match read_status(&self.heard) {
                Said::Locked => return Ready::Locked,
                Said::Unknown => return Ready::Gone,
                Said::Nothing => {}
            }
            let left = match by {
                Some(by) => by.saturating_duration_since(Instant::now()).as_millis() as i32,
                None => -1,
            };
            let mut p =
                libc::pollfd { fd: self.pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd, ours, for the length of the call.
            match unsafe { libc::poll(&mut p, 1, left) } {
                0 => return Ready::Late,
                n if n < 0 => {
                    if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                        return Ready::Gone;
                    }
                }
                _ => {
                    let mut buf = [0; 64];
                    match self.pipe.read(&mut buf) {
                        Ok(0) => return Ready::Gone,
                        Ok(n) => self.heard.extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => return Ready::Gone,
                    }
                }
            }
        }
    }
}

/// `layover-lock` ended without locking. Fine when another lock already has
/// the session, which is why it gives way; else why it failed.
fn gave_way(status: std::io::Result<ExitStatus>) -> Result<(), String> {
    let prog = session_lock::PROGRAM;
    // One that crashed says nothing about who has the lock: the session may
    // be locked with nothing on it, and needs another.
    let crashed = !status.as_ref().is_ok_and(|s| matches!(s.code(), Some(0 | 1)));
    let (well, how) = status.map(ended).unwrap_or_else(|e| (false, e.to_string()));
    let by = Instant::now() + READY_WITHIN;
    while well && Instant::now() < by {
        match session_lock::running_holder(&paths::lock_file()) {
            Some(h) if h.locked => return Ok(()),
            // The other one is still asking the compositor.
            Some(_) => std::thread::sleep(POLL),
            None => break,
        }
    }
    if !crashed && compositor_locked() == Some(true) {
        return Ok(());
    }
    Err(if well {
        format!("`{prog}` ended and the session is not locked")
    } else {
        format!("`{prog}` ended with {how}")
    })
}

fn watch_own(mut child: Child, mut ready: Readiness, pid: &AtomicU32, tx: &Sender<Msg>) {
    let prog = session_lock::PROGRAM;
    let mut heard = ready.wait(Some(READY_WITHIN));
    if heard == Ready::Late {
        // It may lock yet: say so once and keep listening.
        let why = format!("`{prog}` is running but the session is not locked");
        let _ = tx.send(Msg::LockFailed(why));
        heard = ready.wait(None);
    }
    drop(ready);
    if heard == Ready::Locked {
        let _ = tx.send(Msg::LockUp);
    }
    let status = child.wait();
    pid.store(0, Ordering::Relaxed);
    let _ = tx.send(match heard {
        Ready::Locked => match status.map(ended).unwrap_or_else(|e| (false, e.to_string())) {
            // It exits 0 only once the password was right.
            (true, _) => Msg::Unlocked,
            (false, how) => {
                // The compositor may have ended the lock itself.
                std::thread::sleep(Duration::from_millis(300));
                match compositor_locked() {
                    Some(false) => Msg::Unlocked,
                    _ => Msg::LockFailed(format!("`{prog}` ended with {how}")),
                }
            }
        },
        _ => match gave_way(status) {
            Ok(()) => Msg::LockUp,
            Err(why) => Msg::LockFailed(why),
        },
    });
}

fn watch(prog: &str, mut child: Child, pid: &AtomicU32, tx: &Sender<Msg>) {
    let started = Instant::now();
    let mut exited: Option<(bool, String)> = None;
    let mut told = false;
    loop {
        if exited.is_none()
            && let Ok(Some(status)) = child.try_wait()
        {
            pid.store(0, Ordering::Relaxed);
            exited = Some(ended(status));
        }
        match verdict(prog, started.elapsed(), exited.clone(), compositor_locked()) {
            Verdict::Up => break,
            Verdict::Failed(why) => {
                // A program that still runs may lock yet: keep watching it,
                // and say so once.
                if !told {
                    told = true;
                    let _ = tx.send(Msg::LockFailed(why));
                }
                if exited.is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            Verdict::Wait => {}
        }
        std::thread::sleep(POLL);
    }
    let _ = tx.send(Msg::LockUp);
    if exited.is_some() {
        return;
    }
    let status = child.wait();
    pid.store(0, Ordering::Relaxed);
    let (well, how) = status.map(ended).unwrap_or_else(|e| (false, e.to_string()));
    // The compositor lets go of the lock a moment after its client ends.
    std::thread::sleep(Duration::from_millis(300));
    let _ = tx.send(match (well, compositor_locked()) {
        (_, Some(false)) | (true, None) => Msg::Unlocked,
        (true, Some(true)) => return,
        (false, _) => Msg::LockFailed(format!("`{prog}` ended with {how}")),
    });
}

fn ended(s: ExitStatus) -> (bool, String) {
    (s.success(), s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn at(secs: u32, exited: Option<bool>, compositor: Option<bool>) -> Verdict {
        verdict("lk", S * secs, exited.map(|ok| (ok, "exit status: 1".into())), compositor)
    }

    #[test]
    fn the_compositor_has_the_last_word() {
        assert_eq!(at(0, None, Some(true)), Verdict::Up);
        // Another lock already holds the session, so this one gave up.
        assert_eq!(at(0, Some(false), Some(true)), Verdict::Up);
        assert_eq!(at(5, None, Some(false)), Verdict::Wait);
        assert!(matches!(at(10, None, Some(false)), Verdict::Failed(_)));
    }

    #[test]
    fn an_early_exit_is_a_failure() {
        assert!(matches!(at(0, Some(false), Some(false)), Verdict::Failed(_)));
        assert!(matches!(at(0, Some(false), None), Verdict::Failed(_)));
        // `loginctl lock-session` exits 0 and something else locks.
        assert_eq!(at(1, Some(true), Some(false)), Verdict::Wait);
        assert!(matches!(at(3, Some(true), Some(false)), Verdict::Failed(_)));
        assert_eq!(at(0, Some(true), None), Verdict::Up);
    }

    #[test]
    fn without_a_compositors_word_staying_up_counts() {
        assert_eq!(at(1, None, None), Verdict::Wait);
        assert_eq!(at(2, None, None), Verdict::Up);
    }

    /// Scripts write to the pipe by its path: dash takes `>&` with one digit
    /// only, and the descriptor may well have two.
    fn sh(script: &str) -> (Child, Readiness) {
        let (child, ready) = spawn("sh", &["-c".into(), script.into()], true).unwrap();
        (child, ready.unwrap())
    }

    #[test]
    fn the_locker_says_when_it_locked() {
        let (mut c, mut r) =
            sh("printf 'locked\\n' >/proc/self/fd/$LAYOVER_LOCK_STATUS_FD; exec sleep 30");
        assert_eq!(r.wait(Some(READY_WITHIN)), Ready::Locked);
        let _ = c.kill();
        let _ = c.wait();
    }

    #[test]
    fn a_locker_that_ends_first_is_heard_at_once() {
        let started = Instant::now();
        let (mut c, mut r) = sh("exit 3");
        assert_eq!(r.wait(None), Ready::Gone, "our copy of the write end is closed");
        assert!(!c.wait().unwrap().success());
        let (mut c, mut r) = sh("printf lock >/proc/self/fd/$LAYOVER_LOCK_STATUS_FD");
        assert_eq!(r.wait(None), Ready::Gone, "half a word is not locked");
        let _ = c.wait();
        assert!(started.elapsed() < READY_WITHIN);
    }

    #[test]
    fn a_locker_that_says_nothing_is_late() {
        let (mut c, mut r) = sh("exec sleep 30");
        assert_eq!(r.wait(Some(Duration::from_millis(50))), Ready::Late);
        let _ = c.kill();
        assert_eq!(r.wait(None), Ready::Gone, "and heard when it ends");
        let _ = c.wait();
    }

    #[test]
    fn a_command_that_is_not_there_is_reported() {
        let (tx, rx) = std::sync::mpsc::channel();
        start(&["/nonexistent/lock".into()], &Arc::new(AtomicU32::new(0)), &tx);
        assert!(matches!(rx.recv().unwrap(), Msg::LockFailed(w) if w.contains("can't run")));
    }
}
