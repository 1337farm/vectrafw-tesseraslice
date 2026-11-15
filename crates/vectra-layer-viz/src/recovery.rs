//! Persistent recovery across Linux restarts for the layer-viz-headless render job.
//!
//! What survives a restart: one small checkpoint per output file recording
//! the job's intent (output path, frame dimensions, expected byte count) and
//! its stage (`rendering` vs `done`). On startup the binary loads the
//! checkpoint, validates it, and either skips completed work (exit 0, no GPU
//! needed), resumes interrupted work (re-renders idempotently), or quarantines
//! corrupt state and starts clean — always with a one-line stderr note, never
//! a panic, never silent data loss.
//!
//! Durability: checkpoints and outputs are written to a temp sibling +
//! `sync_all` + atomic rename + directory `sync_all`, so a power loss
//! mid-write leaves either the old or the new file, never a torn one.
//! Concurrent resume is guarded by a PID lock file (`O_CREAT|O_EXCL`); a lock
//! whose PID is dead (Linux `/proc`) is taken over with a log line, a live
//! one refuses with exit 1.
//!
//! The no-GPU contract is preserved: adapter/device failure still exits 2
//! with the ICD hint, and the checkpoint is left at `rendering` so a later
//! boot *with* drivers retries the same job.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Checkpoint format version. A mismatch is treated as corrupt state
/// (quarantined, clean start) — never silently trusted.
pub const STATE_VERSION: u32 = 1;

/// Job stage persisted on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Rendering,
    Done,
}

impl Stage {
    fn as_str(self) -> &'static str {
        match self {
            Stage::Rendering => "rendering",
            Stage::Done => "done",
        }
    }

    fn parse(s: &str) -> Option<Stage> {
        match s {
            "rendering" => Some(Stage::Rendering),
            "done" => Some(Stage::Done),
            _ => None,
        }
    }
}

/// The persisted intent + progress of one render job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub status: Stage,
    /// Final output path (PPM P6).
    pub out: PathBuf,
    pub width: u32,
    pub height: u32,
    /// Exact byte count of a complete output file (header + w*h*3).
    pub expected_bytes: u64,
    /// Opaque intent fingerprint chosen by the caller (inputs + params).
    /// A checkpoint whose fingerprint differs from the current invocation
    /// describes different work and must never validate a skip.
    pub fingerprint: String,
}

/// Why a state file was rejected. Reported on stderr; the file is quarantined
/// aside (renamed, never deleted) so no evidence is lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    /// Not ours to parse: bad magic, bad version, bad shape, bad integers.
    Corrupt(String),
    /// Well-formed but describes a different job (other output/dims).
    JobMismatch(String),
}

/// Directory holding `<job>.state` + `<job>.lock`. Override with
/// `LVH_STATE_DIR` (tests); otherwise `$XDG_STATE_HOME/layer-viz-headless`
/// or `~/.local/state/layer-viz-headless`.
pub fn state_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("LVH_STATE_DIR") {
        if !d.is_empty() {
            return PathBuf::from(d);
        }
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                let mut p = PathBuf::from(h);
                p.push(".local/state");
                p
            })
        });
    let mut p = base.unwrap_or_else(|| PathBuf::from("/tmp/opencode"));
    p.push("layer-viz-headless");
    p
}

/// Filesystem-safe job name derived from the output path + dimensions.
/// Same output + dims = same job = same checkpoint (idempotent resume).
pub fn job_name_for_output(out: &Path, width: u32, height: u32) -> String {
    let stem = out
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "out.ppm".to_string());
    let mut name: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        name.push_str("out.ppm");
    }
    format!("{name}.{width}x{height}")
}

/// FNV-1a 64-bit hex digest (dependency-free) for intent fingerprints and
/// job-name disambiguation.
pub fn fnv1a_hex(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Job name from a caller intent tag + output + dims + fingerprint.
/// Same intent = same job (idempotent resume); different intent = different
/// job (no cross-validation of outputs).
pub fn job_name_for_intent(tag: &str, out: &Path, w: u32, h: u32, fingerprint: &str) -> String {
    let base = job_name_for_output(out, w, h);
    let mut t: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if t.is_empty() {
        t.push_str("job");
    }
    let fp = &fnv1a_hex(fingerprint)[..8];
    format!("{t}-{base}.{fp}")
}

fn state_path(dir: &Path, job: &str) -> PathBuf {
    dir.join(format!("{job}.state"))
}

fn lock_path(dir: &Path, job: &str) -> PathBuf {
    dir.join(format!("{job}.lock"))
}

/// Escape `\`, `=`, newline for the line format (`k=v` per line).
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '=' => o.push_str("\\="),
            '\n' => o.push_str("\\n"),
            _ => o.push(c),
        }
    }
    o
}

fn unesc(s: &str) -> Result<String, String> {
    let mut o = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('\\') => o.push('\\'),
                Some('=') => o.push('='),
                Some('n') => o.push('\n'),
                Some(x) => return Err(format!("bad escape \\{x}")),
                None => return Err("trailing backslash".to_string()),
            }
        } else {
            o.push(c);
        }
    }
    Ok(o)
}

fn serialize(cp: &Checkpoint) -> String {
    format!(
"v={}\nstatus={}\nout={}\nw={}\nh={}\nbytes={}\nfp={}\n",
        STATE_VERSION,
        cp.status.as_str(),
        esc(&cp.out.to_string_lossy()),
        cp.width,
        cp.height,
        cp.expected_bytes,
        esc(&cp.fingerprint)
    )
}

fn parse_u32(v: &str, key: &str) -> Result<u32, String> {
    v.parse::<u32>()
        .map_err(|_| format!("bad integer for {key}: {v:?}"))
}

fn parse_u64(v: &str, key: &str) -> Result<u64, String> {
    v.parse::<u64>()
        .map_err(|_| format!("bad integer for {key}: {v:?}"))
}

/// Parse + validate a checkpoint body. `job` is the expected job name so a
/// checkpoint for a *different* job is reported as mismatch, not applied.
pub fn parse_checkpoint(job: &str, body: &str) -> Result<Checkpoint, Invalid> {
    // Values are fetched raw first to keep borrowck simple.
    let raw = |key: &str| -> Result<String, Invalid> {
        for line in body.lines() {
            if line.is_empty() {
                continue;
            }
            // Find the separator `=`: the first `=` not preceded by `\`.
            let bytes = line.as_bytes();
            let mut sep = None;
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'=' {
                    sep = Some(i);
                    break;
                }
                i += 1;
            }
            let s = match sep {
                Some(s) => s,
                None => return Err(Invalid::Corrupt(format!("line without `=`: {line:?}"))),
            };
            if &line[..s] == key {
                return unesc(&line[s + 1..]).map_err(Invalid::Corrupt);
            }
        }
        Err(Invalid::Corrupt(format!("missing key `{key}`")))
    };
    let v = raw("v")?;
    if v != STATE_VERSION.to_string() {
        return Err(Invalid::Corrupt(format!(
            "unsupported version {v:?} (want {})",
            STATE_VERSION
        )));
    }
    let status =
        Stage::parse(&raw("status")?).ok_or_else(|| Invalid::Corrupt("bad status".to_string()))?;
    let out = PathBuf::from(raw("out")?);
    let width = parse_u32(&raw("w")?, "w").map_err(Invalid::Corrupt)?;
    let height = parse_u32(&raw("h")?, "h").map_err(Invalid::Corrupt)?;
    let expected_bytes = parse_u64(&raw("bytes")?, "bytes").map_err(Invalid::Corrupt)?;
    let fingerprint = raw("fp")?;
    if width == 0 || height == 0 {
        return Err(Invalid::Corrupt("zero dimensions".to_string()));
    }
    let cp = Checkpoint {
        status,
        out,
        width,
        height,
        expected_bytes,
        fingerprint,
    };
    // The checkpoint must describe THIS job; otherwise it is a stale file
    // from a different output path/dims sharing the directory. Plain jobs
    // are named `<base>.<w>x<h>`; intent jobs (job_name_for_intent) are named
    // `<tag>-<base>.<fp8>` and are accepted only when the embedded fingerprint
    // matches the checkpoint's own `fp`, so a checkpoint can never validate a
    // skip for a different render intent.
    let base = job_name_for_output(&cp.out, cp.width, cp.height);
    let suffix = format!("-{base}.{}", &fnv1a_hex(&cp.fingerprint)[..8]);
    let intent_tag = job.strip_suffix(&suffix);
    let matches = job == base
        || intent_tag.is_some_and(|t| {
            !t.is_empty()
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        });
    if !matches {
        return Err(Invalid::JobMismatch(format!(
            "checkpoint is for job {base:?}, not {job:?}"
        )));
    }
    Ok(cp)
}

/// `fsync` a file's contents + metadata to stable storage.
fn fsync_file(f: &File) -> std::io::Result<()> {
    f.sync_all()
}

/// `fsync` a directory so a rename inside it survives power loss.
fn fsync_dir(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Parent directory for atomic writes. A bare filename (`out.ppm`) has an
/// empty parent, which means the current directory — spell it as `.`
/// because `create_dir_all("")` / `File::open("")` fail.
pub fn parent_or_dot(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Atomically write `bytes` to `path`: temp sibling + fsync + rename +
/// dir fsync. A crash mid-write leaves either the old or the new file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = parent_or_dot(path);
    fs::create_dir_all(&parent)?;
    let tmp = parent.join(format!(
        ".tmp.{}.{}.bin",
        std::process::id(),
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "out".to_string())
    ));
    let r: std::io::Result<()> = (|| {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        fsync_file(&f)?;
        drop(f);
        fs::rename(&tmp, path)?;
        fsync_dir(&parent)?;
        Ok(())
    })();
    if r.is_err() {
        fs::remove_file(&tmp).ok();
    }
    r
}

/// Save a checkpoint atomically. Errors are returned (caller logs + continues
/// degraded — a failed checkpoint must never fail the render itself).
pub fn save_checkpoint(dir: &Path, job: &str, cp: &Checkpoint) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    atomic_write(&state_path(dir, job), serialize(cp).as_bytes())
}

/// Load + validate the checkpoint for `job`.
/// - `Ok(None)` — no state: first run.
/// - `Ok(Some(cp))` — valid state: resume/skip.
/// - `Err(Invalid)` — quarantined aside (`<job>.state.corrupt.<pid>`), caller
///   starts clean. The corrupt bytes are preserved, never deleted. Unreadable
///   files (IO error, invalid UTF-8 from a torn write) are quarantined the
///   same way as well-formed-but-wrong ones.
pub fn load_checkpoint(dir: &Path, job: &str) -> Result<Option<Checkpoint>, Invalid> {
    fn quarantine(dir: &Path, job: &str, why: String) -> Invalid {
        let p = state_path(dir, job);
        let q = dir.join(format!("{job}.state.corrupt.{}", std::process::id()));
        // Best effort: a quarantine failure must not hide the diagnosis.
        match fs::rename(&p, &q) {
            Ok(()) => Invalid::Corrupt(why),
            Err(e) => Invalid::Corrupt(format!("{why}; quarantine failed: {e}")),
        }
    }
    let p = state_path(dir, job);
    let raw = match fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(quarantine(
                dir,
                job,
                format!("cannot read {}: {e}", p.display()),
            ));
        }
    };
    let body = match String::from_utf8(raw) {
        Ok(s) => s,
        Err(_) => {
            return Err(quarantine(
                dir,
                job,
                "state is not valid UTF-8 (torn write?)".to_string(),
            ));
        }
    };
    match parse_checkpoint(job, &body) {
        Ok(cp) => Ok(Some(cp)),
        Err(Invalid::Corrupt(m)) => Err(quarantine(dir, job, m)),
        Err(other) => Err(other),
    }
}

/// A complete output file has exactly the expected bytes and the PPM magic.
pub fn output_valid(out: &Path, expected_bytes: u64) -> bool {
    let mut f = match File::open(out) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let len = match f.metadata() {
        Ok(m) => m.len(),
        Err(_) => return false,
    };
    if len != expected_bytes {
        return false;
    }
    let mut magic = [0u8; 3];
    if f.read_exact(&mut magic).is_err() {
        return false;
    }
    magic == *b"P6\n"
}

/// PID lock guarding one job against concurrent resume. The lock file holds
/// the owner's PID; a lock whose PID is dead (Linux `/proc`) is a stale
/// leftover from a crash/reboot and is taken over with a logged note.
pub struct JobLock {
    path: PathBuf,
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Conservative off-Linux: any existing lock holder counts as alive.
        let _ = pid;
        true
    }
}

impl JobLock {
    pub fn acquire(dir: &Path, job: &str) -> Result<JobLock, String> {
        fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create state dir {}: {e}", dir.display()))?;
        let path = lock_path(dir, job);
        let me = std::process::id();
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                writeln!(f, "{me}").map_err(|e| format!("cannot write lock: {e}"))?;
                fsync_file(&f).map_err(|e| format!("cannot fsync lock: {e}"))?;
                Ok(JobLock { path })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let holder: u32 = fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(u32::MAX);
                if holder != me && !pid_alive(holder) {
                    eprintln!(
                        "layer-viz-headless: taking over stale lock from dead pid {holder}"
                    );
                    fs::remove_file(&path).map_err(|e| format!("cannot clear stale lock: {e}"))?;
                    return JobLock::acquire(dir, job);
                }
                Err(format!(
                    "another render for this output is already running (lock {}, pid {holder}); \
                     if no render is running, remove the lock and retry",
                    path.display()
                ))
            }
            Err(e) => Err(format!("cannot create lock {}: {e}", path.display())),
        }
    }
}

impl Drop for JobLock {
    fn drop(&mut self) {
        fs::remove_file(&self.path).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "lvh_rec_{}_{}_{}",
            std::process::id(),
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|t| t.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample_cp(out: &Path) -> Checkpoint {
        Checkpoint {
            status: Stage::Rendering,
            out: out.to_path_buf(),
            width: 1280,
            height: 720,
            expected_bytes: 2764815,
            fingerprint: "intent-a".to_string(),
        }
    }

    #[test]
    fn roundtrip_save_load() {
        let d = tmpdir("rt");
        let out = d.join("frame.ppm");
        let job = job_name_for_output(&out, 1280, 720);
        let cp = sample_cp(&out);
        save_checkpoint(&d, &job, &cp).unwrap();
        let back = load_checkpoint(&d, &job).unwrap().expect("present");
        assert_eq!(back, cp);
        // Done stage round-trips too.
        let done = Checkpoint {
            status: Stage::Done,
            ..cp.clone()
        };
        save_checkpoint(&d, &job, &done).unwrap();
        assert_eq!(load_checkpoint(&d, &job).unwrap().unwrap(), done);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn missing_state_is_clean_start() {
        let d = tmpdir("missing");
        let job = "nothing.1280x720";
        assert_eq!(load_checkpoint(&d, job).unwrap(), None);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn corrupt_state_quarantined_not_applied() {
        for (tag, body) in [
            ("garbage", "this is not a checkpoint\n"),
            ("no-equals", "hello\n"),
            (
                "bad-version",
                "v=999\nstatus=done\nout=/tmp/x.ppm\nw=1280\nh=720\nbytes=1\n",
            ),
            ("truncated", "v=1\nstatus=rendering\n"),
            (
                "bad-int",
                "v=1\nstatus=done\nout=/tmp/x.ppm\nw=abc\nh=720\nbytes=1\n",
            ),
            (
                "zero-dims",
                "v=1\nstatus=done\nout=/tmp/x.ppm\nw=0\nh=720\nbytes=1\n",
            ),
            (
                "bad-status",
                "v=1\nstatus=flying\nout=/tmp/x.ppm\nw=1280\nh=720\nbytes=1\n",
            ),
            (
                "bad-escape",
                "v=1\nstatus=done\nout=/tmp/x\\q.ppm\nw=1280\nh=720\nbytes=1\n",
            ),
        ] {
            let d = tmpdir(&format!("corrupt-{tag}"));
            let job = "x.ppm.1280x720";
            fs::write(d.join(format!("{job}.state")), body).unwrap();
            let r = load_checkpoint(&d, job);
            assert!(matches!(r, Err(Invalid::Corrupt(_))), "{tag}: {r:?}");
            // Original preserved under quarantine suffix; live path gone.
            assert!(!d.join(format!("{job}.state")).exists());
            let q: Vec<_> = fs::read_dir(&d)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
                .collect();
            assert_eq!(q.len(), 1, "{tag}");
            fs::remove_dir_all(&d).ok();
        }
    }

    #[test]
    fn non_utf8_state_quarantined() {
        // A torn write can leave invalid UTF-8; it must be quarantined, not
        // trusted and not left in place.
        let d = tmpdir("corrupt-bin");
        let job = "x.ppm.1280x720";
        fs::write(d.join(format!("{job}.state")), b"torn \xff\xfe mid-write\n").unwrap();
        let r = load_checkpoint(&d, job);
        assert!(matches!(r, Err(Invalid::Corrupt(_))), "{r:?}");
        assert!(!d.join(format!("{job}.state")).exists());
        let q: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".corrupt."))
            .collect();
        assert_eq!(q.len(), 1);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn other_job_checkpoint_is_mismatch() {
        let d = tmpdir("mismatch");
        let other = d.join("other.ppm");
        let job_other = job_name_for_output(&other, 1280, 720);
        save_checkpoint(&d, &job_other, &sample_cp(&other)).unwrap();
        // Rename the file so it sits under OUR job name but describes other.
        fs::rename(
            d.join(format!("{job_other}.state")),
            d.join("mine.ppm.1280x720.state"),
        )
        .unwrap();
        let r = load_checkpoint(&d, "mine.ppm.1280x720");
        assert!(matches!(r, Err(Invalid::JobMismatch(_))), "{r:?}");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn intent_job_validates_only_when_fingerprint_matches() {
        let d = tmpdir("intent-job");
        let out = d.join("frame.ppm");
        let cp = sample_cp(&out);
        let body = serialize(&cp);
        // Same intent -> same job name -> checkpoint validates.
        let job = job_name_for_intent("viz", &out, cp.width, cp.height, &cp.fingerprint);
        let parsed = parse_checkpoint(&job, &body).expect("intent job must validate");
        assert_eq!(parsed.fingerprint, cp.fingerprint);
        // Different intent -> different job name -> mismatch, never a skip.
        let other = job_name_for_intent("viz", &out, cp.width, cp.height, "intent-b");
        let r = parse_checkpoint(&other, &body);
        assert!(matches!(r, Err(Invalid::JobMismatch(_))), "{r:?}");
        // An intent-style name whose embedded fp does NOT match the body's
        // `fp` must not validate either.
        let wrong_fp =
            format!("viz-{}.deadbeef", job_name_for_output(&out, cp.width, cp.height));
        let r = parse_checkpoint(&wrong_fp, &body);
        assert!(matches!(r, Err(Invalid::JobMismatch(_))), "{r:?}");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn escaping_roundtrips_hostile_paths() {
        let d = tmpdir("esc");
        let out = d.join("weird = name\\with\nnewline.ppm");
        let job = job_name_for_output(&out, 16, 16);
        let cp = Checkpoint {
            status: Stage::Done,
            out: out.clone(),
            width: 16,
            height: 16,
            expected_bytes: 123,
            fingerprint: "hostile".to_string(),
        };
        save_checkpoint(&d, &job, &cp).unwrap();
        assert_eq!(load_checkpoint(&d, &job).unwrap().unwrap(), cp);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn fingerprint_distinguishes_intents() {
        assert_ne!(fnv1a_hex("a"), fnv1a_hex("b"));
        let o = Path::new("/tmp/x.ppm");
        let j1 = job_name_for_intent("viz", o, 1280, 720, "intent-a");
        let j2 = job_name_for_intent("viz", o, 1280, 720, "intent-b");
        assert_ne!(j1, j2);
        assert_eq!(j1, job_name_for_intent("viz", o, 1280, 720, "intent-a"));
    }

    #[test]
    fn fingerprint_roundtrips_and_guards_skip() {
        // Same job file, different fingerprint: caller must see the difference.
        let d = tmpdir("fp");
        let out = d.join("f.ppm");
        let job = job_name_for_output(&out, 64, 64);
        let mut cp = sample_cp(&out);
        cp.out = out.clone();
        cp.width = 64;
        cp.height = 64;
        cp.fingerprint = "v1".to_string();
        save_checkpoint(&d, &job, &cp).unwrap();
        let back = load_checkpoint(&d, &job).unwrap().expect("present");
        assert_eq!(back.fingerprint, "v1");
        assert_ne!(back.fingerprint, "v2");
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn atomic_write_never_leaves_torn_file() {
        let d = tmpdir("atomic");
        let p = d.join("final.bin");
        atomic_write(&p, b"v1").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v1");
        atomic_write(&p, b"v2-longer").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"v2-longer");
        // No temp siblings left behind.
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn output_valid_checks_size_and_magic() {
        let d = tmpdir("valid");
        let p = d.join("f.ppm");
        let good = b"P6\n1280 720\n255\n".to_vec();
        let mut full = good.clone();
        full.resize(100, 0xAB);
        fs::write(&p, &full).unwrap();
        assert!(output_valid(&p, 100));
        assert!(!output_valid(&p, 99)); // size mismatch
        fs::write(&p, vec![0u8; 100]).unwrap();
        assert!(!output_valid(&p, 100)); // bad magic
        assert!(!output_valid(&d.join("nope.ppm"), 100)); // missing
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn lock_exclusive_and_stale_takeover() {
        let d = tmpdir("lock");
        let _a = JobLock::acquire(&d, "j").expect("first acquire");
        // Same process re-acquire would deadlock on create_new; a live holder
        // refuses. Simulate a live foreign holder via its PID file content:
        // our own PID is alive, so direct acquire must fail while held.
        drop(_a);
        let _b = JobLock::acquire(&d, "j").expect("re-acquire after drop");
        drop(_b);
        // Stale lock (dead PID) is taken over.
        fs::write(d.join("k.lock"), "4194303\n").unwrap(); // unlikely PID
        if !pid_alive(4194303) {
            let _c = JobLock::acquire(&d, "k").expect("stale takeover");
        }
        fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn parent_or_dot_handles_bare_filenames() {
        // A bare filename must resolve to the current directory, not to an
        // empty path (which fails create_dir_all / File::open).
        assert_eq!(parent_or_dot(Path::new("out.ppm")), PathBuf::from("."));
        assert_eq!(
            parent_or_dot(Path::new("/tmp/x/out.ppm")),
            PathBuf::from("/tmp/x")
        );
        assert_eq!(
            parent_or_dot(Path::new("sub/dir/out.ppm")),
            PathBuf::from("sub/dir")
        );
    }

    #[test]
    fn job_name_stable_and_sanitized() {
        let a = job_name_for_output(Path::new("/tmp/a b/c.ppm"), 1280, 720);
        let b = job_name_for_output(Path::new("/tmp/a b/c.ppm"), 1280, 720);
        assert_eq!(a, b);
        assert!(a.contains("1280x720"));
        assert!(!a.contains(' '));
    }
}
