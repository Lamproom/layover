//! Human account enumeration via `getpwent` (zero `$HOME` access).

use std::ffi::CStr;
use std::path::Path;

const LAST_USER_FILE: &str = "/var/lib/greetd/last-user";

pub fn list_users(default_user: &str) -> (Vec<String>, usize) {
    let mut users = Vec::new();
    // SAFETY: setpwent/getpwent/endpwent are used solely on the main thread
    // before any worker threads spawn.
    unsafe {
        libc::setpwent();
        loop {
            let pw = libc::getpwent();
            if pw.is_null() {
                break;
            }
            let uid = (*pw).pw_uid;
            if !(1000..65534).contains(&uid) || (*pw).pw_name.is_null() {
                continue;
            }
            let shell = if (*pw).pw_shell.is_null() {
                ""
            } else {
                CStr::from_ptr((*pw).pw_shell).to_str().unwrap_or("")
            };
            if shell.ends_with("/nologin") || shell.ends_with("/false") || shell.is_empty() {
                continue;
            }
            let name = CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
            if !name.is_empty() && !users.contains(&name) {
                users.push(name);
            }
        }
        libc::endpwent();
    }
    if users.is_empty() {
        users.push("root".into());
    }
    let last = std::fs::read_to_string(LAST_USER_FILE).ok().map(|s| s.trim().to_string());
    let idx = (!default_user.is_empty())
        .then(|| users.iter().position(|u| u == default_user))
        .flatten()
        .or_else(|| last.as_deref().and_then(|l| users.iter().position(|u| u == l)))
        .unwrap_or(0);
    (users, idx)
}

pub fn save_last(user: &str) {
    let _ =
        layover_core::greeter::write_atomic_mode(Path::new(LAST_USER_FILE), user.as_bytes(), 0o640);
}
