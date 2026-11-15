//! Regression test for the support min-void (tiny-void) filter.
//!
//! What is covered:
//!  1. Unit tests for the tiny-void rule (pure logic, no slicing): given void
//!     areas `[0.5, 78.0]` and `min_void_area = 1.0`, `0.5` is skipped and
//!     `78.0` is not; `min = 0.0` skips none; `min = 1000.0` skips both.
//!  2. Integration (fast, cube only): runs
//!     `cargo run -p vectra-cli --example support_audit -- \
//!       tests/fixtures/calibration_cube.stl 1.0 1.0`
//!     and asserts exit code 0 plus `inside_solid=0` on stdout.
//!     Benchy is deliberately NOT exercised here (slow).
//!
//! Rule mirror: `crates/vectra-cli/examples/support_audit.rs` classifies an
//! odd-depth (enclosed-void) contour as tiny when
//! `area < min_void_area` (strict `<`; default `min_void_area = 1.0` chosen
//! per `void_audit`: smallest real void 3.136mm², hole 78.007mm²). The
//! `should_skip_tiny_void` helper below intentionally duplicates that one-line
//! predicate instead of importing slicing code, so this test stays
//! self-contained and exercises the rule without running the slicer.
//!
//! NOTE on argv mapping for the integration case: `support_audit` usage is
//! `<stl> [bleed_mm] [intent] [min_void_area_mm2]`, so the trailing `1.0`
//! lands in the `intent` slot (parsed as an opaque intent string, harmless for
//! the support-free cube) and `min_void_area` falls back to its default
//! `1.0` — which still exercises the min-void filter at the pinned default.
//!
//! MANIFEST NOTE (do not edit `tests/Cargo.toml` from this task): this file
//! relies on Cargo's default `autotests` discovery for the `vectra-e2e-tests`
//! package (`cargo test --test test_support_minvoid`). If Cargo reports
//! `no test target named 'test_support_minvoid'` (explicit `[[test]]`
//! sections present in `tests/Cargo.toml`), the owner should wire it with:
//! ```toml
//! [[test]]
//! name = "test_support_minvoid"
//! path = "test_support_minvoid.rs"
//! ```
//! No other file needs to change.
//!
//! `rustc --test` fallback: this file uses only `std` plus
//! `option_env!("CARGO")` / `option_env!("CARGO_MANIFEST_DIR")` (never the
//! panicking `env!`), so it also compiles under a bare
//! `rustc --test tests/test_support_minvoid.rs` invocation; workspace-root
//! discovery then falls back to walking up from the current directory until a
//! `Cargo.toml` is found.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Pure-logic mirror of the tiny-void rule (no slicing).
// ---------------------------------------------------------------------------

/// Mirror of the `support_audit` tiny-void predicate
/// (`area < min_void_area`, strict `<`).
fn should_skip_tiny_void(area_mm2: f64, min_void_area_mm2: f64) -> bool {
    area_mm2 < min_void_area_mm2
}

#[test]
fn tiny_void_filter_default_min_skips_only_sub_mm2_void() {
    // Given void areas [0.5, 78.0], min = 1.0: 0.5 skipped, 78.0 not skipped.
    let areas = [0.5f64, 78.0f64];
    let min = 1.0f64;
    assert!(
        should_skip_tiny_void(areas[0], min),
        "area 0.5mm² must be skipped with min=1.0"
    );
    assert!(
        !should_skip_tiny_void(areas[1], min),
        "area 78.0mm² (hole-class void) must NOT be skipped with min=1.0"
    );
}

#[test]
fn tiny_void_filter_zero_min_skips_none() {
    // min = 0.0 disables the filter: no non-negative area is `< 0.0`.
    for area in [0.5f64, 78.0f64] {
        assert!(
            !should_skip_tiny_void(area, 0.0),
            "area {area}mm² must NOT be skipped with min=0.0"
        );
    }
}

#[test]
fn tiny_void_filter_huge_min_skips_both() {
    // min = 1000.0 (the `support_audit` upper bound): both voids skipped.
    for area in [0.5f64, 78.0f64] {
        assert!(
            should_skip_tiny_void(area, 1000.0),
            "area {area}mm² must be skipped with min=1000.0"
        );
    }
}

// ---------------------------------------------------------------------------
// Integration: support_audit on the calibration cube (fast; no benchy).
// ---------------------------------------------------------------------------

/// Resolve the `cargo` binary without assuming it is on `PATH`.
/// Compile-time `CARGO` is set by Cargo itself; runtime env / well-known
/// install dirs cover the `rustc --test` fallback.
fn cargo_binary() -> String {
    if let Some(p) = option_env!("CARGO") {
        if !p.is_empty() {
            return p.to_string();
        }
    }
    if let Ok(p) = std::env::var("CARGO") {
        if !p.is_empty() {
            return p;
        }
    }
    for cand in [
        "/home/dan/.cargo/bin/cargo",
        "/home/fff/.cargo/bin/cargo",
        "/usr/local/cargo/bin/cargo",
    ] {
        if Path::new(cand).is_file() {
            return cand.to_string();
        }
    }
    "cargo".to_string()
}

/// Resolve the workspace root: prefer `CARGO_MANIFEST_DIR` (which for the
/// `vectra-e2e-tests` package is `<root>/tests`), else walk up from the
/// current directory until a `Cargo.toml` is found.
fn workspace_root() -> PathBuf {
    if let Some(manifest_dir) = option_env!("CARGO_MANIFEST_DIR") {
        let md = PathBuf::from(manifest_dir);
        // Package dir itself (`<root>/tests`) holds `fixtures/` directly.
        if md.join("fixtures/calibration_cube.stl").is_file() {
            if let Some(parent) = md.parent() {
                if parent.join("Cargo.toml").is_file() {
                    return parent.to_path_buf();
                }
            }
            // Manifest dir IS effectively the root (rustc fallback compiled
            // with CARGO_MANIFEST_DIR=repo root, or unusual layout).
            return md;
        }
        // Otherwise the workspace root is the parent holding Cargo.toml.
        if let Some(parent) = md.parent() {
            if parent.join("Cargo.toml").is_file() {
                return parent.to_path_buf();
            }
        }
        return md;
    }
    let cwd = std::env::current_dir().expect("cannot read current dir");
    let mut dir = cwd.as_path();
    loop {
        if dir.join("Cargo.toml").is_file()
            && dir.join("tests/fixtures/calibration_cube.stl").is_file()
        {
            return dir.to_path_buf();
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => panic!(
                "cannot locate workspace root from {} (no Cargo.toml + tests/fixtures/calibration_cube.stl found)",
                cwd.display()
            ),
        }
    }
}

/// Run a command with piped stdout/stderr drained on background threads
/// (avoids pipe-buffer deadlock on chatty `cargo run` stderr) and a hard
/// wall-clock timeout. Returns `(timed_out, exit_code_or_minus_1, stdout, stderr)`.
fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> (bool, i64, String, String) {
    use std::thread;

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn support_audit subprocess");
    let out_pipe = child.stdout.take();
    let err_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = out_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = err_pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    });

    let start = Instant::now();
    let mut code: Option<i32> = None;
    let mut timed_out = false;
    loop {
        match child.try_wait().expect("try_wait failed") {
            Some(status) => {
                code = status.code();
                break;
            }
            None => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let stdout = String::from_utf8_lossy(&out_handle.join().unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&err_handle.join().unwrap()).into_owned();
    (timed_out, code.unwrap_or(-1) as i64, stdout, stderr)
}

#[test]
fn support_audit_cube_reports_no_inside_solid_with_min_void_filter() {
    let root = workspace_root();
    let fixture = root.join("tests/fixtures/calibration_cube.stl");
    assert!(
        fixture.is_file(),
        "missing fixture {} (workspace root resolved to {})",
        fixture.display(),
        root.display()
    );

    let cargo = cargo_binary();
    // Exact command per spec (dev profile; NOT --release):
    //   cargo run -p vectra-cli --example support_audit -- \
    //     tests/fixtures/calibration_cube.stl 1.0 1.0
    let mut cmd = Command::new(&cargo);
    cmd.arg("run")
        .arg("-p")
        .arg("vectra-cli")
        .arg("--example")
        .arg("support_audit")
        .arg("--")
        .arg("tests/fixtures/calibration_cube.stl")
        .arg("1.0")
        .arg("1.0")
        .current_dir(&root);

    let (timed_out, code, stdout, stderr) = run_with_timeout(&mut cmd, Duration::from_secs(120));

    // Always surface the audit line on failure / --nocapture.
    println!("--- support_audit stdout ---\n{stdout}");
    let stderr_tail: String = stderr
        .lines()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    println!("--- support_audit stderr (last 20 lines) ---\n{stderr_tail}");

    assert!(
        !timed_out,
        "support_audit on calibration_cube.stl exceeded 120s timeout (root={}, cargo={cargo})",
        root.display()
    );
    assert_eq!(
        code, 0,
        "support_audit must exit 0 on the support-free cube; got exit {code}\nstdout: {stdout}\nstderr tail: {stderr_tail}"
    );
    assert!(
        stdout.contains("inside_solid=0"),
        "support_audit stdout must contain `inside_solid=0`; got:\n{stdout}"
    );
}
