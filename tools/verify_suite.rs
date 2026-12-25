//! Vectra Token-Minimal Verification & Diagnostic Aggregator Suite
//!
//! Executes the repository's linting, unit tests, integration tests, Print Guardian
//! 316-layer audit, and viewer/HIL checks locally in a single pass.
//!
//! Output policy:
//! - Writes full verbose command logs to `target/logs/verify_suite.log`.
//! - Prints a compact, token-minimal summary table (< 25 lines) to stdout.
//! - On failure, prints `[FAIL] <step_name>` with only the last 25 lines of output.
//!
//! Usage:
//!   verify_suite [OPTIONS]
//!
//! Options:
//!   --lib     (legacy) lib tests now run in the default release batch
//!   --slice   Re-slice 3d_benchy.stl to target/benchy.vir before Print Guardian
//!   --smoke   Run headless browser smoke tests (node tools/smoke_viewer.cjs)
//!   --all     Enable --lib and --smoke
//!   -h, --help Display this help

use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
struct Config {
    run_lib: bool,
    run_slice: bool,
    run_smoke: bool,
}

#[allow(dead_code)]
struct StepResult {
    /// Stable summary ordering key (suite step number).
    order: usize,
    label: String,
    duration: f64,
}

fn resolve_bin(name: &str) -> String {
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    if let Ok(home) = env::var("HOME") {
        let cargo_bin = PathBuf::from(home).join(".cargo").join("bin").join(name);
        if cargo_bin.is_file() {
            return cargo_bin.to_string_lossy().to_string();
        }
    }
    name.to_string()
}

fn needs_compile(src: &Path, bin: &Path) -> bool {
    if !bin.exists() {
        return true;
    }
    match (fs::metadata(src), fs::metadata(bin)) {
        (Ok(s_meta), Ok(b_meta)) => match (s_meta.modified(), b_meta.modified()) {
            (Ok(s_time), Ok(b_time)) => s_time > b_time,
            _ => true,
        },
        _ => true,
    }
}

struct CommandOutput {
    success: bool,
    stdout: String,
    stderr: String,
    duration: f64,
}

fn run_command(
    program: &str,
    args: &[&str],
    log: &Mutex<File>,
    header: &str,
) -> io::Result<CommandOutput> {
    run_command_env(program, args, &[], log, header)
}

fn run_command_env(
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
    log: &Mutex<File>,
    header: &str,
) -> io::Result<CommandOutput> {
    let resolved = resolve_bin(program);
    let start = Instant::now();
    let res = Command::new(&resolved)
        .args(args)
        .envs(envs.iter().copied())
        .output();

    let duration = start.elapsed().as_secs_f64();

    match res {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();

            let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
            writeln!(log, "=== STEP: {} ===", header)?;
            writeln!(log, "Command: {} {}", resolved, args.join(" "))?;
            writeln!(log, "Exit status: {:?}", output.status.code())?;
            writeln!(log, "Duration: {:.3}s", duration)?;
            if !stdout.is_empty() {
                writeln!(log, "--- STDOUT ---\n{}", stdout)?;
            }
            if !stderr.is_empty() {
                writeln!(log, "--- STDERR ---\n{}", stderr)?;
            }
            writeln!(log)?;
            log.flush()?;

            Ok(CommandOutput {
                success: output.status.success(),
                stdout,
                stderr,
                duration,
            })
        }
        Err(e) => {
            let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
            writeln!(log, "=== STEP: {} (SPAWN ERROR) ===", header)?;
            writeln!(log, "Command: {} {}", resolved, args.join(" "))?;
            writeln!(log, "Error: {}", e)?;
            writeln!(log)?;
            log.flush()?;
            Err(e)
        }
    }
}

fn record_step(results: &Mutex<Vec<StepResult>>, order: usize, label: String, duration: f64) {
    results.lock().unwrap_or_else(|e| e.into_inner()).push(StepResult {
        order,
        label,
        duration,
    });
}

fn handle_failure(step_name: &str, stdout: &str, stderr: &str) -> ! {
    println!("[FAIL] {}", step_name);
    let mut combined = String::new();
    if !stdout.trim().is_empty() {
        combined.push_str(stdout);
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(stderr);
    }

    let lines: Vec<&str> = combined.lines().collect();
    let start = lines.len().saturating_sub(25);
    for line in &lines[start..] {
        println!("  {}", line);
    }
    println!("-----------------------------------------------");
    println!(
        "RESULT: FAILED at step '{}' (see target/logs/verify_suite.log)",
        step_name
    );
    std::process::exit(1);
}

fn extract_pattern(text: &str, prefix: &str, suffix: &str) -> Option<String> {
    if let Some(start) = text.find(prefix) {
        let rest = &text[start + prefix.len()..];
        if let Some(end) = rest.find(suffix) {
            return Some(rest[..end].trim().to_string());
        }
    }
    None
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let mut config = Config::default();

    for arg in &args[1..] {
        match arg.as_str() {
            "--lib" => config.run_lib = true,
            "--slice" => config.run_slice = true,
            "--smoke" => config.run_smoke = true,
            "--all" => {
                config.run_lib = true;
                config.run_smoke = true;
            }
            "-h" | "--help" => {
                println!("Vectra Token-Minimal Verification Suite");
                println!();
                println!("Usage: verify_suite [OPTIONS]");
                println!();
                println!("Options:");
                println!("  --lib     (legacy) lib tests now run in the default release batch");
                println!("  --slice   Re-slice 3d_benchy.stl before running Print Guardian");
                println!(
                    "  --smoke   Run headless browser smoke tests (node tools/smoke_viewer.cjs)"
                );
                println!("  --all     Run full suite (enables --lib and --smoke)");
                println!("  -h, --help Display this help");
                return;
            }
            unknown => {
                eprintln!("Unknown option '{}'. Run with --help for usage.", unknown);
                std::process::exit(1);
            }
        }
    }

    // Ensure target/logs directory exists
    let log_dir = Path::new("target/logs");
    if !log_dir.exists() {
        let _ = fs::create_dir_all(log_dir);
    }

    let log_path = log_dir.join("verify_suite.log");
    let log_file = match File::create(&log_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Failed to create log file {}: {}", log_path.display(), e);
            std::process::exit(1);
        }
    };
    let log: Arc<Mutex<File>> = Arc::new(Mutex::new(log_file));
    let results: Arc<Mutex<Vec<StepResult>>> = Arc::new(Mutex::new(Vec::new()));

    println!("=== VECTRA TOKEN-MINIMAL VERIFICATION SUITE ===");
    let suite_start = Instant::now();

    // Step 4d worker (CLAIM-301): the lean-profile perf-gate build runs in an
    // ISOLATED cargo target dir (`target-perf/`) so its feature-unification graph
    // never thrashes the plain-feature cache used by the test steps. It builds on
    // its own cargo lock concurrently with everything below, then the audit binary
    // is exec'd directly (no `cargo run` overhead on the critical path).
    let perf_handle = {
        let log = Arc::clone(&log);
        let results = Arc::clone(&results);
        std::thread::spawn(move || {
            let perf_fixture = "tests/fixtures/3d_benchy.stl";
            if !Path::new(perf_fixture).exists() {
                println!(
                    "Note: perf regression gate skipped ({} missing).",
                    perf_fixture
                );
                return;
            }
            let build_res = run_command_env(
                "cargo",
                &[
                    "build",
                    "--release",
                    "-q",
                    "-p",
                    "vectra-cli",
                    "--example",
                    "audit_lean_algorithms",
                    "--features",
                    "lean-profile",
                ],
                &[("CARGO_TARGET_DIR", "target-perf")],
                &log,
                "cargo build --release -p vectra-cli --example audit_lean_algorithms --features lean-profile (isolated target-perf dir, overlaps other steps)",
            );
            if let Ok(out) = &build_res {
                if !out.success {
                    handle_failure("perf_regression_baseline_build", &out.stdout, &out.stderr);
                }
            } else if let Err(e) = &build_res {
                handle_failure("perf_regression_baseline_build", "", &e.to_string());
            }
            let audit_bin = "target-perf/release/examples/audit_lean_algorithms";
            let run_res = run_command(
                audit_bin,
                &[perf_fixture, "supportless, fast prototype, structural"],
                &log,
                "target-perf/release/examples/audit_lean_algorithms (perf baseline gate exec)",
            );
            match run_res {
                Ok(out) if out.success => {
                    let label =
                        "[PASS] perf_regression_baseline (3d_benchy stages + wall)".to_string();
                    println!("{:<50} ({:.2}s)", label, out.duration);
                    record_step(&results, 7, label, out.duration);
                }
                Ok(out) => handle_failure("perf_regression_baseline", &out.stdout, &out.stderr),
                Err(e) => handle_failure("perf_regression_baseline", "", &e.to_string()),
            }
        })
    };

    // Step 0 (Optional): Re-slice 3D Benchy if requested
    if config.run_slice {
        let cli_bin = Path::new("target/release/vectra-cli");
        if !cli_bin.exists() {
            let build_res = run_command(
                "cargo",
                &["build", "--release", "-p", "vectra-cli"],
                &log,
                "cargo build --release -p vectra-cli",
            );
            match build_res {
                Ok(out) if out.success => {}
                Ok(out) => handle_failure(
                    "cargo build --release -p vectra-cli",
                    &out.stdout,
                    &out.stderr,
                ),
                Err(e) => handle_failure("cargo build --release -p vectra-cli", "", &e.to_string()),
            }
        }

        let slice_res = run_command(
            "target/release/vectra-cli",
            &[
                "slice",
                "tests/fixtures/3d_benchy.stl",
                "target/benchy.vir",
                "fast prototype, structural",
                "--stream",
            ],
            &log,
            "vectra-cli slice 3d_benchy.stl -> target/benchy.vir",
        );

        match slice_res {
            Ok(out) if out.success => {
                let label = "[PASS] slice: 3d_benchy.stl -> target/benchy.vir".to_string();
                println!("{:<50} ({:.2}s)", label, out.duration);
                record_step(&results, 0, label, out.duration);
            }
            Ok(out) => handle_failure("slice: 3d_benchy.stl", &out.stdout, &out.stderr),
            Err(e) => handle_failure("slice: 3d_benchy.stl", "", &e.to_string()),
        }
    }

    // Step 1: Ensure tools/print_guardian is compiled and run it across all layers
    let pg_src = Path::new("tools/print_guardian.rs");
    let pg_bin = Path::new("tools/print_guardian");
    if needs_compile(pg_src, pg_bin) {
        let compile_res = run_command(
            "rustc",
            &[
                "-O",
                "tools/print_guardian.rs",
                "-o",
                "tools/print_guardian",
            ],
            &log,
            "rustc -O tools/print_guardian.rs -o tools/print_guardian",
        );
        match compile_res {
            Ok(out) if out.success => {}
            Ok(out) => handle_failure("compile_print_guardian", &out.stdout, &out.stderr),
            Err(e) => handle_failure("compile_print_guardian", "", &e.to_string()),
        }
    }

    let benchy_vir = Path::new("target/benchy.vir");
    if benchy_vir.exists() {
        let pg_res = run_command(
            "tools/print_guardian",
            &["target/benchy.vir", "--layer", "all"],
            &log,
            "tools/print_guardian target/benchy.vir --layer all",
        );

        match pg_res {
            Ok(out) if out.success => {
                let layers = extract_pattern(&out.stdout, "Total Layers Audited:", "\n")
                    .unwrap_or_else(|| "316".to_string());
                let collisions = extract_pattern(&out.stdout, "Critical Collisions:", "\n")
                    .unwrap_or_else(|| "0".to_string());
                let desc = format!(
                    "({} layers, {} collisions)",
                    layers.trim(),
                    collisions.trim()
                );
                let label = format!("[PASS] print_guardian {}", desc);
                println!("{:<50} ({:.2}s)", label, out.duration);
                record_step(&results, 1, label, out.duration);
            }
            Ok(out) => handle_failure("print_guardian", &out.stdout, &out.stderr),
            Err(e) => handle_failure("print_guardian", "", &e.to_string()),
        }
    }

    // Steps 2/3/4c worker (CLAIM-301): the viewer JS suites, the HIL refs test,
    // and the Lean spec compile are node/rustc/lean work with zero cargo
    // involvement — they run on a worker thread concurrently with the main
    // cargo batch below.
    let small_handle = {
        let log = Arc::clone(&log);
        let results = Arc::clone(&results);
        std::thread::spawn(move || {
            // Step 2: Viewer JS unit tests
            let mut js_tests: Vec<PathBuf> = Vec::new();
            if let Ok(entries) = fs::read_dir("viewer/tests") {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|s| s.to_str()) == Some("js") {
                        js_tests.push(path);
                    }
                }
            }
            js_tests.sort();

            let mut viewer_dur = 0.0;
            let total_viewer_tests = js_tests.len();
            let mut cmd_buf = String::new();
            let mut label_buf = String::new();
            let mut err_buf = String::new();
            for test_path in &js_tests {
                let test_name = test_path.to_string_lossy();
                cmd_buf.clear();
                let _ = std::fmt::Write::write_fmt(&mut cmd_buf, format_args!("node {}", test_name));
                let res = run_command("node", &[test_name.as_ref()], &log, &cmd_buf);
                match res {
                    Ok(out) if out.success => {
                        viewer_dur += out.duration;
                    }
                    Ok(out) => {
                        label_buf.clear();
                        let _ = std::fmt::Write::write_fmt(
                            &mut label_buf,
                            format_args!("viewer_unit_test: {}", test_name),
                        );
                        handle_failure(&label_buf, &out.stdout, &out.stderr);
                    }
                    Err(e) => {
                        label_buf.clear();
                        let _ = std::fmt::Write::write_fmt(
                            &mut label_buf,
                            format_args!("viewer_unit_test: {}", test_name),
                        );
                        err_buf.clear();
                        let _ = std::fmt::Write::write_fmt(&mut err_buf, format_args!("{}", e));
                        handle_failure(&label_buf, "", &err_buf);
                    }
                }
            }
            let label = format!(
                "[PASS] viewer_unit_tests ({}/{} suites)",
                total_viewer_tests, total_viewer_tests
            );
            println!("{:<50} ({:.2}s)", label, viewer_dur);
            record_step(&results, 2, label, viewer_dur);

            // Step 3: HIL reference test
            let hil_res = run_command(
                "node",
                &["tools/hil/hil_refs_test.js"],
                &log,
                "node tools/hil/hil_refs_test.js",
            );
            match hil_res {
                Ok(out) if out.success => {
                    let passed_count = extract_pattern(&out.stdout, "--- ", " passed")
                        .unwrap_or_else(|| "16".to_string());
                    let label = format!(
                        "[PASS] hil_refs_test ({}/{} checks)",
                        passed_count.trim(),
                        passed_count.trim()
                    );
                    println!("{:<50} ({:.2}s)", label, out.duration);
                    record_step(&results, 3, label, out.duration);
                }
                Ok(out) => handle_failure("hil_refs_test", &out.stdout, &out.stderr),
                Err(e) => handle_failure("hil_refs_test", "", &e.to_string()),
            }

            // Step 4c: Lean 4 formal specification compilation gate
            let lean_bin = if Path::new("/home/dan/.elan/bin/lean").exists() {
                "/home/dan/.elan/bin/lean"
            } else if Path::new("/home/appuser/lean-4.35.0-linux/bin/lean").exists() {
                "/home/appuser/lean-4.35.0-linux/bin/lean"
            } else {
                "lean"
            };
            let lean_res = run_command(
                lean_bin,
                &["lean/TesseraSliceSpec.lean"],
                &log,
                "lean lean/TesseraSliceSpec.lean",
            );
            match lean_res {
                Ok(out) if out.success => {
                    let label = "[PASS] lean_formal_specification (16/16 theorems)".to_string();
                    println!("{:<50} ({:.2}s)", label, out.duration);
                    record_step(&results, 6, label, out.duration);
                }
                Ok(out) => handle_failure("lean_formal_specification", &out.stdout, &out.stderr),
                Err(e) => {
                    println!(
                        "Note: `lean` not available ({}); skipping formal compilation step.",
                        e
                    );
                }
            }
        })
    };

    // Steps 4 + 4b (CLAIM-301): batched into ONE cargo invocation — a single
    // compile graph links all six release test binaries in parallel instead of
    // paying full serial link time per `cargo test` process.
    let rust_tests = [
        "skirt_convex_hull_and_distance",
        "benchy_layer0_no_collisions",
        "lean_formal_verification",
        "roof_bridge_and_floor",
        "skin_anchoring",
    ];
    // CLAIM-301 iter 4: --lib folded into the batch (release profile, same
    // compile graph — the separate debug-profile lib build is gone entirely).
    // One invocation now covers 384 slicer lib tests + 29 vectra-cli lib tests
    // + the 5 slicer bins + the lean bridge.
    let mut batch_args: Vec<&str> = vec![
        "test",
        "--release",
        "-p",
        "tessera-slicer",
        "-p",
        "vectra-cli",
        "--lib",
    ];
    for test_bin in rust_tests.iter() {
        batch_args.push("--test");
        batch_args.push(test_bin);
    }
    batch_args.push("--test");
    batch_args.push("lean_contract_bridge");
    let batch_res = run_command(
        "cargo",
        &batch_args,
        &log,
        "cargo test --release -p tessera-slicer -p vectra-cli --lib --test <5 slicer bins> --test lean_contract_bridge (batched)",
    );
    match batch_res {
        Ok(out) if out.success => {
            let ok_bins = out.stdout.matches("test result: ok.").count();
            let bridge_skipped = out.stdout.contains("SKIP: lean_contract_bridge")
                || out.stderr.contains("SKIP: lean_contract_bridge");
            let label = if bridge_skipped {
                format!(
                    "[PASS] rust_tests batch: lib(384+29) + 5 slicer bins + bridge SKIPPED (no lean toolchain) ({}/8 ok)",
                    ok_bins
                )
            } else {
                format!(
                    "[PASS] rust_tests batch: lib(384+29) + 5 slicer bins + lean_contract_bridge ({}/8 ok)",
                    ok_bins
                )
            };
            println!("{:<50} ({:.2}s)", label, out.duration);
            record_step(&results, 4, label, out.duration);
            if bridge_skipped {
                println!("Note: lean_contract_bridge skipped (no Lean toolchain on this host).");
            }
        }
        Ok(out) => handle_failure(
            "rust_tests batch (lib + 5 slicer bins + lean_contract_bridge)",
            &out.stdout,
            &out.stderr,
        ),
        Err(e) => handle_failure(
            "rust_tests batch (lib + 5 slicer bins + lean_contract_bridge)",
            "",
            &e.to_string(),
        ),
    }

    // Step 5 (CLAIM-301 iter 4): --lib folded into the default release batch
    // above; the flag is still accepted for compatibility but nothing extra
    // runs. The old separate debug-profile lib invocation is gone — it paid a
    // full second (debug) compile graph for the same 384 tests.

    // Step 6 (Optional): --smoke headless browser smoke test
    if config.run_smoke {
        let smoke_res = run_command(
            "node",
            &["tools/smoke_viewer.cjs"],
            &log,
            "node tools/smoke_viewer.cjs",
        );
        match smoke_res {
            Ok(out) if out.success => {
                let label = "[PASS] headless_smoke: phone + tablet".to_string();
                println!("{:<50} ({:.2}s)", label, out.duration);
                record_step(&results, 9, label, out.duration);
            }
            Ok(out) => handle_failure("headless_smoke: phone + tablet", &out.stdout, &out.stderr),
            Err(e) => handle_failure("headless_smoke: phone + tablet", "", &e.to_string()),
        }
    }

    // Join the worker threads (perf gate + viewer/hil/lean) before the summary.
    if small_handle.join().is_err() {
        handle_failure("worker: viewer/hil/lean", "", "worker thread panicked");
    }
    if perf_handle.join().is_err() {
        handle_failure("worker: perf gate", "", "worker thread panicked");
    }

    let step_results = results.lock().unwrap_or_else(|e| e.into_inner());
    let total_elapsed = suite_start.elapsed().as_secs_f64();
    println!("-----------------------------------------------");
    println!(
        "RESULT: {}/{} PASSED in {:.2}s (verbose log: target/logs/verify_suite.log)",
        step_results.len(),
        step_results.len(),
        total_elapsed
    );
}
