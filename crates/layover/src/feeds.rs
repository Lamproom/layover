//! Feeds: reads the desk's other tools either from Gantry's single
//! `subscribe_lamps` socket stream (zero extra child processes) or, as a
//! fallback when Gantry is absent or lacks `subscribe_lamps`, by spawning
//! each tool's `bar` command lazily (idle holds while idle, board/other
//! feeds only while `layover saver` runs). Readings are deduplicated before
//! reaching the daemon loop.

use crate::daemon::Msg;
use crate::log::log;
use layover_core::config::Feeds;
use layover_core::feeds::{
    self, Feed, FeedNeed, GantryLine, ReadingDedup, feed_need, parse_gantry_line, parse_lamp,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How often a fallback feed that has never printed a lamp is started.
const TRIES: u32 = 6;

/// How long to wait for the initial handshake line from Gantry.
const GANTRY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a stopped fallback feed gets after `SIGTERM` before `SIGKILL`.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Manages either Gantry lamp subscription or fallback `<app> bar` children.
pub struct Manager {
    cfg: Feeds,
    tx: Sender<Msg>,
    saver_active: bool,
    fallback_active: bool,
    logged_fallback: bool,
    children: BTreeMap<Feed, ChildFeed>,
    gave_up: BTreeMap<Feed, Arc<AtomicBool>>,
}

impl Manager {
    /// Start reading feeds. When a Gantry runtime directory is configured,
    /// try `subscribe_lamps` first before spawning any fallback children.
    pub fn start(cfg: &Feeds, tx: &Sender<Msg>) -> Manager {
        let mut mgr = Manager {
            cfg: cfg.clone(),
            tx: tx.clone(),
            saver_active: false,
            fallback_active: false,
            logged_fallback: false,
            children: BTreeMap::new(),
            gave_up: BTreeMap::new(),
        };
        if gantry_socket().is_some() {
            let gtx = tx.clone();
            let _ = std::thread::Builder::new().name("feeds-gantry".into()).spawn(move || {
                run_gantry(gtx);
            });
        } else {
            log("feeds: no gantry socket configured; using fallback bar commands");
            mgr.set_fallback(true);
        }
        mgr
    }

    /// Go by other `[feeds]`: fallback children start over with them.
    pub fn set_config(&mut self, cfg: &Feeds) {
        for (feed, child) in std::mem::take(&mut self.children) {
            child.stop();
            let _ = self.tx.send(Msg::Feed(feed, None, false));
        }
        self.gave_up.clear();
        self.logged_fallback = false;
        self.cfg = cfg.clone();
        self.reconcile();
    }

    /// Whether Gantry's `subscribe_lamps` stream is the active feed source.
    pub fn is_gantry(&self) -> bool {
        !self.fallback_active
    }

    /// Enable or disable fallback `<app> bar` child processes.
    pub fn set_fallback(&mut self, active: bool) {
        if self.fallback_active == active {
            return;
        }
        self.fallback_active = active;
        if active {
            self.logged_fallback = false;
        } else {
            self.gave_up.clear();
        }
        self.reconcile();
    }

    /// Notify whether `layover saver` is running (controls `SaverOnly` fallback feeds).
    pub fn set_saver_active(&mut self, active: bool) {
        if self.saver_active == active {
            return;
        }
        self.saver_active = active;
        self.reconcile();
    }

    fn reconcile(&mut self) {
        if !self.fallback_active {
            let children = std::mem::take(&mut self.children);
            for (_, child) in children {
                child.stop();
            }
            return;
        }
        if !self.logged_fallback {
            self.logged_fallback = true;
            let mut idle = Vec::new();
            let mut saver = Vec::new();
            let mut missing = Vec::new();
            for feed in Feed::ALL {
                let need = feed_need(feed, &self.cfg);
                if need == FeedNeed::Off {
                    continue;
                }
                let Some((prog, _)) = self.cfg.command(feed).split_first() else { continue };
                if resolve(prog).is_none() {
                    missing.push(feed.key());
                } else if need == FeedNeed::Always {
                    idle.push(feed.key());
                } else {
                    saver.push(feed.key());
                }
            }
            let mut line = format!(
                "feeds: fallback reading {} idle",
                if idle.is_empty() { "none".into() } else { idle.join(", ") }
            );
            if !saver.is_empty() {
                line.push_str(&format!("; saver-only: {}", saver.join(", ")));
            }
            if !missing.is_empty() {
                line.push_str(&format!(" (not installed: {})", missing.join(", ")));
            }
            log(&line);
        }

        let wanted: BTreeSet<Feed> = Feed::ALL
            .into_iter()
            .filter(|&feed| match feed_need(feed, &self.cfg) {
                FeedNeed::Off => false,
                FeedNeed::Always => true,
                FeedNeed::SaverOnly => self.saver_active,
            })
            .collect();

        let to_stop: Vec<Feed> =
            self.children.keys().copied().filter(|f| !wanted.contains(f)).collect();
        for feed in to_stop {
            if let Some(child) = self.children.remove(&feed) {
                child.stop();
                let _ = self.tx.send(Msg::Feed(feed, None, false));
            }
        }

        for feed in wanted {
            if self.children.contains_key(&feed) {
                continue;
            }
            if self.gave_up.get(&feed).is_some_and(|f| f.load(Ordering::Acquire)) {
                continue;
            }
            let Some((prog, args)) = self.cfg.command(feed).split_first() else { continue };
            let Some(path) = resolve(prog) else { continue };
            let gave_up = Arc::new(AtomicBool::new(false));
            self.gave_up.insert(feed, gave_up.clone());
            let child = spawn_feed(feed, path, args.to_vec(), self.tx.clone(), gave_up);
            self.children.insert(feed, child);
        }
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        let children = std::mem::take(&mut self.children);
        for (_, child) in children {
            child.stop();
        }
    }
}

fn gantry_socket() -> Option<PathBuf> {
    let dir = std::env::var_os("GANTRY_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(|d| PathBuf::from(d).join("gantry"))
    })?;
    Some(dir.join("gantry.sock"))
}

enum GantryAttempt {
    /// Handshake succeeded and then the stream ended (e.g. `gantry-bar` restart).
    Dropped,
    /// Socket missing, refused, timed out, or `subscribe_lamps` unsupported.
    Unavailable,
    /// Daemon channel closed.
    Exit,
}

fn run_gantry(tx: Sender<Msg>) {
    let mut in_gantry = false;
    let mut told_fallback = false;
    let mut quick_retries = 0u32;
    let mut fallback_backoff = 5u64;

    loop {
        let result = match gantry_socket() {
            Some(path) => run_gantry_once(&path, &tx),
            None => GantryAttempt::Unavailable,
        };
        match result {
            GantryAttempt::Exit => return,
            GantryAttempt::Dropped => {
                in_gantry = true;
                told_fallback = false;
                quick_retries = 1;
                fallback_backoff = 5;
                log("feeds: gantry stream ended; retrying in 1s");
                std::thread::sleep(Duration::from_secs(1));
            }
            GantryAttempt::Unavailable => {
                if in_gantry && quick_retries < 2 {
                    quick_retries += 1;
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                if in_gantry || !told_fallback {
                    in_gantry = false;
                    told_fallback = true;
                    if tx.send(Msg::GantryMode(false)).is_err() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_secs(fallback_backoff));
                fallback_backoff = (fallback_backoff * 2).min(60);
            }
        }
    }
}

fn run_gantry_once(path: &Path, tx: &Sender<Msg>) -> GantryAttempt {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return GantryAttempt::Unavailable;
    };
    let _ = stream.set_read_timeout(Some(GANTRY_HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(GANTRY_HANDSHAKE_TIMEOUT));
    if stream.write_all(b"{\"cmd\":\"subscribe_lamps\"}\n").and_then(|()| stream.flush()).is_err() {
        return GantryAttempt::Unavailable;
    }

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => return GantryAttempt::Unavailable,
        Ok(_) => {}
    }

    let first = parse_gantry_line(&line);
    match first {
        GantryLine::Ok | GantryLine::Ignored | GantryLine::Lamp(..) => {}
        GantryLine::Error | GantryLine::Invalid => return GantryAttempt::Unavailable,
    }

    let _ = reader.get_ref().set_read_timeout(None);
    log("feeds: subscribed to gantry lamps");
    if tx.send(Msg::GantryMode(true)).is_err() {
        return GantryAttempt::Exit;
    }

    let mut dedup = ReadingDedup::new();
    if let GantryLine::Lamp(feed, lamp) = first {
        let reading = feeds::read(feed, &lamp);
        if let Some(reading) = dedup.update(feed, reading)
            && tx.send(Msg::Feed(feed, Some(reading), true)).is_err()
        {
            return GantryAttempt::Exit;
        }
    }

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return GantryAttempt::Dropped,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            continue;
        }
        match parse_gantry_line(&line) {
            GantryLine::Lamp(feed, lamp) => {
                let reading = feeds::read(feed, &lamp);
                if let Some(reading) = dedup.update(feed, reading)
                    && tx.send(Msg::Feed(feed, Some(reading), true)).is_err()
                {
                    return GantryAttempt::Exit;
                }
            }
            GantryLine::Error => return GantryAttempt::Dropped,
            GantryLine::Ok | GantryLine::Ignored | GantryLine::Invalid => {}
        }
    }
}

fn executable(p: &Path) -> bool {
    p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// A program by path (`~/` allowed) or by name on `PATH`, then the places a
/// user service's `PATH` often lacks.
pub(crate) fn resolve(prog: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if let Some(rest) = prog.strip_prefix("~/") {
        let p = home.join(rest);
        return executable(&p).then_some(p);
    }
    if prog.contains('/') {
        let p = PathBuf::from(prog);
        return executable(&p).then_some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([home.join(".local/bin"), "/usr/local/bin".into(), "/usr/bin".into()])
        .map(|d| d.join(prog))
        .find(|p| executable(p))
}

struct ChildState {
    child: Option<Child>,
    term_sent: bool,
    epoch: u64,
}

struct ChildFeed {
    stop: Arc<AtomicBool>,
    state: Arc<(Mutex<ChildState>, Condvar)>,
    wake: Arc<(Mutex<bool>, Condvar)>,
}

impl ChildFeed {
    fn stop(self) {
        self.stop_with_grace(STOP_GRACE);
    }

    fn stop_with_grace(self, grace: Duration) {
        {
            let (lock, cv) = &*self.wake;
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            self.stop.store(true, Ordering::SeqCst);
            cv.notify_all();
        }
        let target_gen = {
            let mut st = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(child) = st.child.as_mut() {
                // SAFETY: child lives in its own process group (process_group(0))
                // and has not been waited on while `self.state` holds it.
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGTERM);
                }
                st.term_sent = true;
                Some(st.epoch)
            } else {
                None
            }
        };
        if let Some(epoch) = target_gen {
            let state = self.state;
            let _ = std::thread::Builder::new().name("feed-stop".into()).spawn(move || {
                let (lock, cv) = &*state;
                let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                let (mut st, _) = cv
                    .wait_timeout_while(guard, grace, |s| s.epoch == epoch && s.child.is_some())
                    .unwrap_or_else(|e| e.into_inner());
                if st.epoch == epoch
                    && let Some(child) = st.child.as_mut()
                {
                    // SAFETY: same unreaped process group leader guarded by `state`.
                    unsafe {
                        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                    }
                }
            });
        }
    }
}

fn kill_group_sigkill(child: &Child) {
    // SAFETY: child was spawned with process_group(0) and has not been reaped yet.
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
}

fn reap_after_sigterm(child: &mut Child, grace: Duration) {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    kill_group_sigkill(child);
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                std::thread::sleep(Duration::from_millis(25).min(deadline - now));
            }
            Err(_) => {
                kill_group_sigkill(child);
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

fn send_unless_stopped(
    stop: &AtomicBool,
    wake: &(Mutex<bool>, Condvar),
    tx: &Sender<Msg>,
    msg: Msg,
) -> bool {
    let (lock, _) = wake;
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if stop.load(Ordering::SeqCst) {
        return false;
    }
    if tx.send(msg).is_err() {
        stop.store(true, Ordering::SeqCst);
        return false;
    }
    true
}

fn sleep_unless_stopped(dur: Duration, stop: &AtomicBool, wake: &(Mutex<bool>, Condvar)) -> bool {
    let (lock, cv) = wake;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if stop.load(Ordering::SeqCst) {
        return true;
    }
    let _ = cv
        .wait_timeout_while(guard, dur, |_| !stop.load(Ordering::SeqCst))
        .unwrap_or_else(|e| e.into_inner());
    stop.load(Ordering::SeqCst)
}

fn spawn_feed(
    feed: Feed,
    path: PathBuf,
    args: Vec<String>,
    tx: Sender<Msg>,
    gave_up: Arc<AtomicBool>,
) -> ChildFeed {
    let stop = Arc::new(AtomicBool::new(false));
    let state = Arc::new((
        Mutex::new(ChildState { child: None, term_sent: false, epoch: 0 }),
        Condvar::new(),
    ));
    let wake = Arc::new((Mutex::new(false), Condvar::new()));

    let stop_t = stop.clone();
    let state_t = state.clone();
    let wake_t = wake.clone();
    let name = format!("feed-{}", feed.key());

    let _ = std::thread::Builder::new().name(name).spawn(move || {
        let mut backoff = 2u64;
        // Names like `yard` and `rh` are other programs on other desks: one
        // that has never printed a lamp is given up on.
        let mut lit = false;
        let mut tries = 0;
        let mut dedup = ReadingDedup::new();

        loop {
            if stop_t.load(Ordering::SeqCst) {
                break;
            }
            let started = Instant::now();
            let mut cmd = Command::new(&path);
            cmd.args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .process_group(0);
            // SAFETY: prctl only; the feed dies with the thread/daemon.
            unsafe {
                cmd.pre_exec(|| {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }

            let stdout = {
                let mut st = state_t.0.lock().unwrap_or_else(|e| e.into_inner());
                if stop_t.load(Ordering::SeqCst) {
                    break;
                }
                match cmd.spawn() {
                    Ok(mut child) => {
                        let out = child.stdout.take();
                        st.epoch = st.epoch.wrapping_add(1);
                        st.child = Some(child);
                        st.term_sent = false;
                        out
                    }
                    Err(e) => {
                        log(&format!("feed {}: can't run {}: {e}", feed.key(), path.display()));
                        None
                    }
                }
            };

            if let Some(out) = stdout {
                for line in BufReader::new(out).lines() {
                    if stop_t.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(line) = line else { break };
                    let Some(lamp) = parse_lamp(&line) else { continue };
                    lit = true;
                    let reading = feeds::read(feed, &lamp);
                    if let Some(reading) = dedup.update(feed, reading)
                        && !send_unless_stopped(
                            &stop_t,
                            &wake_t,
                            &tx,
                            Msg::Feed(feed, Some(reading), false),
                        )
                    {
                        break;
                    }
                }
            }

            // Always reap the child before looping or returning. If stop() sent
            // SIGTERM, give it STOP_GRACE before escalating to SIGKILL; on EOF
            // or receiver disconnect, kill and reap immediately.
            let (child, term_sent) = {
                let mut st = state_t.0.lock().unwrap_or_else(|e| e.into_inner());
                let child = st.child.take();
                let term_sent = std::mem::take(&mut st.term_sent);
                state_t.1.notify_all();
                (child, term_sent)
            };
            if let Some(mut child) = child {
                if term_sent {
                    reap_after_sigterm(&mut child, STOP_GRACE);
                } else {
                    kill_group_sigkill(&child);
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }

            if stop_t.load(Ordering::SeqCst) {
                break;
            }
            if dedup.clear(feed)
                && !send_unless_stopped(&stop_t, &wake_t, &tx, Msg::Feed(feed, None, false))
            {
                break;
            }
            tries += 1;
            if !lit && tries >= TRIES {
                log(&format!(
                    "feed {}: {} has printed no lamp; not starting it again",
                    feed.key(),
                    path.display()
                ));
                gave_up.store(true, Ordering::Release);
                break;
            }
            if started.elapsed() > Duration::from_secs(60) {
                backoff = 2;
            }
            log(&format!("feed {} ended; starting it again in {backoff}s", feed.key()));
            if sleep_unless_stopped(Duration::from_secs(backoff), &stop_t, &wake_t) {
                break;
            }
            backoff = (backoff * 2).min(60);
        }
    });

    ChildFeed { stop, state, wake }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reap_after_sigterm_escalates_to_sigkill() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "trap '' TERM; read -r _"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // SAFETY: signal our own test child.
        unsafe {
            libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
        }
        let started = Instant::now();
        reap_after_sigterm(&mut child, Duration::from_millis(150));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(matches!(child.try_wait(), Ok(Some(_))));
    }

    #[test]
    fn child_feed_stop_escalates_even_with_open_stdout_pipe() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let gave_up = Arc::new(AtomicBool::new(false));
        let feed = spawn_feed(
            Feed::Waybill,
            PathBuf::from("/bin/sh"),
            vec!["-c".into(), "trap '' TERM; sleep 60".into()],
            tx,
            gave_up,
        );
        // Wait until the child is actually spawned into `state`.
        let state = feed.state.clone();
        let start = Instant::now();
        let pid = loop {
            if let Some(child) = state.0.lock().unwrap().child.as_ref() {
                break child.id();
            }
            assert!(start.elapsed() < Duration::from_secs(2));
            std::thread::sleep(Duration::from_millis(10));
        };
        let stop_at = Instant::now();
        feed.stop_with_grace(Duration::from_millis(150));
        let wait_start = Instant::now();
        loop {
            let still_held = state.0.lock().unwrap().child.is_some();
            if !still_held {
                break;
            }
            assert!(wait_start.elapsed() < Duration::from_secs(5), "child {pid} was not reaped");
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(stop_at.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn send_unless_stopped_drops_messages_after_stop() {
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = AtomicBool::new(false);
        let wake = (Mutex::new(false), Condvar::new());
        assert!(send_unless_stopped(&stop, &wake, &tx, Msg::Feed(Feed::Waybill, None, false)));
        stop.store(true, Ordering::SeqCst);
        assert!(!send_unless_stopped(&stop, &wake, &tx, Msg::Feed(Feed::Tablet, None, false)));
        assert!(matches!(rx.try_recv(), Ok(Msg::Feed(Feed::Waybill, None, false))));
        assert!(rx.try_recv().is_err());
    }
}
