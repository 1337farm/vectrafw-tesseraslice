//! End-to-end headless GPU render regression test for curved-bow / hawsehole
//! banding (both 1–2 px black shadow rings AND 3–10 px concentric Moiré rings)
//! across BOTH View 1 (Slicer / CAD) and View 2 (Fast Photo).
//!
//! Renders `tests/fixtures/3d_benchy_prusa_no_skirt.gcode` at 800×600 using
//! `layer-viz-headless` and validates the curved hull patches around the
//! hawsehole against `tessera_render::banding_check`.

use std::path::PathBuf;
use std::process::Command;

use tessera_render::banding_check::{
    check_all_banding_rules, parse_ppm_p6, BandingRule, BENCHY_FAST_PHOTO_RULES,
    BENCHY_SLICER_CAD_RULES,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn render_and_check_mode(mode_name: &str, mode_flag: &str, rules: &[BandingRule]) {
    let bin = env!("CARGO_BIN_EXE_layer-viz-headless");
    let fixture = repo_root().join("tests/fixtures/3d_benchy_prusa_no_skirt.gcode");
    assert!(
        fixture.exists(),
        "Benchy G-code fixture missing at {}",
        fixture.display()
    );

    let out_ppm = std::env::temp_dir().join(format!(
        "tessera_banding_regression_{}_{}.ppm",
        mode_name.to_lowercase().replace(' ', "_"),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&out_ppm);

    let mut cmd = Command::new(bin);
    cmd.args([
        fixture.to_str().unwrap(),
        "--v2",
        mode_flag,
        "--layer",
        "160",
        "--t",
        "1.0",
        "--w",
        "800",
        "--h",
        "600",
        "--spp",
        "0",
        "--no-resume",
        "--out",
        out_ppm.to_str().unwrap(),
    ]);
    // Ensure software Vulkan (Lavapipe) is discoverable on headless Linux if
    // the caller did not already configure a Vulkan ICD.
    if std::env::var_os("VK_ICD_FILENAMES").is_none() {
        let lvp = PathBuf::from("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json");
        if lvp.exists() {
            cmd.env("VK_ICD_FILENAMES", lvp);
        }
    }

    let output = cmd
        .output()
        .unwrap_or_else(|e| panic!("failed to launch layer-viz-headless ({bin}): {e}"));
    assert!(
        output.status.success(),
        "layer-viz-headless failed for {mode_name} (status={:?}):\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let raw = std::fs::read(&out_ppm)
        .unwrap_or_else(|e| panic!("failed to read rendered PPM {}: {e}", out_ppm.display()));
    let _ = std::fs::remove_file(&out_ppm);

    let (w, h, rgb) = parse_ppm_p6(&raw).expect("rendered output must be valid P6 PPM");
    assert_eq!((w, h), (800, 600), "rendered resolution must be 800x600");

    let metrics = check_all_banding_rules(mode_name, &rgb, w, h, rules)
        .unwrap_or_else(|err| panic!("{err}"));
    for (roi_name, m) in metrics {
        eprintln!(
            "[{mode_name}] {roi_name}: quad_std={:.2} mid_band_std={:.2} p95={:.2} vdiff={:.2}",
            m.quad_residual_std, m.mid_band_std, m.quad_residual_p95, m.vert_diff_std
        );
    }
}

#[test]
fn fast_photo_benchy_bow_has_no_banding() {
    render_and_check_mode("FastPhoto", "--realistic", BENCHY_FAST_PHOTO_RULES);
}

#[test]
fn slicer_cad_benchy_bow_has_no_banding() {
    render_and_check_mode("SlicerCAD", "--editor", BENCHY_SLICER_CAD_RULES);
}
