//! Length-prefixed JSON IPC client for `greetd` (`$GREETD_SOCK`).
//! Handles multi-step PAM flows including `pam_u2f` touch cues, hidden
//! password prompts, `pam_faillock` info messages, retries, and clean cancel.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

const MAX_FRAME_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

impl Drop for Request {
    fn drop(&mut self) {
        if let Request::PostAuthMessageResponse { response: Some(secret) } = self {
            secret.zeroize();
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error { error_type: ErrorType, description: String },
    AuthMessage { auth_message_type: AuthMessageType, auth_message: String },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    AuthError,
    Error,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMessageType {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GreetdEvent {
    TouchCue(String),
    Info(String),
    Error(String),
    NeedPassword(String),
    AskSecret(String),
    AskVisible(String),
    Authenticated,
    Started,
    Failed(String),
}

pub struct Client {
    stream: UnixStream,
}

impl Client {
    pub fn connect(path: &Path) -> Result<Self> {
        let stream = UnixStream::connect(path)
            .with_context(|| format!("connecting to greetd socket {}", path.display()))?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(90)))?;
        stream.set_write_timeout(Some(std::time::Duration::from_secs(10)))?;
        Ok(Self { stream })
    }

    pub fn exchange(&mut self, req: &Request) -> Result<Response> {
        let payload = Zeroizing::new(serde_json::to_vec(req)?);
        if payload.len() > MAX_FRAME_BYTES {
            bail!("greetd request exceeds {MAX_FRAME_BYTES} bytes");
        }
        let len = u32::try_from(payload.len()).context("request length overflow")?;
        self.stream.write_all(&len.to_ne_bytes())?;
        self.stream.write_all(&payload)?;
        self.stream.flush()?;

        let mut hdr = [0u8; 4];
        self.stream.read_exact(&mut hdr).context("reading greetd response length")?;
        let rlen = u32::from_ne_bytes(hdr) as usize;
        if rlen == 0 || rlen > MAX_FRAME_BYTES {
            bail!("invalid greetd response length {rlen}");
        }
        let mut buf = vec![0u8; rlen];
        self.stream.read_exact(&mut buf).context("reading greetd response body")?;
        serde_json::from_slice(&buf).context("decoding greetd JSON response")
    }

    pub fn cancel_best_effort(&mut self) {
        let _ = self.exchange(&Request::CancelSession);
    }
}

/// Drive a single login ceremony against `greetd`, emitting UI events over `tx`.
/// If `password` is `Some`, it answers the first `Secret` prompt once (so
/// `pam_u2f` `Info` messages can arrive first without losing the password).
/// If `touch_only` is true and a `Secret` prompt arrives (e.g. key not plugged
/// in), it waits on `pw_rx` so the user can enter their password into the same
/// open `greetd` session instead of aborting on key absence. Note: cancelling a
/// pending password prompt (for example, switching users on a multi-user box)
/// sends `CancelSession`, which `pam_faillock` counts as a failed attempt.
/// `session` (command and environment) is asked only once the login is let
/// in, so a session picked meanwhile is the one that starts.
#[allow(clippy::too_many_arguments)]
pub fn run_auth_flow(
    sock_path: &Path,
    username: &str,
    mut password: Option<Zeroizing<Vec<u8>>>,
    mut touch_only: bool,
    mut pw_rx: Option<std::sync::mpsc::Receiver<Option<Zeroizing<Vec<u8>>>>>,
    session: impl Fn() -> (Vec<String>, Vec<String>),
    tx: impl Fn(GreetdEvent),
) {
    let mut client = match Client::connect(sock_path) {
        Ok(c) => c,
        Err(e) => {
            tx(GreetdEvent::Failed(format!("greetd unavailable: {e:#}")));
            return;
        }
    };

    let mut pending_notes: Vec<String> = Vec::new();
    let mut resp = match client.exchange(&Request::CreateSession { username: username.into() }) {
        Ok(r) => r,
        Err(e) => {
            tx(GreetdEvent::Failed(format!("greetd error: {e:#}")));
            return;
        }
    };

    for _ in 0..16 {
        match resp {
            Response::AuthMessage { auth_message_type, auth_message } => match auth_message_type {
                AuthMessageType::Info => {
                    let msg = layover_ui::prompt::sanitize_line(&auth_message, 200);
                    if !msg.is_empty() {
                        if layover_ui::prompt::is_touch_cue(&msg) {
                            tx(GreetdEvent::TouchCue(msg));
                        } else {
                            tx(GreetdEvent::Info(msg.clone()));
                            pending_notes.push(msg);
                        }
                    }
                    resp = match client
                        .exchange(&Request::PostAuthMessageResponse { response: None })
                    {
                        Ok(r) => r,
                        Err(e) => {
                            tx(GreetdEvent::Failed(format!("greetd error: {e:#}")));
                            return;
                        }
                    };
                }
                AuthMessageType::Error => {
                    let msg = layover_ui::prompt::sanitize_line(&auth_message, 200);
                    if !msg.is_empty() {
                        tx(GreetdEvent::Error(msg.clone()));
                        pending_notes.push(msg);
                    }
                    resp = match client
                        .exchange(&Request::PostAuthMessageResponse { response: None })
                    {
                        Ok(r) => r,
                        Err(e) => {
                            tx(GreetdEvent::Failed(format!("greetd error: {e:#}")));
                            return;
                        }
                    };
                }
                AuthMessageType::Secret => {
                    if touch_only {
                        let prompt_msg = if pending_notes.is_empty() {
                            "No security key detected - enter password".into()
                        } else {
                            pending_notes.join(" ")
                        };
                        tx(GreetdEvent::NeedPassword(prompt_msg));
                        let supplied = pw_rx.take().and_then(|rx| rx.recv().ok()).flatten();
                        let Some(pw) = supplied else {
                            client.cancel_best_effort();
                            tx(GreetdEvent::Failed("Cancelled".into()));
                            return;
                        };
                        password = Some(pw);
                        touch_only = false;
                    }
                    let Some(secret_bytes) = password.take() else {
                        client.cancel_best_effort();
                        tx(GreetdEvent::AskSecret(auth_message));
                        return;
                    };
                    let secret_str =
                        Zeroizing::new(String::from_utf8_lossy(&secret_bytes).into_owned());
                    let req =
                        Request::PostAuthMessageResponse { response: Some((*secret_str).clone()) };
                    drop(secret_str);
                    drop(secret_bytes);
                    resp = match client.exchange(&req) {
                        Ok(r) => r,
                        Err(e) => {
                            tx(GreetdEvent::Failed(format!("greetd error: {e:#}")));
                            return;
                        }
                    };
                }
                AuthMessageType::Visible => {
                    client.cancel_best_effort();
                    tx(GreetdEvent::AskVisible(auth_message));
                    return;
                }
            },
            Response::Success => {
                tx(GreetdEvent::Authenticated);
                let (cmd, env) = session();
                match client.exchange(&Request::StartSession { cmd, env }) {
                    Ok(Response::Success) => tx(GreetdEvent::Started),
                    Ok(Response::Error { description, .. }) => {
                        client.cancel_best_effort();
                        tx(GreetdEvent::Failed(format!("Session failed: {description}")));
                    }
                    Ok(_) => {
                        client.cancel_best_effort();
                        tx(GreetdEvent::Failed("Unexpected greetd reply on start".into()));
                    }
                    Err(e) => {
                        tx(GreetdEvent::Failed(format!("Could not start session: {e:#}")));
                    }
                }
                return;
            }
            Response::Error { error_type, description } => {
                client.cancel_best_effort();
                let msg = if !pending_notes.is_empty() {
                    pending_notes.join("\n")
                } else if error_type == ErrorType::AuthError || description.trim().is_empty() {
                    "Wrong password".into()
                } else {
                    description
                };
                tx(GreetdEvent::Failed(msg));
                return;
            }
        }
    }

    client.cancel_best_effort();
    tx(GreetdEvent::Failed("Too many authentication steps".into()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;

    fn read_msg(s: &mut UnixStream) -> serde_json::Value {
        let mut h = [0u8; 4];
        s.read_exact(&mut h).unwrap();
        let n = u32::from_ne_bytes(h) as usize;
        let mut buf = vec![0u8; n];
        s.read_exact(&mut buf).unwrap();
        serde_json::from_slice(&buf).unwrap()
    }

    fn write_msg(s: &mut UnixStream, v: serde_json::Value) {
        let b = serde_json::to_vec(&v).unwrap();
        s.write_all(&(b.len() as u32).to_ne_bytes()).unwrap();
        s.write_all(&b).unwrap();
        s.flush().unwrap();
    }

    fn mock_server(
        name: &str,
        handler: impl FnOnce(UnixStream) + Send + 'static,
    ) -> (std::path::PathBuf, std::thread::JoinHandle<()>) {
        let dir =
            std::env::temp_dir().join(format!("layover-greetd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("greetd.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let handle = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            handler(conn);
        });
        (sock, handle)
    }

    #[test]
    fn password_and_info_flow_starts_session() {
        let (sock, srv) = mock_server("pw-ok", |mut c| {
            let r1 = read_msg(&mut c);
            assert_eq!(r1["type"], "create_session");
            assert_eq!(r1["username"], "nate");
            write_msg(
                &mut c,
                serde_json::json!({"type":"auth_message","auth_message_type":"info","auth_message":"Please touch the device."}),
            );
            let r2 = read_msg(&mut c);
            assert_eq!(r2["type"], "post_auth_message_response");
            assert!(r2["response"].is_null());
            write_msg(
                &mut c,
                serde_json::json!({"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}),
            );
            let r3 = read_msg(&mut c);
            assert_eq!(r3["response"], "hunter2");
            write_msg(&mut c, serde_json::json!({"type":"success"}));
            let r4 = read_msg(&mut c);
            assert_eq!(r4["type"], "start_session");
            assert_eq!(r4["cmd"][0], "/usr/local/bin/lamproom-session");
            write_msg(&mut c, serde_json::json!({"type":"success"}));
        });

        let events = Mutex::new(Vec::new());
        run_auth_flow(
            &sock,
            "nate",
            Some(Zeroizing::new(b"hunter2".to_vec())),
            false,
            None,
            || (vec!["/usr/local/bin/lamproom-session".into()], vec![]),
            |e| events.lock().unwrap().push(e),
        );
        srv.join().unwrap();
        let evs = events.into_inner().unwrap();
        assert_eq!(evs[0], GreetdEvent::TouchCue("Please touch the device.".into()));
        assert!(evs.contains(&GreetdEvent::Authenticated));
        assert_eq!(evs.last(), Some(&GreetdEvent::Started));
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn touch_only_waits_for_password_in_same_session() {
        let (sock, srv) = mock_server("touch-pw", |mut c| {
            let _ = read_msg(&mut c);
            write_msg(
                &mut c,
                serde_json::json!({"type":"auth_message","auth_message_type":"secret","auth_message":"Password:"}),
            );
            let r = read_msg(&mut c);
            assert_eq!(r["response"], "hunter2");
            write_msg(&mut c, serde_json::json!({"type":"success"}));
            let s = read_msg(&mut c);
            assert_eq!(s["type"], "start_session");
            assert_eq!(s["cmd"][0], "/bin/recovery", "the session picked last");
            write_msg(&mut c, serde_json::json!({"type":"success"}));
        });

        let (pw_tx, pw_rx) = std::sync::mpsc::channel();
        let events = Mutex::new(Vec::new());
        let picked = Mutex::new("/usr/local/bin/lamproom-session");
        run_auth_flow(
            &sock,
            "nate",
            None,
            true,
            Some(pw_rx),
            || (vec![picked.lock().unwrap().to_string()], vec![]),
            |e| {
                if matches!(e, GreetdEvent::NeedPassword(_)) {
                    *picked.lock().unwrap() = "/bin/recovery";
                    let _ = pw_tx.send(Some(Zeroizing::new(b"hunter2".to_vec())));
                }
                events.lock().unwrap().push(e);
            },
        );
        srv.join().unwrap();
        let evs = events.into_inner().unwrap();
        assert!(evs.iter().any(|e| matches!(e, GreetdEvent::NeedPassword(_))));
        assert_eq!(evs.last(), Some(&GreetdEvent::Started));
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn touch_only_cancels_when_pw_channel_closes() {
        let (sock, srv) = mock_server("touch-abort", |mut c| {
            let _ = read_msg(&mut c);
            write_msg(
                &mut c,
                serde_json::json!({"type":"auth_message","auth_message_type":"secret","auth_message":"Password:"}),
            );
            let cancel = read_msg(&mut c);
            assert_eq!(cancel["type"], "cancel_session");
            write_msg(&mut c, serde_json::json!({"type":"success"}));
        });

        let (pw_tx, pw_rx) = std::sync::mpsc::channel();
        drop(pw_tx);
        let events = Mutex::new(Vec::new());
        run_auth_flow(
            &sock,
            "nate",
            None,
            true,
            Some(pw_rx),
            || (vec!["/bin/bash".into()], vec![]),
            |e| {
                events.lock().unwrap().push(e);
            },
        );
        srv.join().unwrap();
        let evs = events.into_inner().unwrap();
        assert!(matches!(evs.last(), Some(GreetdEvent::Failed(_))));
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn auth_error_after_touch_cue_shows_wrong_password() {
        let (sock, srv) = mock_server("auth-err-touch", |mut c| {
            let _ = read_msg(&mut c);
            write_msg(
                &mut c,
                serde_json::json!({"type":"auth_message","auth_message_type":"info","auth_message":"Please touch the device."}),
            );
            let _ = read_msg(&mut c);
            write_msg(
                &mut c,
                serde_json::json!({"type":"error","error_type":"auth_error","description":"pam_authenticate: AUTH_ERR"}),
            );
            let _ = read_msg(&mut c);
            write_msg(&mut c, serde_json::json!({"type":"success"}));
        });

        let events = Mutex::new(Vec::new());
        run_auth_flow(
            &sock,
            "nate",
            Some(Zeroizing::new(b"bad".to_vec())),
            false,
            None,
            || (vec!["/bin/bash".into()], vec![]),
            |e| events.lock().unwrap().push(e),
        );
        srv.join().unwrap();
        let evs = events.into_inner().unwrap();
        assert_eq!(evs.last(), Some(&GreetdEvent::Failed("Wrong password".into())));
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }

    #[test]
    fn lockout_error_preserves_faillock_info_text() {
        let (sock, srv) = mock_server("lockout", |mut c| {
            let _ = read_msg(&mut c);
            write_msg(
                &mut c,
                serde_json::json!({"type":"auth_message","auth_message_type":"info","auth_message":"The account is locked due to 3 failed logins. (10 minutes left)"}),
            );
            let _ = read_msg(&mut c);
            write_msg(
                &mut c,
                serde_json::json!({"type":"error","error_type":"auth_error","description":"Authentication failure"}),
            );
            let _ = read_msg(&mut c);
            write_msg(&mut c, serde_json::json!({"type":"success"}));
        });

        let events = Mutex::new(Vec::new());
        run_auth_flow(
            &sock,
            "nate",
            Some(Zeroizing::new(b"wrong".to_vec())),
            false,
            None,
            || (vec!["/bin/bash".into()], vec![]),
            |e| events.lock().unwrap().push(e),
        );
        srv.join().unwrap();
        let evs = events.into_inner().unwrap();
        assert!(
            matches!(evs.last(), Some(GreetdEvent::Failed(s)) if s.contains("10 minutes left"))
        );
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }
}
