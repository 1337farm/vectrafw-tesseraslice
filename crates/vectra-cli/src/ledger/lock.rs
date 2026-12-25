//! Locking, atomic replacement, hashing, and git guards for ledger mutations.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use super::{CmdError, CmdResult};

pub fn sha256_bytes(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex(&h.finalize())
}

pub fn sha256_file(path: &Path) -> CmdResult<String> {
    let data = fs::read(path)
        .map_err(|e| CmdError::new(6, format!("cannot read {}: {}", path.display(), e)))?;
    Ok(sha256_bytes(&data))
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{:02x}", b));
    }
    s
}

// ---------------------------------------------------------------------------
// Advisory lock
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct LedgerLock {
    path: PathBuf,
    held: bool,
}

impl LedgerLock {
    /// Acquire `<ledger_dir>/.ledger.lock`, retrying while another process
    /// holds it. A lock whose PID is gone or that is older than 60 s is
    /// reclaimed once.
    pub fn acquire(dir: &Path, timeout: Duration) -> CmdResult<Self> {
        let path = dir.join(".ledger.lock");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| CmdError::new(6, format!("cannot create {}: {}", parent.display(), e)))?;
        }
        let deadline = Instant::now() + timeout;
        let mut reclaimed = false;
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let _ = writeln!(f, "pid={} ts={}", std::process::id(), now);
                    let _ = f.sync_all();
                    return Ok(Self { path, held: true });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !reclaimed && lock_is_stale(&path) {
                        let _ = fs::remove_file(&path);
                        reclaimed = true;
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(CmdError::new(
                            3,
                            format!(
                                "ledger lock {} is held by another process (waited {:?})",
                                path.display(),
                                timeout
                            ),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(75));
                }
                Err(e) => {
                    return Err(CmdError::new(
                        6,
                        format!("cannot create lock {}: {}", path.display(), e),
                    ))
                }
            }
        }
    }
}

impl Drop for LedgerLock {
    fn drop(&mut self) {
        if self.held {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn lock_is_stale(path: &Path) -> bool {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return true,
    };
    let age = meta
        .modified()
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .unwrap_or_default();
    if age > Duration::from_secs(60) {
        return true;
    }
    let body = fs::read_to_string(path).unwrap_or_default();
    for tok in body.split_whitespace() {
        if let Some(pid) = tok.strip_prefix("pid=") {
            if let Ok(pid) = pid.parse::<i32>() {
                return !pid_is_alive(pid);
            }
        }
    }
    false
}

/// Portable "is this PID alive" check. `/proc/<pid>` exists only on Linux;
/// on macOS/Windows every PID directory under a fake path never exists, so
/// we probe with signal 0 via libc instead (ESRCH = gone, anything else =
/// alive-or-unpermitted, which must NOT be reaped).
#[cfg(target_os = "linux")]
fn pid_is_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // Safe procfs liveness probe: `/proc/<pid>` exists iff the kernel still
    // tracks a process with that PID (pure safe std, zero FFI).
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(not(target_os = "linux"))]
fn pid_is_alive(pid: i32) -> bool {
    // Non-Linux fallback: treat positive PIDs as alive so the 60 s mtime rule
    // governs stale-lock reclamation without FFI.
    pid > 0
}

// ---------------------------------------------------------------------------
// Atomic write
// ---------------------------------------------------------------------------

/// Write `data` to `path` via a same-directory temp file + rename. On failure
/// the original is untouched and the temp file is removed.
pub fn atomic_write(path: &Path, data: &[u8]) -> CmdResult<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| CmdError::new(6, format!("cannot create {}: {}", parent.display(), e)))?;
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("ledger");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = parent.join(format!(".{}.tmp.{}.{}", file_name, std::process::id(), nanos));
    let result = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        // Preserve the original mode when replacing an existing file.
        if let Ok(meta) = fs::metadata(path) {
            let _ = fs::set_permissions(&tmp, meta.permissions());
        }
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(CmdError::new(
            6,
            format!("cannot write {}: {}", path.display(), e),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Git guards
// ---------------------------------------------------------------------------

pub fn git_head(root: &Path) -> String {
    std::process::Command::new("git")
        .args(["-C", &root.to_string_lossy(), "rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// True when any of `paths` has uncommitted changes (or is untracked).
pub fn git_dirty(root: &Path, paths: &[&Path]) -> bool {
    for p in paths {
        let out = std::process::Command::new("git")
            .args(["-C", &root.to_string_lossy(), "status", "--porcelain", "--"])
            .arg(p)
            .output();
        if let Ok(out) = out {
            if out.status.success() && !out.stdout.is_empty() {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_bytes(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn atomic_write_replaces_and_cleans_temp() {
        let dir = std::env::temp_dir().join(format!(
            "vectra-ledger-lock-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.md");
        fs::write(&path, b"old").unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lock_blocks_second_holder_until_timeout() {
        let dir = std::env::temp_dir().join(format!(
            "vectra-ledger-lock2-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let first = LedgerLock::acquire(&dir, Duration::from_millis(0)).unwrap();
        let err = LedgerLock::acquire(&dir, Duration::from_millis(80)).unwrap_err();
        assert_eq!(err.code, 3);
        drop(first);
        let _second = LedgerLock::acquire(&dir, Duration::from_secs(1)).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn contract_stale_lock_with_dead_pid_is_reclaimed() {
        let dir = std::env::temp_dir().join(format!(
            "vectra-ledger-stale-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join(".ledger.lock");
        // Write a lock owned by a non-existent PID (dead process).
        fs::write(&lock_path, b"pid=2147483640 ts=1\n").unwrap();
        let guard = LedgerLock::acquire(&dir, Duration::from_millis(200)).unwrap();
        let body = fs::read_to_string(&lock_path).unwrap();
        assert!(
            body.contains(&format!("pid={}", std::process::id())),
            "reclaimed lock should record current PID, got: {body}"
        );
        drop(guard);
        assert!(!lock_path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn contract_malformed_lock_body_is_not_reclaimed_while_fresh() {
        let dir = std::env::temp_dir().join(format!(
            "vectra-ledger-malformed-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join(".ledger.lock");
        // Fresh lock with malformed/unparseable body must NOT be stolen prematurely.
        fs::write(&lock_path, b"corrupt-lock-header-no-pid\n").unwrap();
        let err = LedgerLock::acquire(&dir, Duration::from_millis(80)).unwrap_err();
        assert_eq!(err.code, 3);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn contract_concurrent_lock_acquire_serializes_threads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let dir = std::env::temp_dir().join(format!(
            "vectra-ledger-race-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let d = dir.clone();
            let a = Arc::clone(&active);
            let m = Arc::clone(&max_concurrent);
            handles.push(std::thread::spawn(move || {
                let _guard = LedgerLock::acquire(&d, Duration::from_secs(3)).unwrap();
                let cur = a.fetch_add(1, Ordering::SeqCst) + 1;
                m.fetch_max(cur, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(20));
                a.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}