//! one changing action at a time: Push Manager runs `push-catalog -suspend` beside the daemon,
//! two at once lose updates of enabled-hacks. flock, same file as the Go program: both respect it.

use rustix::fs::OFlags;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// Gone when dropped, or with the process. A started hack does not get it: std opens close-on-exec.
#[derive(Debug)]
pub struct Lock {
    _file: File,
}

#[derive(Debug, PartialEq)]
pub enum LockError {
    Busy,
    Other(String),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            LockError::Busy => "Something else is running in Push Catalog.",
            LockError::Other(why) => why,
        })
    }
}

/// Waits up to `wait` for another one.
pub fn take(push_hack_dir: &Path, wait: Duration) -> Result<Lock, LockError> {
    let other = |path: &Path, e| LockError::Other(format!("{}: {e}", path.display()));
    fs::create_dir_all(push_hack_dir).map_err(|e| other(push_hack_dir, e))?;
    let path = push_hack_dir.join("push-catalog.lock");
    let mut open = OpenOptions::new();
    open.read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o644)
        .custom_flags(OFlags::NONBLOCK.bits() as i32); // a pipe there: do not wait for its other end
    // read-only /data: flock works on a read-only file too, so -resume and -repair still run
    let file = open.open(&path).or_else(|e| {
        let again = open.write(false).create(false).open(&path);
        again.map_err(|_| e)
    });
    let file = file.map_err(|e| other(&path, e))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Lock { _file: file }),
            Err(TryLockError::Error(e)) if e.kind() != ErrorKind::Interrupted => {
                return Err(other(&path, e));
            }
            Err(_) if start.elapsed() >= wait => return Err(LockError::Busy),
            Err(_) => sleep(Duration::from_millis(50)),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;

    /// new empty folder, gone when dropped
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new() -> Folder {
            static N: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "push-catalog-test-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            fs::create_dir(&path).unwrap();
            Folder(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn pipe(path: &Path) {
        assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
    }

    /// With a time limit. What waits for ever ends with the test program.
    #[track_caller]
    pub fn soon<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || done.send(work()));
        let done = wait.recv_timeout(Duration::from_secs(20));
        done.expect("hangs, or has failed above")
    }

    const NOW: Duration = Duration::ZERO;
    const SOON: Duration = Duration::from_secs(5);

    #[test]
    fn second_one_is_busy_until_the_first_is_dropped() {
        let t = Folder::new();
        let dir = t.0.join("not/there/yet");
        let first = take(&dir, NOW).unwrap();
        assert!(dir.join("push-catalog.lock").is_file());
        let start = Instant::now();
        let e = take(&dir, Duration::from_millis(200)).unwrap_err();
        assert_eq!(e, LockError::Busy);
        assert_eq!(e.to_string(), "Something else is running in Push Catalog.");
        assert!(
            start.elapsed() >= Duration::from_millis(200),
            "did not wait"
        );
        drop(first);
        take(&dir, SOON).unwrap();
    }

    // lock_test.go, TestActionWaitsForAShortOne
    #[test]
    fn waits_for_a_short_one() {
        let t = Folder::new();
        let first = take(&t.0, NOW).unwrap();
        std::thread::scope(|s| {
            s.spawn(|| {
                sleep(Duration::from_millis(300));
                drop(first);
            });
            take(&t.0, SOON).unwrap();
        });
    }

    // lock_test.go, TestStartedHackDoesNotHoldTheLock
    #[test]
    fn a_started_hack_does_not_keep_it() {
        let t = Folder::new();
        let lock = take(&t.0, NOW).unwrap();
        let mut hack = Command::new("sleep")
            .arg("30")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        drop(lock);
        let again = take(&t.0, SOON); // not NOW: a test beside this one starts a process too, that has a copy for a moment
        let alive = hack.try_wait().unwrap().is_none();
        hack.kill().unwrap();
        hack.wait().unwrap();
        assert!(alive, "hack is gone, test proves nothing");
        again.unwrap();
    }

    // lock_test.go, TestLockFailureIsShownAndLogged
    #[test]
    fn says_why_there_is_no_lock() {
        let t = Folder::new();
        let file = t.0.join("file");
        fs::write(&file, "").unwrap();
        let LockError::Other(why) = take(&file, SOON).unwrap_err() else {
            panic!("busy")
        };
        assert!(why.contains(file.to_str().unwrap()), "{why}");
    }

    // lock_test.go, TestReadOnlyLockFileStillLocks. chmod stands in for read-only /data, does nothing for root
    #[test]
    fn a_read_only_file_is_enough() {
        use std::os::unix::fs::PermissionsExt;
        let t = Folder::new();
        drop(take(&t.0, NOW).unwrap());
        fs::set_permissions(
            t.0.join("push-catalog.lock"),
            fs::Permissions::from_mode(0o444),
        )
        .unwrap();
        let _first = take(&t.0, SOON).unwrap();
        assert_eq!(take(&t.0, NOW).unwrap_err(), LockError::Busy);
    }

    // not writable: the second try to open it must not wait for a writer. root never gets there
    #[test]
    fn a_pipe_does_not_hold_it_up() {
        use std::os::unix::fs::PermissionsExt;
        let t = Folder::new();
        let file = t.0.join("push-catalog.lock");
        pipe(&file);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        soon(move || drop(take(&t.0, NOW)));
    }

    // same lock as the shell's flock, so the same as Go's
    #[cfg(target_os = "linux")]
    #[test]
    fn flock_of_the_shell_and_ours_see_each_other() {
        use std::io::{BufRead, BufReader};
        let t = Folder::new();
        let file = t.0.join("push-catalog.lock");
        let mut other = Command::new("flock")
            .arg(&file)
            .args(["sh", "-c", "echo held; read x"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        BufReader::new(other.stdout.take().unwrap())
            .read_line(&mut said)
            .unwrap();
        assert_eq!(said, "held\n");
        assert_eq!(take(&t.0, NOW).unwrap_err(), LockError::Busy);
        drop(other.stdin.take()); // read ends
        let _ours = take(&t.0, SOON).unwrap();
        other.wait().unwrap();
        let theirs = Command::new("flock")
            .arg("-n")
            .arg(&file)
            .arg("true")
            .status()
            .unwrap();
        assert_eq!(theirs.code(), Some(1));
    }
}
