//! Common test utilities, mock generators, and verification assertions for E2E tests.

use std::path::{Path, PathBuf};
use std::process::Command;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Returns the absolute path to the workspace root directory.
///
/// Prefers the **compile-time** `CARGO_MANIFEST_DIR` (baked in by cargo via
/// `env!`), so resolution is independent of the process's current working
/// directory even when the test binary is executed directly. Falls back to
/// the runtime env var, then to the cwd, for non-cargo invocations.
pub fn workspace_root() -> PathBuf {
    let manifest = option_env!("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var("CARGO_MANIFEST_DIR").ok().map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    if manifest.ends_with("tests") {
        if let Some(parent) = manifest.parent() {
            return parent.to_path_buf();
        }
    }
    manifest
}

/// Returns the absolute path to the synthetic calibration cube fixture.
pub fn calibration_cube_fixture_path() -> PathBuf {
    workspace_root().join("tests/fixtures/calibration_cube.stl")
}

/// Constructs a synthetic `VectraIrQuinticSplinePacket` with known polynomial coefficients.
pub fn create_test_spline_packet(
    duration_ticks: u32,
    poly_x: [f32; 6],
    poly_y: [f32; 6],
    poly_z: [f32; 6],
) -> VectraIrQuinticSplinePacket {
    let mut pkt = VectraIrQuinticSplinePacket {
        duration_ticks,
        poly_x,
        poly_y,
        poly_z,
        area_poly: [0.20, 0.0, 0.0, 0.0],
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: vectra_core::vectra_ir::FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    pkt.seal();
    pkt
}

/// Evaluates Horner's method for second derivative:
/// d2P/du2(u) = ((20*c5*u + 12*c4)*u + 6*c3)*u + 2*c2
pub fn analytical_spline_derivative2(poly: &[f32; 6], u: f32) -> f32 {
    ((20.0 * poly[5] * u + 12.0 * poly[4]) * u + 6.0 * poly[3]) * u + 2.0 * poly[2]
}

/// Evaluates full reference trajectory acceleration in physical mm/s^2:
/// q_ddot_ref(t) = (1 / (T_ticks * 0.00025)^2) * (d2P/du2(u))
pub fn analytical_trajectory_acceleration(duration_ticks: u32, poly: &[f32; 6], u: f32) -> f32 {
    let t_sec = (duration_ticks as f32) * 0.000250;
    let inv_t2 = 1.0 / (t_sec * t_sec);
    analytical_spline_derivative2(poly, u) * inv_t2
}

/// Evaluates exact 20 ms (80 control ticks at 4 kHz) Hann window raised-cosine crossfade factor
/// by invoking the production ProactiveKinodynamicController implementation.
pub fn analytical_hann_crossfade_weight(m: usize, total_ticks: usize) -> f32 {
    vectra_motion::proactive_controller::ProactiveKinodynamicController::hann_crossfade_weight(
        m,
        total_ticks,
    )
}

/// Executes a CLI command using `cargo run -p vectra-cli -- <args>` from workspace root.
pub fn run_vectra_cli(args: &[&str]) -> (bool, String, String) {
    let bin_path = workspace_root().join("target/debug/vectra-cli");
    let mut cmd = if bin_path.exists() {
        let mut c = Command::new(bin_path);
        c.current_dir(workspace_root());
        c.args(args);
        c
    } else {
        let mut c = Command::new("cargo");
        c.current_dir(workspace_root());
        c.arg("run");
        c.arg("-p");
        c.arg("vectra-cli");
        c.arg("--");
        c.args(args);
        c
    };

    let output = cmd.output();

    match output {
        Ok(out) => {
            let success = out.status.success();
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let raw_stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let clean_stderr = raw_stderr
                .lines()
                .filter(|line| {
                    let trimmed = line.trim();
                    !trimmed.starts_with("Finished ")
                        && !trimmed.starts_with("Running ")
                        && !trimmed.starts_with("Compiling ")
                        && !trimmed.starts_with("Blocking waiting for file lock")
                })
                .collect::<std::vec::Vec<_>>()
                .join("\n");
            (success, stdout, clean_stderr)
        }
        Err(e) => (
            false,
            String::new(),
            format!("Failed to spawn CLI: {:?}", e),
        ),
    }
}

/// Absolute path to the benchy STL fixture, joined onto the workspace root so
/// tests work from any current directory (never a bare relative path).
pub fn benchy_fixture_path() -> PathBuf {
    workspace_root().join("tests/fixtures/3d_benchy.stl")
}

/// True when `p` is a regular file with at least one executable bit set.
#[cfg(unix)]
fn is_executable_file(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(p) {
        Ok(m) => m.is_file() && m.permissions().mode() & 0o111 != 0,
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_executable_file(p: &Path) -> bool {
    p.is_file()
}

/// Ordered PrusaSlicer binary candidate list for a workspace `root`, with an
/// optional `PRUSA_BIN`-style override first (pure constructor: no filesystem
/// access, so the full ordering is pinned by unit tests).
///
/// Candidate order (first hit wins):
/// 1. `$PRUSA_BIN` env override — authoritative when set;
/// 2. repo-local wrapper `tools/prusaslicer/prusa-slicer` (joined onto the
///    CARGO_MANIFEST_DIR-derived workspace root, so resolution is independent
///    of the test's cwd and survives `/tmp` being wiped on reboot);
/// 3. repo-local raw deb-tree binary `tools/prusaslicer/root/usr/bin/prusa-slicer`;
/// 4. legacy extraction `/tmp/opencode/prusa/usr/bin/prusa-slicer`;
/// 5. macOS app-bundle layouts (DMG installs, both 2.x and 3.x);
/// 6. Homebrew / system-wide installs.
///
/// The live `prusa_slicer_bin()` applies `is_executable_file` over this list
/// and returns the first hit (canonicalized); the macOS branches (CLAIM-918)
/// can never fire on a Linux host, which is why the ordering itself — not a
/// live resolution — is what the tests pin.
pub fn prusa_slicer_candidates(root: &Path, env_bin: Option<&str>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(bin) = env_bin {
        if !bin.is_empty() {
            candidates.push(PathBuf::from(bin));
        }
    }
    candidates.push(root.join("tools/prusaslicer/prusa-slicer"));
    candidates.push(root.join("tools/prusaslicer/root/usr/bin/prusa-slicer"));
    candidates.push(PathBuf::from("/tmp/opencode/prusa/usr/bin/prusa-slicer"));
    // macOS app-bundle layouts (DMG installs, both 2.x and 3.x)
    candidates.push(PathBuf::from(
        "/tmp/opencode/prusa/PrusaSlicer-2.9.7.app/Contents/MacOS/PrusaSlicer",
    ));
    candidates.push(PathBuf::from(
        "/tmp/opencode/prusa/PrusaSlicer-3.0.0-alpha14.app/Contents/MacOS/PrusaSlicer",
    ));
    // Homebrew / system-wide installs
    candidates.push(PathBuf::from("/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer"));
    candidates.push(PathBuf::from("/usr/local/bin/prusa-slicer"));
    candidates.push(PathBuf::from("/opt/homebrew/bin/prusa-slicer"));

    candidates
}

/// First executable file in [`prusa_slicer_candidates`] (env `PRUSA_BIN`
/// override, else workspace-rooted). The returned path is canonicalized
/// (symlinks resolved). On failure every candidate tried is printed to
/// stderr with a remediation hint, and None is returned.
pub fn prusa_slicer_bin() -> Option<PathBuf> {
    let env_bin = std::env::var("PRUSA_BIN").ok();
    let candidates = prusa_slicer_candidates(&workspace_root(), env_bin.as_deref());

    let mut tried: Vec<String> = Vec::new();
    for cand in candidates {
        tried.push(cand.display().to_string());
        if is_executable_file(&cand) {
            return Some(std::fs::canonicalize(&cand).unwrap_or(cand));
        }
    }
    eprintln!(
        "SKIP: no usable prusa-slicer binary; tried: {} — see tools/prusaslicer/README.md or set PRUSA_BIN",
        tried.join(", ")
    );
    None
}

/// Builds a `Command` for the resolved PrusaSlicer binary, running from the
/// workspace root. `LD_LIBRARY_PATH` is set only for raw deb-tree binaries
/// (legacy `/tmp/opencode/prusa/...` or `tools/prusaslicer/root/...`), whose
/// bundled libs live beside them; the repo-local wrapper scripts set their
/// own `LD_LIBRARY_PATH`/`HOME`, so for them the environment is inherited.
pub fn prusa_slicer_command() -> Option<Command> {
    let bin = prusa_slicer_bin()?;
    let mut cmd = Command::new(&bin);
    let s = bin.to_string_lossy();
    if s.starts_with("/tmp/opencode/prusa") {
        cmd.env(
            "LD_LIBRARY_PATH",
            "/tmp/opencode/prusa/usr/lib/aarch64-linux-gnu:/tmp/opencode/prusa/usr/lib/aarch64-linux-gnu/PrusaSlicer",
        );
    } else if let Some(tree) = s.strip_suffix("/usr/bin/prusa-slicer") {
        cmd.env(
            "LD_LIBRARY_PATH",
            format!(
                "{tree}/usr/lib/aarch64-linux-gnu:{tree}/usr/lib/aarch64-linux-gnu/PrusaSlicer"
            ),
        );
    }
    cmd.current_dir(workspace_root());
    Some(cmd)
}

/// Returns a process-unique temp-file stem (`<prefix>_<pid>_<seq>`) so tests
/// running in parallel threads never collide on a shared scratch filename
/// (a shared `/tmp/ps_*.ini`/`.gcode` pair made concurrent prusa-slicer runs
/// clobber each other's config/output — "postprocess export failed / locked").
pub fn temp_stem(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}_{}_{}",
        prefix,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// Writes `contents` to `name` under the system temp dir, creating the parent
/// directory when missing. Returns the file path, or an error message naming
/// the failed operation and path.
pub fn write_temp_file(name: &str, contents: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let path = dir.join(name);
    std::fs::write(&path, contents).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(path)
}

/// Executes a shell command from workspace root.
pub fn run_bash_command(cmd: &str) -> (bool, String, String) {
    let output = Command::new("bash")
        .current_dir(workspace_root())
        .arg("-c")
        .arg(cmd)
        .output();

    match output {
        Ok(out) => {
            let success = out.status.success();
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            (success, stdout, stderr)
        }
        Err(e) => (
            false,
            String::new(),
            format!("Failed to spawn bash: {:?}", e),
        ),
    }
}

#[cfg(test)]
mod prusa_slicer_candidates_tests {
    use super::*;

    fn pos(cands: &[PathBuf], needle: &str) -> usize {
        cands
            .iter()
            .position(|c| c.to_string_lossy() == needle)
            .unwrap_or_else(|| panic!("candidate missing: {needle}"))
    }

    #[test]
    fn env_override_comes_first_and_empty_adds_nothing() {
        let with = prusa_slicer_candidates(Path::new("/ws"), Some("/custom/bin/prusa"));
        assert_eq!(with[0], PathBuf::from("/custom/bin/prusa"));
        let empty = prusa_slicer_candidates(Path::new("/ws"), Some(""));
        let none = prusa_slicer_candidates(Path::new("/ws"), None);
        assert_eq!(empty, none);
        assert_eq!(none.len(), 8);
    }

    #[test]
    fn repo_wrapper_beats_system_installs() {
        let c = prusa_slicer_candidates(Path::new("/ws"), None);
        assert!(pos(&c, "/ws/tools/prusaslicer/prusa-slicer") < pos(&c, "/usr/local/bin/prusa-slicer"));
        assert!(pos(&c, "/ws/tools/prusaslicer/prusa-slicer") < pos(&c, "/opt/homebrew/bin/prusa-slicer"));
    }

    #[test]
    fn macos_app_bundle_branches_present_in_order() {
        // CLAIM-918: these branches can never fire on a Linux host, so the
        // ordering itself is pinned here instead of a live resolution.
        let c = prusa_slicer_candidates(Path::new("/ws"), None);
        let legacy = pos(&c, "/tmp/opencode/prusa/usr/bin/prusa-slicer");
        let mac29 = pos(
            &c,
            "/tmp/opencode/prusa/PrusaSlicer-2.9.7.app/Contents/MacOS/PrusaSlicer",
        );
        let mac30 = pos(
            &c,
            "/tmp/opencode/prusa/PrusaSlicer-3.0.0-alpha14.app/Contents/MacOS/PrusaSlicer",
        );
        let apps = pos(&c, "/Applications/PrusaSlicer.app/Contents/MacOS/PrusaSlicer");
        assert!(legacy < mac29, "legacy deb before macOS 2.x bundle");
        assert!(mac29 < mac30, "2.x bundle before 3.x bundle");
        assert!(mac30 < apps, "DMG bundles before /Applications");
    }
}
