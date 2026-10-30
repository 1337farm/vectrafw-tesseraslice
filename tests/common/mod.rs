//! Common test utilities, mock generators, and verification assertions for E2E tests.

use std::path::PathBuf;
use std::process::Command;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Returns the absolute path to the workspace root directory.
pub fn workspace_root() -> PathBuf {
    if let Ok(cargo_manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        let path = PathBuf::from(cargo_manifest);
        if path.ends_with("tests") {
            if let Some(parent) = path.parent() {
                return parent.to_path_buf();
            }
        }
        return path;
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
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
