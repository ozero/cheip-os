use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::Path;

pub const DEFAULT_LOCK_PATH: &str = "/run/cheip-phone.lock";

/// Exclusive flock guard shared with `cheip-sleep`.
/// While held, the phone stays awake (registration, refresh, ringing, dialing, active call).
/// Automatically released on drop or if the process exits/crashes.
pub struct SleepLock {
    _file: File,
}

impl SleepLock {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).read(true).write(true).open(path)?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { _file: file })
    }
}

/// Seconds since boot including time spent in s2idle/suspend (`CLOCK_BOOTTIME`).
/// Unlike `Instant` (`CLOCK_MONOTONIC`), this advances during sleep so registration
/// expiry is tracked accurately across hours of s2idle.
pub fn boottime_secs() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) };
    if rc != 0 {
        return 0.0;
    }
    ts.tv_sec as f64 + (ts.tv_nsec as f64) * 1e-9
}

/// Keep the daemon's pages in RAM so slow SD card paging never delays an incoming call.
pub fn lock_memory() -> bool {
    unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn boottime_advances() {
        let a = boottime_secs();
        assert!(a > 0.0);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = boottime_secs();
        assert!(b >= a + 0.01);
    }

    #[test]
    fn flock_blocks_shared_nonblocking_probe_like_cheip_sleep() {
        let path = std::env::temp_dir().join(format!("cheip-phone-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let guard = SleepLock::acquire(&path).expect("acquire lock");
        // cheip-sleep probes with `flock -s -n "$CALL" true`
        let locked = Command::new("flock")
            .args(["-s", "-n", path.to_str().unwrap(), "true"])
            .status()
            .expect("run flock");
        assert!(!locked.success(), "lock should block shared flock");
        drop(guard);
        let unlocked = Command::new("flock")
            .args(["-s", "-n", path.to_str().unwrap(), "true"])
            .status()
            .expect("run flock");
        assert!(unlocked.success(), "lock should be released on drop");
        let _ = std::fs::remove_file(&path);
    }
}
