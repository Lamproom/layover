//! The daemon log: `$LAYOVER_STATE_DIR/daemon.log`, rolled over at 1 MB.

use layover_core::paths;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::process::Stdio;

const ROLL_AT: u64 = 1 << 20;

fn open() -> Option<File> {
    let path = paths::log_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > ROLL_AT) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    OpenOptions::new().create(true).append(true).open(path).ok()
}

/// Keep both files bounded: called now and then, since a lock or a saver
/// that writes a lot holds its file open across a roll.
pub fn trim() {
    let path = paths::log_file();
    drop(open());
    let old = path.with_extension("log.old");
    if std::fs::metadata(&old).is_ok_and(|m| m.len() > 2 * ROLL_AT) {
        let _ = keep_tail(&old, ROLL_AT);
    }
}

/// Cut `path` down to its last `keep` bytes, in place: whoever appends to it
/// goes on doing so.
fn keep_tail(path: &std::path::Path, keep: u64) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = OpenOptions::new().read(true).append(true).open(path)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(keep)))?;
    let mut tail = Vec::new();
    (&mut f).take(keep).read_to_end(&mut tail)?;
    f.set_len(0)?;
    f.write_all(&tail)
}

/// Local time of a Unix second as `14:02:11`.
pub fn clock_at(unix: u64) -> String {
    // SAFETY: localtime_r writes only into our own struct.
    unsafe {
        let t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

/// The Unix second of the local midnight that starts the day `unix` falls
/// in.
pub fn midnight_at(unix: u64) -> u64 {
    // SAFETY: localtime_r writes only into our own struct.
    unsafe {
        let t = unix as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        unix.saturating_sub((tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec) as u64)
    }
}

/// Local time as `2026-11-20 14:02:11`.
pub fn stamp() -> String {
    // SAFETY: time and localtime_r write only into our own struct.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

pub fn log(msg: &str) {
    let line = format!("{} {msg}", stamp());
    eprintln!("{line}");
    if let Some(mut f) = open() {
        let _ = writeln!(f, "{line}");
    }
}

/// Where a child's stdout and stderr go: the log, else nowhere.
pub fn child_output() -> (Stdio, Stdio) {
    match (open(), open()) {
        (Some(a), Some(b)) => (Stdio::from(a), Stdio::from(b)),
        _ => (Stdio::null(), Stdio::null()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_keeps_its_end_and_its_writer() {
        let path = std::env::temp_dir().join(format!("layover-log-{}", std::process::id()));
        let mut child = OpenOptions::new().create(true).append(true).open(&path).unwrap();
        child.write_all(b"0123456789").unwrap();
        keep_tail(&path, 4).unwrap();
        child.write_all(b"ab").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"6789ab");
        std::fs::remove_file(&path).unwrap();
    }
}
