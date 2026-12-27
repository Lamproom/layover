//! Tells the others that the session is locked or not: the daemon on its
//! socket and logind (`LockedHint`). On a thread of its own, and as far as
//! it works: the lock never waits for either to start, and neither can keep
//! it from ending.

use crate::say;
use anyhow::Result;
use layover_core::paths;
use layover_core::protocol::Request;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;
use zbus::Connection;
use zbus::wire::OwnedObjectPath;

const BUS: &str = "org.freedesktop.login1";
const PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";

/// How long the end of the lock waits for both to hear of it.
const LAST_WORD: Duration = Duration::from_secs(2);

pub struct Notifier(Option<Sender<(bool, Sender<()>)>>);

impl Notifier {
    pub fn start() -> Notifier {
        let (tx, rx) = mpsc::channel::<(bool, Sender<()>)>();
        let thread = std::thread::Builder::new().name("notify".into()).spawn(move || {
            for (locked, done) in rx {
                if let Err(e) = tell_daemon(locked) {
                    // No daemon is fine: the lock works without one.
                    if e.kind() != std::io::ErrorKind::NotFound
                        && e.kind() != std::io::ErrorKind::ConnectionRefused
                    {
                        say(&format!("telling the daemon: {e}"));
                    }
                }
                if let Err(e) = set_locked_hint(locked) {
                    say(&format!("telling logind: {e:#}"));
                }
                let _ = done.send(());
            }
        });
        Notifier(thread.is_ok().then_some(tx))
    }

    /// The session is locked. Doesn't wait.
    pub fn locked(&self) {
        let (done, _) = mpsc::channel();
        if let Some(tx) = &self.0 {
            let _ = tx.send((true, done));
        }
    }

    /// The session is not locked any more. Waits a moment for both to hear:
    /// the program ends right after.
    pub fn unlocked(&self) {
        let (done, wait) = mpsc::channel();
        if let Some(tx) = &self.0
            && tx.send((false, done)).is_ok()
        {
            let _ = wait.recv_timeout(LAST_WORD);
        }
    }
}

fn tell_daemon(locked: bool) -> std::io::Result<()> {
    let mut s = UnixStream::connect(paths::socket())?;
    s.set_write_timeout(Some(Duration::from_secs(1)))?;
    let line = serde_json::to_string(&Request::LockState { locked, pid: std::process::id() })?;
    s.write_all(format!("{line}\n").as_bytes())
}

fn set_locked_hint(locked: bool) -> Result<()> {
    let conn = zbus::block_on(
        zbus::connection::Builder::system().method_timeout(Duration::from_secs(1)).build(),
    )?;
    let path = session_path(&conn)?;
    zbus::block_on(conn.call_method(
        Some(BUS),
        path.as_str(),
        Some(SESSION),
        "SetLockedHint",
        &(locked,),
    ))?;
    Ok(())
}

/// The session this runs in, found as the daemon finds it
/// (`layover/src/logind.rs`): started by a user service it has none of its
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
