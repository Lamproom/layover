//! What `layover-lock` and the daemon agree on: the lock file the locker
//! holds for as long as it runs, and the pipe it says "locked" on.
//!
//! The file is held with `flock`, which the kernel lets go of when the
//! locker ends, however it ends. Its text says how far the locker got: its
//! pid alone while it asks the compositor, then `locked` on a second line
//! once the compositor says so. Holding the file is not being locked.

/// The program, and its process name.
pub const PROGRAM: &str = "layover-lock";

/// The environment variable that carries the readiness pipe's descriptor.
pub const STATUS_FD: &str = "LAYOVER_LOCK_STATUS_FD";

/// What the locker writes there once the session is locked.
pub const READY: &str = "locked\n";

/// Whether `lock_command` runs Layover's own locker.
pub fn is_own(lock_command: &[String]) -> bool {
    lock_command.first().is_some_and(|p| p.rsplit('/').next() == Some(PROGRAM))
}

/// The descriptor named by [`STATUS_FD`]: a plain number past stdin, stdout
/// and stderr.
pub fn parse_status_fd(text: &str) -> Option<i32> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|fd| *fd > 2)
}

/// What the readiness pipe has said so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    /// Not a whole line yet.
    Nothing,
    Locked,
    /// Something else: not a word this daemon knows.
    Unknown,
}

pub fn read_status(bytes: &[u8]) -> Said {
    match bytes.iter().position(|b| *b == b'\n') {
        None => Said::Nothing,
        Some(end) if &bytes[..=end] == READY.as_bytes() => Said::Locked,
        Some(_) => Said::Unknown,
    }
}

/// Who holds the lock file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    /// The compositor told it the session is locked.
    pub locked: bool,
}

/// The lock file's text.
pub fn parse_holder(text: &str) -> Option<Holder> {
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok().filter(|p| *p > 0)?;
    Some(Holder { pid, locked: lines.next() == Some("locked") })
}

#[cfg(target_os = "linux")]
pub use file::{LockFile, holder, is_running};

#[cfg(target_os = "linux")]
mod file {
    use super::{Holder, PROGRAM, parse_holder};
    use std::fs::{File, OpenOptions, TryLockError};
    use std::io::{self, Read, Seek, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::Path;

    /// Whether `pid` is a running `layover-lock`, not another program that
    /// got its number since.
    pub fn is_running(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|comm| comm.trim_end() == PROGRAM)
    }

    /// The `layover-lock` that holds the file at `path`, if one does.
    ///
    /// The probe takes a shared lock for an instant, so two probes never
    /// take each other for a locker; the locker itself tries again when one
    /// is in its way.
    pub fn holder(path: &Path) -> Option<Holder> {
        let mut file = File::open(path).ok()?;
        match file.try_lock_shared() {
            Err(TryLockError::WouldBlock) => {}
            _ => return None,
        }
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        parse_holder(&text)
    }

    /// The lock file, held.
    #[derive(Debug)]
    pub struct LockFile(File);

    impl LockFile {
        /// Take the file, or `None` while something else holds it.
        pub fn take(path: &Path) -> io::Result<Option<LockFile>> {
            if let Some(dir) = path.parent() {
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path)?;
            // Without XDG_RUNTIME_DIR it sits in the shared temp folder,
            // where someone else could hold one to keep the lock away.
            // SAFETY: geteuid only reads and can't fail.
            if file.metadata()?.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::other("the lock file belongs to someone else"));
            }
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(e)) => return Err(e),
            }
            let mut lock = LockFile(file);
            lock.write(&format!("{}\n", std::process::id()))?;
            Ok(Some(lock))
        }

        /// The compositor says the session is locked.
        pub fn set_locked(&mut self) -> io::Result<()> {
            self.write(&format!("{}\nlocked\n", std::process::id()))
        }

        /// The session is unlocked; the file itself goes when this does.
        pub fn clear(&mut self) -> io::Result<()> {
            self.write("")
        }

        fn write(&mut self, text: &str) -> io::Result<()> {
            self.0.rewind()?;
            self.0.set_len(0)?;
            self.0.write_all(text.as_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_descriptor_is_a_plain_number_past_stderr() {
        assert_eq!(parse_status_fd("7"), Some(7));
        for bad in ["", "0", "1", "2", "-1", "+7", " 7", "7 ", "x", "99999999999"] {
            assert_eq!(parse_status_fd(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_pipe_is_ready_on_one_whole_word() {
        assert_eq!(read_status(b""), Said::Nothing);
        assert_eq!(read_status(b"lock"), Said::Nothing);
        assert_eq!(read_status(b"locked"), Said::Nothing);
        assert_eq!(read_status(b"locked\n"), Said::Locked);
        assert_eq!(read_status(b"locked\nmore"), Said::Locked);
        assert_eq!(read_status(b"unlocked\n"), Said::Unknown);
    }

    #[test]
    fn the_command_is_ours_by_its_file_name() {
        let cmd = |s: &str| vec![s.to_string()];
        assert!(is_own(&cmd("layover-lock")));
        assert!(is_own(&cmd("~/x/layover-lock")));
        assert!(!is_own(&cmd("hyprlock")));
        assert!(!is_own(&[]));
    }

    #[test]
    fn the_file_says_who_and_how_far() {
        assert_eq!(parse_holder("12\n"), Some(Holder { pid: 12, locked: false }));
        assert_eq!(parse_holder("12\nlocked\n"), Some(Holder { pid: 12, locked: true }));
        assert_eq!(parse_holder(""), None);
        assert_eq!(parse_holder("0\nlocked\n"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_file_is_held_until_it_is_dropped() {
        let dir = std::env::temp_dir().join(format!("layover-lockfile-{}", std::process::id()));
        let path = dir.join("lock.pid");
        assert_eq!(holder(&path), None, "no file");
        let mut held = LockFile::take(&path).unwrap().expect("nobody holds it");
        let me = std::process::id();
        assert_eq!(holder(&path), Some(Holder { pid: me, locked: false }));
        assert!(LockFile::take(&path).unwrap().is_none(), "a second locker gives way");
        held.set_locked().unwrap();
        assert_eq!(holder(&path), Some(Holder { pid: me, locked: true }));
        // A locker that died leaves its text behind but not its hold.
        drop(held);
        assert_eq!(holder(&path), None);
        let mut again = LockFile::take(&path).unwrap().expect("free again");
        assert_eq!(holder(&path), Some(Holder { pid: me, locked: false }), "the old text is gone");
        again.clear().unwrap();
        assert_eq!(holder(&path), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn another_program_with_the_pid_is_not_the_locker() {
        assert!(!is_running(std::process::id()), "this test is not layover-lock");
        assert!(!is_running(u32::MAX));
    }
}
