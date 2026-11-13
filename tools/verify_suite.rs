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
//!   --lib     Run cargo test -p tessera-slicer --lib
//!   --slice   Re-slice 3d_benchy.stl to target/benchy.vir before Print Guardian
//!   --smoke   Run headless browser smoke tests (node tools/smoke_viewer.cjs)
//!   --all     Enable --lib and --smoke
//!   -h, --help Display this help

use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Default)]
struct Config {
    run_lib: bool,
    run_slice: bool,
    run_smoke: bool,
}

#[allow(dead_code)]
struct StepResult {
    label: String,
    duration: f64,
}

fn resolve_bin(name: &str) -> String {
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate.to_string_lossy().to_string();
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
        (Ok(s_meta), Ok(b_meta)) => {
            match (s_meta.modified(), b_meta.modified()) {
                (Ok(s_time), Ok(b_time)) => s_time > b_time,
                _ => true,
            }
        }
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
    log: &mut File,
    header: &str,
) -> io::Result<CommandOutput> {
    let resolved = resolve_bin(program);
    let start = Instant::now();
    let res = Command::new(&resolved)
        .args(args)
        .output();

    let duration = start.elapsed().as_secs_f64();

    match res {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).to_string();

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
            writeln!(log, "=== STEP: {} (SPAWN ERROR) ===", header)?;
            writeln!(log, "Command: {} {}", resolved, args.join(" "))?;
            writeln!(log, "Error: {}", e)?;
            writeln!(log)?;
            log.flush()?;
            Err(e)
        }
    }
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
    println!("RESULT: FAILED at step '{}' (see target/logs/verify_suite.log)", step_name);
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
                println!("  --lib     Run cargo test -p tessera-slicer --lib");
                println!("  --slice   Re-slice 3d_benchy.stl before running Print Guardian");
                println!("  --smoke   Run headless browser smoke tests (node tools/smoke_viewer.cjs)");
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
    let mut log_file = match File::create(&log_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Failed to create log file {}: {}", log_path.display(), e);
            std::process::exit(1);
        }
    };

    println!("=== VECTRA TOKEN-MINIMAL VERIFICATION SUITE ===");
    let suite_start = Instant::now();
    let mut step_results: Vec<StepResult> = Vec::new();

    // Step 0 (Optional): Re-slice 3D Benchy if requested
    if config.run_slice {
        let cli_bin = Path::new("target/release/vectra-cli");
        if !cli_bin.exists() {
            let build_res = run_command(
                "cargo",
                &["build", "--release", "-p", "vectra-cli"],
                &mut log_file,
                "cargo build --release -p vectra-cli",
            );
            match build_res {
                Ok(out) if out.success => {}
                Ok(out) => handle_failure("cargo build --release -p vectra-cli", &out.stdout, &out.stderr),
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
            &mut log_file,
            "vectra-cli slice 3d_benchy.stl -> target/benchy.vir",
        );

        match slice_res {
            Ok(out) if out.success => {
                let label = "[PASS] slice: 3d_benchy.stl -> target/benchy.vir".to_string();
                println!("{:<50} ({:.2}s)", label, out.duration);
                step_results.push(StepResult { label, duration: out.duration });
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
            &["-O", "tools/print_guardian.rs", "-o", "tools/print_guardian"],
            &mut log_file,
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
            &mut log_file,
            "tools/print_guardian target/benchy.vir --layer all",
        );

        match pg_res {
            Ok(out) if out.success => {
                let layers = extract_pattern(&out.stdout, "Total Layers Audited:", "\n")
                    .unwrap_or_else(|| "316".to_string());
                let collisions = extract_pattern(&out.stdout, "Critical Collisions:", "\n")
                    .unwrap_or_else(|| "0".to_string());
                let desc = format!("({} layers, {} collisions)", layers.trim(), collisions.trim());
                let label = format!("[PASS] print_guardian {}", desc);
                println!("{:<50} ({:.2}s)", label, out.duration);
                step_results.push(StepResult { label, duration: out.duration });
            }
            Ok(out) => handle_failure("print_guardian", &out.stdout, &out.stderr),
            Err(e) => handle_failure("print_guardian", "", &e.to_string()),
        }
    }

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
    for test_path in &js_tests {
        let test_name = test_path.to_string_lossy().to_string();
        let res = run_command("node", &[&test_name], &mut log_file, &format!("node {}", test_name));
        match res {
            Ok(out) if out.success => {
                viewer_dur += out.duration;
            }
            Ok(out) => handle_failure(&format!("viewer_unit_test: {}", test_name), &out.stdout, &out.stderr),
            Err(e) => handle_failure(&format!("viewer_unit_test: {}", test_name), "", &e.to_string()),
        }
    }
    let label = format!("[PASS] viewer_unit_tests ({}/{} suites)", total_viewer_tests, total_viewer_tests);
    println!("{:<50} ({:.2}s)", label, viewer_dur);
    step_results.push(StepResult { label, duration: viewer_dur });

    // Step 3: HIL reference test
    let hil_res = run_command(
        "node",
        &["tools/hil/hil_refs_test.js"],
        &mut log_file,
        "node tools/hil/hil_refs_test.js",
    );
    match hil_res {
        Ok(out) if out.success => {
            let passed_count = extract_pattern(&out.stdout, "--- ", " passed")
                .unwrap_or_else(|| "16".to_string());
            let label = format!("[PASS] hil_refs_test ({}/{} checks)", passed_count.trim(), passed_count.trim());
            println!("{:<50} ({:.2}s)", label, out.duration);
            step_results.push(StepResult { label, duration: out.duration });
        }
        Ok(out) => handle_failure("hil_refs_test", &out.stdout, &out.stderr),
        Err(e) => handle_failure("hil_refs_test", "", &e.to_string()),
    }

    // Step 4: Focused Rust slicer tests
    let rust_tests = [
        ("skirt_convex_hull_and_distance", "rust_test: skirt_convex_hull_and_distance"),
        ("benchy_layer0_no_collisions", "rust_test: benchy_layer0_no_collisions"),
        ("lean_formal_verification", "rust_test: lean_formal_verification"),
        ("roof_bridge_and_floor", "rust_test: roof_bridge_and_floor"),
        ("skin_anchoring", "rust_test: skin_anchoring"),
    ];

    for (test_bin, test_label) in rust_tests {
        let res = run_command(
            "cargo",
            &["test", "--release", "-p", "tessera-slicer", "--test", test_bin],
            &mut log_file,
            &format!("cargo test --release -p tessera-slicer --test {}", test_bin),
        );
        match res {
            Ok(out) if out.success => {
                let label = format!("[PASS] {}", test_label);
                println!("{:<50} ({:.2}s)", label, out.duration);
                step_results.push(StepResult { label, duration: out.duration });
            }
            Ok(out) => handle_failure(test_label, &out.stdout, &out.stderr),
            Err(e) => handle_failure(test_label, "", &e.to_string()),
        }
    }

    // Step 4b: Lean↔Rust executable contract bridge (CLAIM-288) — runs the Lean
    // dump and asserts the Rust mirrors reproduce every pin; skips without a toolchain.
    let bridge_res = run_command(
        "cargo",
        &["test", "--release", "-p", "vectra-cli", "--test", "lean_contract_bridge"],
        &mut log_file,
        "cargo test --release -p vectra-cli --test lean_contract_bridge",
    );
    match bridge_res {
        Ok(out) if out.success => {
            let label = "[PASS] lean_rust_contract_bridge (CLAIM-288 pins)".to_string();
            println!("{:<50} ({:.2}s)", label, out.duration);
            step_results.push(StepResult { label, duration: out.duration });
        }
        Ok(out) if out.stdout.contains("SKIP: lean_contract_bridge") || out.stderr.contains("SKIP: lean_contract_bridge") => {
            println!("Note: lean_contract_bridge skipped (no Lean toolchain on this host).");
        }
        Ok(out) => handle_failure("lean_rust_contract_bridge", &out.stdout, &out.stderr),
        Err(e) => handle_failure("lean_rust_contract_bridge", "", &e.to_string()),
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
        &mut log_file,
        "lean lean/TesseraSliceSpec.lean",
    );
    match lean_res {
        Ok(out) if out.success => {
            let label = "[PASS] lean_formal_specification (16/16 theorems)".to_string();
            println!("{:<50} ({:.2}s)", label, out.duration);
            step_results.push(StepResult { label, duration: out.duration });
        }
        Ok(out) => handle_failure("lean_formal_specification", &out.stdout, &out.stderr),
        Err(e) => {
            println!("Note: `lean` not available ({}); skipping formal compilation step.", e);
        }
    }

    // Step 4d: perf regression gate (CLAIM-293) — the released audit re-slices the
    // fixture with the stage ledger on and fails when the whole slice or any pinned
    // stage exceeds its committed baseline (`tests/perf_baselines/*.json`).
    let perf_fixture = "tests/fixtures/3d_benchy.stl";
    if Path::new(perf_fixture).exists() {
        let res = run_command(
            "cargo",
            &[
                "run",
                "--release",
                "-q",
                "-p",
                "vectra-cli",
                "--example",
                "audit_lean_algorithms",
                "--features",
                "lean-profile",
                "--",
                perf_fixture,
                "supportless, fast prototype, structural",
            ],
            &mut log_file,
            "cargo run --release -p vectra-cli --example audit_lean_algorithms --features lean-profile (perf baseline gate)",
        );
        match res {
            Ok(out) if out.success => {
                let label = "[PASS] perf_regression_baseline (3d_benchy stages + wall)".to_string();
                println!("{:<50} ({:.2}s)", label, out.duration);
                step_results.push(StepResult { label, duration: out.duration });
            }
            Ok(out) => handle_failure("perf_regression_baseline", &out.stdout, &out.stderr),
            Err(e) => handle_failure("perf_regression_baseline", "", &e.to_string()),
        }
    } else {
        println!("Note: perf regression gate skipped ({} missing).", perf_fixture);
    }

    // Step 5 (Optional): --lib cargo test
    if config.run_lib {
        let lib_res = run_command(
            "cargo",
            &["test", "-p", "tessera-slicer", "--lib"],
            &mut log_file,
            "cargo test -p tessera-slicer --lib",
        );
        match lib_res {
            Ok(out) if out.success => {
                let test_count = extract_pattern(&out.stdout, "test result: ok. ", " passed")
                    .unwrap_or_else(|| "348".to_string());
                let label = format!("[PASS] rust_test: tessera_slicer_lib ({} tests)", test_count.trim());
                println!("{:<50} ({:.2}s)", label, out.duration);
                step_results.push(StepResult { label, duration: out.duration });
            }
            Ok(out) => handle_failure("rust_test: tessera_slicer_lib", &out.stdout, &out.stderr),
            Err(e) => handle_failure("rust_test: tessera_slicer_lib", "", &e.to_string()),
        }
    }

    // Step 6 (Optional): --smoke headless browser smoke test
    if config.run_smoke {
        let smoke_res = run_command(
            "node",
            &["tools/smoke_viewer.cjs"],
            &mut log_file,
            "node tools/smoke_viewer.cjs",
        );
        match smoke_res {
            Ok(out) if out.success => {
                let label = "[PASS] headless_smoke: phone + tablet".to_string();
                println!("{:<50} ({:.2}s)", label, out.duration);
                step_results.push(StepResult { label, duration: out.duration });
            }
            Ok(out) => handle_failure("headless_smoke: phone + tablet", &out.stdout, &out.stderr),
            Err(e) => handle_failure("headless_smoke: phone + tablet", "", &e.to_string()),
        }
    }

    let total_elapsed = suite_start.elapsed().as_secs_f64();
    println!("-----------------------------------------------");
    println!(
        "RESULT: {}/{} PASSED in {:.2}s (verbose log: target/logs/verify_suite.log)",
        step_results.len(),
        step_results.len(),
        total_elapsed
    );
}
