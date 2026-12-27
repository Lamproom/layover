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
    let ready = READY.as_bytes();
    if bytes.starts_with(ready) {
        Said::Locked
    } else if ready.starts_with(bytes) {
        Said::Nothing
    } else {
        // No later byte can make it the word.
        Said::Unknown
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
pub use file::{LockFile, holder, is_running, running_holder};

/// Whether a `/proc/<pid>/status` is that of a live `layover-lock` running as
/// `uid`. One that ended keeps its name until its parent collects it, and
/// holds nothing.
#[cfg(target_os = "linux")]
fn is_live_locker(status: &str, uid: u32) -> bool {
    let field = |name: &str| {
        status.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')).map(str::trim)
    };
    // Real, effective, saved and filesystem.
    let effective = field("Uid").and_then(|u| u.split_whitespace().nth(1)?.parse().ok());
    field("Name") == Some(PROGRAM)
        && field("State").is_some_and(|s| !s.starts_with(['Z', 'X']))
        && effective == Some(uid)
}

#[cfg(target_os = "linux")]
mod file {
    use super::{Holder, is_live_locker, parse_holder};
    use std::fs::{File, Metadata, OpenOptions, TryLockError};
    use std::io::{self, Read, Seek, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::path::Path;

    /// The user this runs as.
    fn our_uid() -> u32 {
        // SAFETY: geteuid only reads and can't fail.
        unsafe { libc::geteuid() }
    }

    /// Whether `m` belongs to the user this runs as.
    fn is_ours(m: &Metadata) -> bool {
        m.uid() == our_uid()
    }

    /// Whether `pid` is a running `layover-lock` of this user's, not another
    /// program that got its number since.
    pub fn is_running(pid: u32) -> bool {
        // All from one read, so the answers are about one process. The file's
        // owner says nothing: it is root, since the locker is not dumpable.
        std::fs::read_to_string(format!("/proc/{pid}/status"))
            .is_ok_and(|s| is_live_locker(&s, our_uid()))
    }

    /// The [`holder`] of the file at `path`, if it is a running
    /// `layover-lock`.
    pub fn running_holder(path: &Path) -> Option<Holder> {
        holder(path).filter(|h| is_running(h.pid))
    }

    /// The most of the lock file that is read: more than a pid and `locked`
    /// ever take.
    const TEXT_MAX: u64 = 64;

    /// Who the file at `path` says holds it, if something does. A file or a
    /// folder [`LockFile::take`] would refuse says nothing.
    ///
    /// The probe takes a shared lock for an instant, so two probes never
    /// take each other for a locker; the locker itself tries again when one
    /// is in its way.
    pub fn holder(path: &Path) -> Option<Holder> {
        if let Some(dir) = path.parent() {
            check_dir(dir).ok()?;
        }
        // Never waits: a FIFO there would, for someone to write.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        if !file.metadata().is_ok_and(|m| m.is_file() && is_ours(&m)) {
            return None;
        }
        match file.try_lock_shared() {
            Err(TryLockError::WouldBlock) => {}
            _ => return None,
        }
        let mut text = String::new();
        file.take(TEXT_MAX).read_to_string(&mut text).ok()?;
        parse_holder(&text)
    }

    /// Refuse a folder where someone else could swap the lock file. Without
    /// XDG_RUNTIME_DIR it is in the shared temp folder, under a name anyone
    /// can take first, with a link too.
    fn check_dir(dir: &Path) -> io::Result<()> {
        let m = std::fs::metadata(dir)?;
        if !is_ours(&std::fs::symlink_metadata(dir)?) || !is_ours(&m) {
            return Err(io::Error::other("its folder belongs to someone else"));
        }
        if m.mode() & 0o022 != 0 {
            return Err(io::Error::other("others can write to its folder"));
        }
        Ok(())
    }

    /// The lock file, held.
    #[derive(Debug)]
    pub struct LockFile(File);

    impl LockFile {
        /// Take the file, or `None` while something else holds it.
        pub fn take(path: &Path) -> io::Result<Option<LockFile>> {
            if let Some(dir) = path.parent() {
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
                check_dir(dir)?;
            }
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            let m = file.metadata()?;
            if !m.is_file() {
                return Err(io::Error::other("the lock file is not a plain file"));
            }
            if !is_ours(&m) {
                return Err(io::Error::other("the lock file belongs to someone else"));
            }
            match file.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(e)) => return Err(e),
            }
            let mut lock = LockFile(file);
            // Empty first, unlike any later change: written over the text of
            // a locker that died, this pid could stand above its `locked`.
            lock.clear()?;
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

        /// Written over the old text and only then cut to length, so a
        /// reader never finds the file empty in between.
        fn write(&mut self, text: &str) -> io::Result<()> {
            self.0.rewind()?;
            self.0.write_all(text.as_bytes())?;
            self.0.set_len(text.len() as u64)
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
        assert_eq!(read_status(b"lockes"), Said::Unknown, "without waiting for the line to end");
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
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("layover-lockfile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_change_never_shows_an_empty_file() {
        let dir = scratch("rewrite");
        let path = dir.join("lock.pid");
        let mut held = LockFile::take(&path).unwrap().unwrap();
        held.set_locked().unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                let mut missed = 0;
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    missed += u32::from(!holder(&path).is_some_and(|h| h.locked));
                }
                missed
            });
            for _ in 0..20_000 {
                held.set_locked().unwrap();
            }
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(reader.join().unwrap(), 0);
        });
        held.clear().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_a_fifo_or_an_open_folder_is_refused() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = scratch("refused");
        let path = dir.join("lock.pid");
        let real = dir.join("real");
        let _held = LockFile::take(&real).unwrap().unwrap();
        symlink(&real, &path).unwrap();
        assert!(holder(&real).is_some());
        assert_eq!(holder(&path), None, "not through a link");
        assert!(LockFile::take(&path).is_err());
        std::fs::remove_file(&path).unwrap();

        let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a path of our own, for the length of the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert_eq!(holder(&path), None, "and without waiting for a writer");
        assert!(LockFile::take(&path).is_err());
        std::fs::remove_file(&path).unwrap();

        let chmod = |mode| {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        chmod(0o770);
        assert!(LockFile::take(&path).is_err());
        assert!(!path.exists());
        assert_eq!(holder(&real), None, "others could have put it there");
        chmod(0o755);
        assert!(holder(&real).is_some());
        assert!(LockFile::take(&path).unwrap().is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_start_of_an_oversized_file_is_read() {
        let dir = scratch("oversized");
        let path = dir.join("lock.pid");
        let _held = LockFile::take(&path).unwrap().unwrap();
        // Not UTF-8 past the bound: reading that far would fail.
        let mut text = b"12\nlocked\n".to_vec();
        text.resize(64, b' ');
        text.resize(4096, 0xff);
        std::fs::write(&path, &text).unwrap();
        assert_eq!(holder(&path), Some(Holder { pid: 12, locked: true }));
        std::fs::write(&path, [b'1'; 4096]).unwrap();
        assert_eq!(holder(&path), None, "no pid is that long");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_locker_that_ended_is_not_running() {
        let status = |name: &str, state: &str| {
            format!(
                "Name:\t{name}\nUmask:\t0022\nState:\t{state}\nTgid:\t12\n\
                 Uid:\t1000\t1001\t1002\t1003\nGid:\t100\t100\t100\t100\n"
            )
        };
        let live = |name: &str, state: &str| is_live_locker(&status(name, state), 1001);
        assert!(live("layover-lock", "S (sleeping)"));
        assert!(live("layover-lock", "R (running)"));
        assert!(!live("layover-lock", "Z (zombie)"));
        assert!(!live("layover-lock", "X (dead)"));
        assert!(!live("layover-lock2", "S (sleeping)"));
        assert!(!live("layover", "S (sleeping)"));
        assert!(!is_live_locker("", 1001));
        for other in [0, 1000, 1002, 1003] {
            let status = status("layover-lock", "S (sleeping)");
            assert!(!is_live_locker(&status, other), "{other} is not its effective user");
        }
        assert!(!is_live_locker("Name:\tlayover-lock\nState:\tS (sleeping)\n", 0), "no user");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_file_is_held_until_it_is_dropped() {
        let dir = scratch("held");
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
