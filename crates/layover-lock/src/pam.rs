//! The password check: the few libpam calls it takes, declared here.
//!
//! [`check`] blocks for as long as PAM likes (a wrong password costs two
//! seconds, and a module may wait for a touch of a key), so it runs on a
//! thread of its own.

use smithay_client_toolkit::reexports::calloop::channel::Sender;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr;
use zeroize::Zeroizing;

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_AUTH_ERR: c_int = 7;
const PAM_CONV_ERR: c_int = 19;

const PAM_PROMPT_ECHO_OFF: c_int = 1;
#[cfg(test)]
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;

const PAM_REFRESH_CRED: c_int = 0x10;
const PAM_MAX_NUM_MSG: c_int = 32;

#[repr(C)]
struct PamMessage {
    style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    /// Unused; zero.
    retcode: c_int,
}

#[repr(C)]
struct PamConv {
    conv: unsafe extern "C" fn(
        c_int,
        *mut *const PamMessage,
        *mut *mut PamResponse,
        *mut c_void,
    ) -> c_int,
    data: *mut c_void,
}

/// `pam_handle_t`, which only libpam looks into.
#[repr(C)]
struct PamHandle {
    _private: [u8; 0],
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conv: *const PamConv,
        handle: *mut *mut PamHandle,
    ) -> c_int;
    fn pam_end(handle: *mut PamHandle, status: c_int) -> c_int;
    fn pam_authenticate(handle: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_setcred(handle: *mut PamHandle, flags: c_int) -> c_int;
    fn pam_strerror(handle: *mut PamHandle, code: c_int) -> *const c_char;
}

/// What came of a password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Right,
    /// Not taken, and what to show about it.
    Wrong(String),
}

/// What a password check says to the event loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PamEvent {
    /// What a module says while it works: that it waits for a key's touch.
    Message(String),
    /// A touch-only attempt reached a password prompt; reply on `pw_tx` to
    /// continue inside the same PAM transaction without burning a faillock hit.
    NeedPassword(String),
    Done(Verdict),
}

/// Who types and which PAM service judges it, looked up before the session
/// locks: a lock nobody could open must not start.
#[derive(Clone, Debug)]
pub struct Login {
    service: CString,
    u2f_service: Option<CString>,
    has_u2f: bool,
    user: CString,
}

impl Login {
    pub fn find() -> anyhow::Result<Login> {
        let there = |name: &str| Path::new("/etc/pam.d").join(name).is_file();
        let service = service(there("layover"), there("login")).ok_or_else(|| {
            anyhow::anyhow!(
                "neither /etc/pam.d/layover nor /etc/pam.d/login exists, so no password could unlock the session"
            )
        })?;
        let u2f_path = Path::new("/etc/pam.d/layover-u2f");
        let u2f_service =
            layover_core::greeter::pam_has_u2f(u2f_path).then(|| c"layover-u2f".into());
        let svc_path = Path::new("/etc/pam.d").join(service.to_string_lossy().as_ref());
        let has_u2f = u2f_service.is_some() || layover_core::greeter::pam_has_u2f(&svc_path);
        let user = user_name().ok_or_else(|| anyhow::anyhow!("this user has no name to check"))?;
        Ok(Login { service: service.into(), u2f_service, has_u2f, user })
    }

    pub fn has_u2f(&self) -> bool {
        self.has_u2f
    }
}

/// The PAM service to use, given which exist.
fn service(layover: bool, login: bool) -> Option<&'static CStr> {
    match (layover, login) {
        (true, _) => Some(c"layover"),
        (false, true) => Some(c"login"),
        (false, false) => None,
    }
}

/// The login name of the user this runs as, whatever the environment says.
fn user_name() -> Option<CString> {
    let mut buf = vec![0 as c_char; 16 * 1024];
    let mut found = ptr::null_mut();
    // SAFETY: getpwuid_r writes only into the struct and the buffer given,
    // and `found` points at the struct when it found the user. The name is
    // copied before either goes away.
    unsafe {
        let mut pw: libc::passwd = std::mem::zeroed();
        let r = libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut found);
        if r != 0 || found.is_null() || pw.pw_name.is_null() {
            return None;
        }
        let name = CStr::from_ptr(pw.pw_name);
        (!name.is_empty()).then(|| name.to_owned())
    }
}

/// The conversation's side of one check: the password, and what the modules
/// said. pam_faillock tells of a lockout as plain information, so both kinds
/// are kept.
struct Talk {
    password: Zeroizing<Vec<u8>>,
    /// When true (`[F2]` touch-only trigger), `PAM_PROMPT_ECHO_OFF` waits on
    /// `pw_rx` (if provided) inside the same PAM transaction instead of
    /// aborting into `pam_faillock`; otherwise refuses with `refused_secret`.
    touch_only: bool,
    refused_secret: bool,
    attempt: u64,
    pw_rx: Option<std::sync::mpsc::Receiver<Option<Zeroizing<Vec<u8>>>>>,
    /// Hears every message as it comes. Unbounded, so a send never waits.
    events: Sender<(u64, PamEvent)>,
    errors: Vec<String>,
    infos: Vec<String>,
}

impl Talk {
    fn heard(&mut self, style: c_int, text: String) {
        let list = if style == PAM_ERROR_MSG { &mut self.errors } else { &mut self.infos };
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        // With nobody left to hear it, the check still goes on.
        let _ = self.events.send((self.attempt, PamEvent::Message(text.to_string())));
        if style != PAM_ERROR_MSG && layover_ui::prompt::is_touch_cue(text) {
            return;
        }
        if !list.iter().any(|t| t == text) {
            list.push(text.to_string());
        }
    }

    /// What to show after a failure: everything the modules said, errors
    /// first, else what the failure itself means.
    fn explain(&self, code: c_int, meaning: &str) -> String {
        let said: Vec<&str> = self.errors.iter().chain(&self.infos).map(String::as_str).collect();
        if !said.is_empty() {
            said.join("\n")
        } else if self.touch_only {
            "Security key not accepted".into()
        } else if code == PAM_AUTH_ERR {
            "Wrong password".into()
        } else {
            meaning.into()
        }
    }
}

/// Responses being built. PAM frees them with `free`, so they come from
/// `calloc`; until they are handed over, dropping this zeroes and frees them.
struct Responses {
    list: *mut PamResponse,
    len: usize,
}

impl Responses {
    fn new(len: usize) -> Option<Responses> {
        // SAFETY: a plain allocation; null is checked.
        let list = unsafe { libc::calloc(len, size_of::<PamResponse>()) }.cast::<PamResponse>();
        (!list.is_null()).then_some(Responses { list, len })
    }

    /// Answer message `i` with a copy of `secret`.
    fn answer(&mut self, i: usize, secret: &[u8]) -> bool {
        if i >= self.len {
            return false;
        }
        // SAFETY: calloc gives len + 1 zeroed bytes, so the copy ends in a
        // NUL; `i` is inside the array.
        unsafe {
            let copy = libc::calloc(secret.len() + 1, 1).cast::<u8>();
            if copy.is_null() {
                return false;
            }
            ptr::copy_nonoverlapping(secret.as_ptr(), copy, secret.len());
            (*self.list.add(i)).resp = copy.cast();
        }
        true
    }

    /// Hand them to PAM, which frees them.
    fn give(self) -> *mut PamResponse {
        let list = self.list;
        std::mem::forget(self);
        list
    }
}

impl Drop for Responses {
    fn drop(&mut self) {
        // SAFETY: `list` holds `len` responses of ours, each null or a
        // NUL-terminated string from calloc.
        unsafe {
            for i in 0..self.len {
                let resp = (*self.list.add(i)).resp;
                if !resp.is_null() {
                    libc::explicit_bzero(resp.cast(), libc::strlen(resp));
                    libc::free(resp.cast());
                }
            }
            libc::free(self.list.cast());
        }
    }
}

/// The conversation function: answers hidden prompts with the password, and
/// keeps and passes on every message. A prompt whose answer would show (a
/// user name, a challenge) doesn't ask for the password and never gets it:
/// that ends the conversation. Linux-PAM passes an array of message pointers.
unsafe extern "C" fn converse(
    count: c_int,
    messages: *mut *const PamMessage,
    responses: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    // A panic must not cross into C.
    std::panic::catch_unwind(|| {
        if !(1..=PAM_MAX_NUM_MSG).contains(&count)
            || messages.is_null()
            || responses.is_null()
            || data.is_null()
        {
            return PAM_CONV_ERR;
        }
        let count = count as usize;
        // SAFETY: `data` is the Talk that `check` keeps alive, untouched,
        // until pam_end; `messages` holds `count` pointers.
        let (talk, messages) =
            unsafe { (&mut *data.cast::<Talk>(), std::slice::from_raw_parts(messages, count)) };
        let Some(mut out) = Responses::new(count) else { return PAM_BUF_ERR };
        for (i, m) in messages.iter().enumerate() {
            // SAFETY: each is null or a message of PAM's.
            let Some(m) = (unsafe { m.as_ref() }) else { return PAM_CONV_ERR };
            match m.style {
                PAM_PROMPT_ECHO_OFF => {
                    if talk.touch_only {
                        if let Some(rx) = talk.pw_rx.take() {
                            let _ = talk.events.send((
                                talk.attempt,
                                PamEvent::NeedPassword(
                                    "No security key detected - enter password".into(),
                                ),
                            ));
                            if let Ok(Some(pw)) = rx.recv() {
                                talk.password = pw;
                                talk.touch_only = false;
                            } else {
                                talk.refused_secret = true;
                                return PAM_CONV_ERR;
                            }
                        } else {
                            talk.refused_secret = true;
                            return PAM_CONV_ERR;
                        }
                    }
                    if !out.answer(i, &talk.password) {
                        return PAM_BUF_ERR;
                    }
                }
                PAM_ERROR_MSG | PAM_TEXT_INFO => {
                    if !m.msg.is_null() {
                        // SAFETY: a NUL-terminated string of PAM's.
                        let text = unsafe { CStr::from_ptr(m.msg) };
                        talk.heard(m.style, text.to_string_lossy().into_owned());
                    }
                }
                // PAM_PROMPT_ECHO_ON among them.
                _ => return PAM_CONV_ERR,
            }
        }
        // SAFETY: checked for null above.
        unsafe { *responses = out.give() };
        PAM_SUCCESS
    })
    .unwrap_or(PAM_CONV_ERR)
}

/// A started PAM transaction; dropping it ends it.
struct Session {
    handle: *mut PamHandle,
    /// The last call's result, which pam_end wants.
    status: c_int,
}

impl Session {
    fn meaning(&self) -> String {
        // SAFETY: the handle is live, and the string is PAM's own constant.
        unsafe {
            let s = pam_strerror(self.handle, self.status);
            if s.is_null() {
                format!("PAM error {}", self.status)
            } else {
                CStr::from_ptr(s).to_string_lossy().into_owned()
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the handle came from pam_start and ends once, here.
        unsafe { pam_end(self.handle, self.status) };
    }
}

/// Ask PAM about `password`. Only `PAM_SUCCESS` from `pam_authenticate` is
/// [`Verdict::Right`]. The account stage is left out, as other lockers do:
/// `/etc/pam.d/layover` has only `auth` lines, so `pam_acct_mgmt` would ask
/// the system's `other` service, which denies.
///
/// What the modules say meanwhile goes to `events`; the verdict is only
/// returned.
pub fn check(
    login: &Login,
    attempt: u64,
    password: Zeroizing<Vec<u8>>,
    touch_only: bool,
    pw_rx: Option<std::sync::mpsc::Receiver<Option<Zeroizing<Vec<u8>>>>>,
    events: Sender<(u64, PamEvent)>,
) -> Verdict {
    if !touch_only && password.is_empty() {
        return Verdict::Wrong(String::new());
    }
    let service = if touch_only {
        login.u2f_service.as_deref().unwrap_or(&login.service)
    } else {
        &login.service
    };
    // Only reached through this pointer until the transaction has ended.
    let talk = Box::into_raw(Box::new(Talk {
        password,
        touch_only,
        refused_secret: false,
        attempt,
        pw_rx,
        events,
        errors: vec![],
        infos: vec![],
    }));
    let conv = PamConv { conv: converse, data: talk.cast() };
    let mut handle = ptr::null_mut();
    // SAFETY: the strings and `conv` outlive the call (PAM copies them), and
    // `talk` outlives the transaction.
    let started = unsafe { pam_start(service.as_ptr(), login.user.as_ptr(), &conv, &mut handle) };
    let mut code = started;
    let mut meaning = "PAM did not start".to_string();
    if started == PAM_SUCCESS && !handle.is_null() {
        let mut session = Session { handle, status: started };
        // SAFETY: the handle is live.
        code = unsafe { pam_authenticate(handle, 0) };
        session.status = code;
        if code == PAM_SUCCESS {
            // Refreshes tickets (Kerberos); failing that is no reason to
            // keep out someone with the right password.
            // SAFETY: the handle is live.
            session.status = unsafe { pam_setcred(handle, PAM_REFRESH_CRED) };
            if session.status != PAM_SUCCESS {
                crate::say(&format!("refreshing credentials: {}", session.meaning()));
            }
        } else {
            meaning = session.meaning();
        }
    } else if started == PAM_SUCCESS {
        code = PAM_CONV_ERR;
    }
    // SAFETY: the transaction ended with `session`, so nothing else has it.
    let talk = unsafe { Box::from_raw(talk) };
    if code == PAM_SUCCESS {
        Verdict::Right
    } else if talk.refused_secret && talk.errors.is_empty() && talk.infos.is_empty() {
        Verdict::Wrong("No security key configured (type password)".into())
    } else {
        Verdict::Wrong(talk.explain(code, &meaning))
    }
}

#[cfg(test)]
mod tests {
    // These drive the conversation the way PAM would. None of them starts a
    // real transaction: a failed one counts against the account.
    use super::*;
    use smithay_client_toolkit::reexports::calloop::channel::channel;

    /// Its events go nowhere: the receiver is dropped, which must not matter.
    fn talk(password: &str) -> Talk {
        Talk {
            password: Zeroizing::new(password.as_bytes().to_vec()),
            touch_only: false,
            refused_secret: false,
            attempt: 1,
            pw_rx: None,
            events: channel().0,
            errors: vec![],
            infos: vec![],
        }
    }

    /// Run `messages` through [`converse`] and take the answers as PAM does,
    /// freeing them with `free`.
    fn run(talk: &mut Talk, messages: &[(c_int, &CStr)]) -> Result<Vec<Option<String>>, c_int> {
        let owned: Vec<PamMessage> = messages
            .iter()
            .map(|(style, m)| PamMessage { style: *style, msg: m.as_ptr() })
            .collect();
        let mut list: Vec<*const PamMessage> = owned.iter().map(|m| m as *const _).collect();
        let mut out = ptr::null_mut();
        let data: *mut Talk = talk;
        unsafe {
            let r = converse(list.len() as c_int, list.as_mut_ptr(), &mut out, data.cast());
            if r != PAM_SUCCESS {
                assert!(out.is_null(), "nothing to free after an error");
                return Err(r);
            }
            let mut answers = vec![];
            for i in 0..list.len() {
                let resp = (*out.add(i)).resp;
                assert_eq!((*out.add(i)).retcode, 0);
                answers.push(if resp.is_null() {
                    None
                } else {
                    let text = CStr::from_ptr(resp).to_string_lossy().into_owned();
                    libc::free(resp.cast());
                    Some(text)
                });
            }
            libc::free(out.cast());
            Ok(answers)
        }
    }

    #[test]
    fn prompts_get_the_password_and_messages_are_kept() {
        let mut t = talk("hunter2 é");
        let answers = run(
            &mut t,
            &[
                (PAM_TEXT_INFO, c"The account is locked due to 3 failed logins."),
                (PAM_PROMPT_ECHO_OFF, c"Password: "),
                (PAM_ERROR_MSG, c"Permission denied"),
                (PAM_TEXT_INFO, c"(10 minutes left to unlock)"),
            ],
        );
        assert_eq!(answers.unwrap(), [None, Some("hunter2 é".into()), None, None]);
        assert_eq!(
            t.explain(PAM_AUTH_ERR, "Authentication failure"),
            "Permission denied\nThe account is locked due to 3 failed logins.\n(10 minutes left to unlock)"
        );
    }

    #[test]
    fn a_prompt_that_shows_its_answer_never_gets_the_password() {
        let mut t = talk("hunter2");
        assert_eq!(run(&mut t, &[(PAM_PROMPT_ECHO_ON, c"login: ")]), Err(PAM_CONV_ERR));
        assert_eq!(
            run(&mut t, &[(PAM_PROMPT_ECHO_OFF, c"Password: "), (PAM_PROMPT_ECHO_ON, c"Code: ")]),
            Err(PAM_CONV_ERR)
        );
    }

    #[test]
    fn messages_are_heard_while_the_check_still_runs() {
        let (events, heard) = channel();
        let mut t = Talk { events, ..talk("x") };
        run(&mut t, &[(PAM_TEXT_INFO, c" Please touch the device. "), (PAM_TEXT_INFO, c"")])
            .unwrap();
        assert_eq!(heard.try_recv(), Ok((1, PamEvent::Message("Please touch the device.".into()))));
        run(&mut t, &[(PAM_ERROR_MSG, c"Timed out")]).unwrap();
        assert_eq!(heard.try_recv(), Ok((1, PamEvent::Message("Timed out".into()))));
        assert!(heard.try_recv().is_err(), "a blank message says nothing");
        assert_eq!(t.explain(PAM_AUTH_ERR, ""), "Timed out");
    }

    #[test]
    fn a_failure_always_says_something() {
        let mut t = talk("x");
        assert_eq!(t.explain(PAM_AUTH_ERR, "Authentication failure"), "Wrong password");
        assert_eq!(
            t.explain(9, "Authentication service cannot retrieve"),
            "Authentication service cannot retrieve"
        );
        run(&mut t, &[(PAM_TEXT_INFO, c"  ")]).unwrap();
        assert_eq!(t.explain(PAM_AUTH_ERR, ""), "Wrong password", "blank lines don't count");
        run(&mut t, &[(PAM_TEXT_INFO, c"once"), (PAM_TEXT_INFO, c"once")]).unwrap();
        assert_eq!(t.explain(PAM_AUTH_ERR, ""), "once");
    }

    #[test]
    fn a_conversation_that_makes_no_sense_is_refused() {
        let mut t = talk("x");
        // The first answer is already built when the second is refused.
        assert_eq!(
            run(&mut t, &[(PAM_PROMPT_ECHO_OFF, c"Password: "), (99, c"?")]),
            Err(PAM_CONV_ERR)
        );
        let mut out = ptr::null_mut();
        let data: *mut Talk = &mut t;
        let mut list = [ptr::null::<PamMessage>()];
        unsafe {
            for n in [0, -1, PAM_MAX_NUM_MSG + 1] {
                assert_eq!(converse(n, list.as_mut_ptr(), &mut out, data.cast()), PAM_CONV_ERR);
            }
            assert_eq!(converse(1, ptr::null_mut(), &mut out, data.cast()), PAM_CONV_ERR);
            assert_eq!(converse(1, list.as_mut_ptr(), &mut out, ptr::null_mut()), PAM_CONV_ERR);
            assert_eq!(converse(1, list.as_mut_ptr(), &mut out, data.cast()), PAM_CONV_ERR);
        }
        assert!(out.is_null());
    }

    #[test]
    fn an_empty_password_never_reaches_pam() {
        let login = Login {
            service: c"layover".into(),
            u2f_service: None,
            has_u2f: false,
            user: c"nobody".into(),
        };
        let verdict = check(&login, 1, Zeroizing::new(vec![]), false, None, channel().0);
        assert_eq!(verdict, Verdict::Wrong(String::new()));
    }

    #[test]
    fn touch_only_refuses_hidden_password_prompt_but_forwards_info() {
        let (events, heard) = channel();
        let mut t = Talk { touch_only: true, events, ..talk("") };
        assert_eq!(run(&mut t, &[(PAM_TEXT_INFO, c"Please touch the device.")]), Ok(vec![None]));
        assert_eq!(heard.try_recv(), Ok((1, PamEvent::Message("Please touch the device.".into()))));
        assert_eq!(run(&mut t, &[(PAM_PROMPT_ECHO_OFF, c"Password: ")]), Err(PAM_CONV_ERR));
        assert!(t.refused_secret);
    }

    #[test]
    fn touch_only_accepts_fallback_password_in_same_conversation() {
        let (events, heard) = channel();
        let (pw_tx, pw_rx) = std::sync::mpsc::channel();
        let _ = pw_tx.send(Some(Zeroizing::new(b"secret".to_vec())));
        let mut t = Talk { touch_only: true, pw_rx: Some(pw_rx), events, ..talk("") };
        let ans = run(&mut t, &[(PAM_PROMPT_ECHO_OFF, c"Password: ")]).unwrap();
        assert_eq!(ans, vec![Some("secret".into())]);
        assert!(matches!(heard.try_recv(), Ok((1, PamEvent::NeedPassword(_)))));
        assert!(!t.touch_only);
        assert!(!t.refused_secret);
    }

    #[test]
    fn layovers_own_service_comes_first() {
        assert_eq!(service(true, true), Some(c"layover"));
        assert_eq!(service(false, true), Some(c"login"));
        assert_eq!(service(false, false), None);
        assert!(user_name().is_some());
    }
}
