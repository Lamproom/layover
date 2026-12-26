//! logind on the system bus: the session locks before the machine sleeps
//! (a delay inhibitor holds the sleep until the lock is up) and when
//! something asks for it with `loginctl lock-session`. Both streams share one
//! system bus connection on one thread; without logind it says so once and
//! does nothing.

use crate::daemon::Msg;
use crate::log::log;
use anyhow::Result;
use futures_core::Stream;
use layover_core::config::{Config, LockAt};
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::Duration;
use zbus::message::Type;
use zbus::{Connection, MatchRule, Message, MessageStream, OwnedFd, wire::OwnedObjectPath};

const BUS: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

/// How long the sleep waits for the lock. logind goes ahead by itself after
/// 5 seconds (`InhibitDelayMaxSec`).
const LOCK_WAIT: Duration = Duration::from_secs(4);
/// How long to wait before looking for logind again.
const AGAIN: Duration = Duration::from_secs(60);

pub fn start(cfg: &Config, tx: Sender<Msg>) {
    // A lock command that itself asks logind would answer its own question.
    let asks_logind =
        cfg.line.lock_command.iter().any(|a| a.rsplit('/').next() == Some("loginctl"));
    let watch_lock = !asks_logind && !cfg.line.lock_command.is_empty();
    let watch_sleep = cfg.line.lock_before_sleep && cfg.line.lock != LockAt::Off;
    if !watch_lock && !watch_sleep {
        return;
    }
    let _ = std::thread::Builder::new().name("logind".into()).spawn(move || {
        let mut told = false;
        loop {
            match watch(&tx, watch_lock, watch_sleep) {
                // The daemon is gone.
                Ok(()) => return,
                Err(e) if !told => {
                    told = true;
                    log(&format!("logind: {e:#}; looking again every minute"));
                }
                Err(_) => {}
            }
            std::thread::sleep(AGAIN);
        }
    });
}

fn connect() -> Result<Connection> {
    Ok(zbus::block_on(
        zbus::connection::Builder::system().method_timeout(Duration::from_secs(3)).build(),
    )?)
}

fn signals(conn: &Connection, path: &str, interface: &str, member: &str) -> Result<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(BUS)
        .interface(interface.to_string())
        .member(member.to_string())
        .path(path.to_string())
        .build()?;
    Ok(zbus::block_on(MessageStream::for_match_rule(rule, conn, NonZeroUsize::new(8)))?)
}

/// The session this daemon belongs to. A user service has no session of its
/// own, so it takes the one the user's desktop runs in.
fn session_path(conn: &Connection) -> Result<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID") {
        let m =
            zbus::block_on(conn.call_method(Some(BUS), PATH, Some(MANAGER), "GetSession", &(id,)));
        if let Ok(m) = m {
            return Ok(m.body().deserialize::<OwnedObjectPath>()?.to_string());
        }
    }
    // SAFETY: getuid can't fail.
    let uid = unsafe { libc::getuid() };
    let m = zbus::block_on(conn.call_method(Some(BUS), PATH, Some(MANAGER), "GetUser", &(uid,)))?;
    let user = m.body().deserialize::<OwnedObjectPath>()?.to_string();
    let m = zbus::block_on(conn.call_method(
        Some(BUS),
        user.as_str(),
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.freedesktop.login1.User", "Display"),
    ))?;
    let display: zbus::OwnedVariant = m.body().deserialize()?;
    let (_, path): (String, OwnedObjectPath) = display.try_into()?;
    anyhow::ensure!(path.as_str() != "/", "this user has no graphical session");
    Ok(path.to_string())
}

fn inhibit(conn: &Connection) -> Result<OwnedFd> {
    let m = zbus::block_on(conn.call_method(
        Some(BUS),
        PATH,
        Some(MANAGER),
        "Inhibit",
        &("sleep", "Layover", "locks the session first", "delay"),
    ))?;
    Ok(m.body().deserialize()?)
}

#[derive(Default)]
struct RetryState {
    due: bool,
    waker: Option<Waker>,
}

struct RetryWake(Arc<Mutex<RetryState>>);

impl RetryWake {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(RetryState::default())))
    }

    fn schedule(&self, after: Duration) {
        let state = self.0.clone();
        state.lock().unwrap_or_else(|e| e.into_inner()).due = false;
        let _ = std::thread::Builder::new().name("logind-retry".into()).spawn(move || {
            std::thread::sleep(after);
            let waker = {
                let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                g.due = true;
                g.waker.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
        });
    }
}

enum BusEvent {
    Lock(zbus::Result<Message>),
    Sleep(zbus::Result<Message>),
    Retry,
    Closed,
}

fn next_event(
    mut locks: Option<&mut MessageStream>,
    mut sleeps: Option<&mut MessageStream>,
    retry: Option<&Arc<Mutex<RetryState>>>,
) -> BusEvent {
    zbus::block_on(std::future::poll_fn(|cx| {
        if let Some(s) = locks.as_deref_mut()
            && let Poll::Ready(item) = Pin::new(s).poll_next(cx)
        {
            return Poll::Ready(item.map_or(BusEvent::Closed, BusEvent::Lock));
        }
        if let Some(s) = sleeps.as_deref_mut()
            && let Poll::Ready(item) = Pin::new(s).poll_next(cx)
        {
            return Poll::Ready(item.map_or(BusEvent::Closed, BusEvent::Sleep));
        }
        if let Some(state) = retry {
            let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
            if g.due {
                g.due = false;
                return Poll::Ready(BusEvent::Retry);
            }
            g.waker = Some(cx.waker().clone());
        }
        Poll::Pending
    }))
}

fn attach_lock(conn: &Connection) -> Result<MessageStream> {
    let path = session_path(conn)?;
    signals(conn, &path, SESSION, "Lock")
}

fn attach_sleep(conn: &Connection) -> Result<(MessageStream, OwnedFd)> {
    // Subscribed before the inhibitor, so no sleep falls between them.
    let s = signals(conn, PATH, MANAGER, "PrepareForSleep")?;
    let fd = inhibit(conn)?;
    Ok((s, fd))
}

/// Watches `Lock` and `PrepareForSleep` on one shared system bus connection.
/// If only one stream fails to attach initially, keeps the healthy stream
/// running and retries the missing stream every [`AGAIN`].
fn watch(tx: &Sender<Msg>, watch_lock: bool, watch_sleep: bool) -> Result<()> {
    let conn = connect()?;
    let mut lock_err = None;
    let mut locks = if watch_lock {
        match attach_lock(&conn) {
            Ok(s) => Some(s),
            Err(e) => {
                lock_err = Some(e);
                None
            }
        }
    } else {
        None
    };
    let mut sleep_err = None;
    let (mut sleeps, mut held) = if watch_sleep {
        match attach_sleep(&conn) {
            Ok((s, fd)) => (Some(s), Some(fd)),
            Err(e) => {
                sleep_err = Some(e);
                (None, None)
            }
        }
    } else {
        (None, None)
    };
    if locks.is_none() && sleeps.is_none() {
        return Err(lock_err
            .or(sleep_err)
            .unwrap_or_else(|| anyhow::anyhow!("logind streams unavailable")));
    }
    let mut told_lock = false;
    if let Some(e) = lock_err {
        told_lock = true;
        log(&format!("logind (session): {e:#}; retrying every minute"));
    }
    let mut told_sleep = false;
    if let Some(e) = sleep_err {
        told_sleep = true;
        log(&format!("logind (sleep): {e:#}; retrying every minute"));
    }
    let retry = RetryWake::new();
    let mut retry_scheduled = false;
    loop {
        let need_retry = (watch_lock && locks.is_none()) || (watch_sleep && sleeps.is_none());
        if need_retry && !retry_scheduled {
            retry.schedule(AGAIN);
            retry_scheduled = true;
        }
        let retry_ref = retry_scheduled.then_some(&retry.0);
        match next_event(locks.as_mut(), sleeps.as_mut(), retry_ref) {
            BusEvent::Lock(msg) => {
                if msg.is_ok() && tx.send(Msg::LockAsked).is_err() {
                    return Ok(());
                }
            }
            BusEvent::Sleep(msg) => {
                let Ok(going) = msg?.body().deserialize::<bool>() else { continue };
                if going {
                    let (done, wait) = mpsc::channel();
                    if tx.send(Msg::Sleep(done)).is_err() {
                        return Ok(());
                    }
                    let _ = wait.recv_timeout(LOCK_WAIT);
                    // Closing the inhibitor lets the machine sleep.
                    drop(held.take());
                } else if held.is_none() {
                    held = Some(inhibit(&conn)?);
                }
            }
            BusEvent::Retry => {
                retry_scheduled = false;
                if watch_lock && locks.is_none() {
                    match attach_lock(&conn) {
                        Ok(s) => {
                            locks = Some(s);
                            told_lock = false;
                            log("logind (session): attached");
                        }
                        Err(e) if !told_lock => {
                            told_lock = true;
                            log(&format!("logind (session): {e:#}; retrying every minute"));
                        }
                        Err(_) => {}
                    }
                }
                if watch_sleep && sleeps.is_none() {
                    match attach_sleep(&conn) {
                        Ok((s, fd)) => {
                            sleeps = Some(s);
                            held = Some(fd);
                            told_sleep = false;
                            log("logind (sleep): attached");
                        }
                        Err(e) if !told_sleep => {
                            told_sleep = true;
                            log(&format!("logind (sleep): {e:#}; retrying every minute"));
                        }
                        Err(_) => {}
                    }
                }
            }
            BusEvent::Closed => anyhow::bail!("lost the system bus"),
        }
    }
}

/// Whether logind answers, for `layover doctor`.
pub fn check() -> Result<()> {
    session_path(&connect()?).map(|_| ())
}
