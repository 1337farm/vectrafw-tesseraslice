//! End-to-end headless GPU render regression test for curved-bow / port-hole
//! banding, vertical/curved ripples, and port-hole rim edge firmness across
//! BOTH View 1 (Slicer / CAD) and View 2 (Fast Photo).
//!
//! Renders `tests/fixtures/3d_benchy_prusa_no_skirt.gcode` at 800×600 using
//! `layer-viz-headless` and validates:
//! 1. 2D quadratic surface residual + mid-band Moiré + 1-px vertical striations.
//! 2. Deterministic CV Difference-of-Gaussians + 8-connected-component PCA
//!    elongated ripple-blob detection left AND right of the port hole.
//! 3. Sobel gradient edge firmness on the port-hole (hawsehole) rim so
//!    anti-banding filters never round out crisp geometric edges.

use std::path::PathBuf;
use std::process::Command;

use tessera_render::banding_check::{
    check_all_banding_rules, check_all_ripple_blob_rules, measure_edge_firmness, measure_radial_collar_overshoot, parse_ppm_p6,
    BandingRule, RippleBlobRule, BENCHY_FAST_PHOTO_BLOB_RULES, BENCHY_FAST_PHOTO_RULES,
    BENCHY_PORTHOLE_RIM_ROI, BENCHY_SLICER_CAD_BLOB_RULES, BENCHY_SLICER_CAD_RULES,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn render_and_check_mode(
    mode_name: &str,
    mode_flag: &str,
    quad_rules: &[BandingRule],
    blob_rules: &[RippleBlobRule],
    rim_grad_p95_range: (f32, f32),
    max_porthole_dark_px: usize,
) {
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

    // 1. Quadratic residual + mid-band Moiré + 1-px vertical striations
    let metrics = check_all_banding_rules(mode_name, &rgb, w, h, quad_rules)
        .unwrap_or_else(|err| panic!("{err}"));
    for (roi_name, m) in metrics {
        eprintln!(
            "[{mode_name}] {roi_name}: quad_std={:.2} mid_band_std={:.2} p95={:.2} vdiff={:.2}",
            m.quad_residual_std, m.mid_band_std, m.quad_residual_p95, m.vert_diff_std
        );
    }

    // 2. Deterministic CV DoG + connected-component elongated ripple-blob check
    let blobs = check_all_ripple_blob_rules(mode_name, &rgb, w, h, blob_rules)
        .unwrap_or_else(|err| panic!("{err}"));
    for (roi_name, r) in blobs {
        eprintln!(
            "[{mode_name}] CV-Blob {roi_name}: blobs={} area={}px max_blob={}px dog_p95={:.2} max_elong={:.2}",
            r.ripple_blob_count, r.total_ripple_area, r.max_blob_area, r.dog_p95, r.max_elongation
        );
    }

    // 3. Port-hole rim edge-firmness check (fails if rim edges are rounded/over-blurred)
    let rim = measure_edge_firmness(&rgb, w, h, BENCHY_PORTHOLE_RIM_ROI);
    eprintln!(
        "[{mode_name}] PortHoleRim firmness: grad_p90={:.1} grad_p95={:.1} sharp_px={}",
        rim.grad_p90, rim.grad_p95, rim.sharp_edge_pixels
    );
    let (min_rim, max_rim) = rim_grad_p95_range;
    assert!(
        rim.grad_p95 >= min_rim && rim.grad_p95 <= max_rim,
        "[{mode_name}] Port-hole rim edge firmness out of clean range [{:.1}, {:.1}]: grad_p95={:.1} (<min = rounded/soft, >max = jagged/pixelated)",
        min_rim,
        max_rim,
        rim.grad_p95
    );

    // 4. Port-hole dark-crater regression check (catches pitch-black overhang/recess
    //    crushing inside the hawsehole; PT v30 reference has 0 pixels with R < 30).
    let mut dark_px = 0usize;
    let mut min_r = 255u8;
    for y in 440..478 {
        let row = y * w * 3;
        for x in 495..542 {
            let r = rgb[row + x * 3];
            if r < min_r {
                min_r = r;
            }
            if r < 30 {
                dark_px += 1;
            }
        }
    }
    eprintln!("[{mode_name}] PortHole dark-crater check: min_r={min_r} dark(<30)={dark_px}px (max {max_porthole_dark_px}px)");
    assert!(
        dark_px <= max_porthole_dark_px,
        "[{mode_name}] Port-hole has {dark_px} pitch-black (<30) pixels (max {max_porthole_dark_px}); min_r={min_r}"
    );

    // 5. Port-hole concentric bullseye halo regression check:
    //    Measures the radial overshoot of the outer collar ring (r = 15..17 px)
    //    above the surrounding bow hull (r = 19..22 px) around port-hole center
    //    (518, 458) with 1.18x horizontal aspect. The PT v30 reference has a
    //    gentle collar rise of ~30 sRGB; a bloated bullseye halo spikes to >55.
    let collar_overshoot = measure_radial_collar_overshoot(
        &rgb,
        w,
        h,
        518.0,
        458.0,
        1.18,
        (15.0, 17.0),
        (19.0, 22.0),
    );
    eprintln!(
        "[{mode_name}] PortHole bullseye-halo check: collar_overshoot={collar_overshoot:+.1} sRGB (max +38.0)"
    );
    assert!(
        collar_overshoot <= 38.0,
        "[{mode_name}] Port-hole has a concentric bullseye halo: outer collar (r=15..17) overshoots hull (r=19..22) by {collar_overshoot:+.1} sRGB (max +38.0)"
    );
}

#[test]
fn fast_photo_benchy_bow_has_no_banding() {
    render_and_check_mode(
        "FastPhoto",
        "--realistic",
        BENCHY_FAST_PHOTO_RULES,
        BENCHY_FAST_PHOTO_BLOB_RULES,
        (45.0, 72.0),
        5,
    );
}

#[test]
fn slicer_cad_benchy_bow_has_no_banding() {
    render_and_check_mode(
        "SlicerCAD",
        "--editor",
        BENCHY_SLICER_CAD_RULES,
        BENCHY_SLICER_CAD_BLOB_RULES,
        (50.0, 70.0),
        12,
    );
}

fn render_perf_tier_rgb(mode_flag: &str, tier: u8, tag: &str) -> (usize, usize, Vec<u8>) {
    let bin = env!("CARGO_BIN_EXE_layer-viz-headless");
    let fixture = repo_root().join("tests/fixtures/3d_benchy_prusa_no_skirt.gcode");
    let out_ppm = std::env::temp_dir().join(format!(
        "tessera_orbit_tier_{}_{}_t{}_{}.ppm",
        tag,
        mode_flag.trim_start_matches('-'),
        tier,
        std::process::id()
    ));
    let _ = std::fs::remove_file(&out_ppm);
    let tier_str = tier.to_string();
    let mut cmd = Command::new(bin);
    cmd.args([
        fixture.to_str().unwrap(),
        "--v2",
        mode_flag,
        "--perf-tier",
        &tier_str,
        "--layer",
        "160",
        "--t",
        "1.0",
        "--w",
        "400",
        "--h",
        "300",
        "--spp",
        "0",
        "--no-resume",
        "--out",
        out_ppm.to_str().unwrap(),
    ]);
    if std::env::var_os("VK_ICD_FILENAMES").is_none() {
        let lvp = PathBuf::from("/usr/share/vulkan/icd.d/lvp_icd.x86_64.json");
        if lvp.exists() {
            cmd.env("VK_ICD_FILENAMES", lvp);
        }
    }
    let status = cmd.status().expect("spawn layer-viz-headless");
    assert!(status.success(), "layer-viz-headless failed for {mode_flag} tier {tier}");
    let bytes = std::fs::read(&out_ppm).expect("read PPM");
    let _ = std::fs::remove_file(&out_ppm);
    parse_ppm_p6(&bytes).expect("parse PPM")
}

/// Regression test for orbit/touch shading loss in both Slicer (`--editor`) and
/// Render (`--realistic`) modes when dynamic perf scaling enters Tier 2/3
/// (skipping GTAO and binding `dummy_ao_view`).
#[test]
fn perf_tier_orbit_preserves_shading_slicer_and_fast_photo() {
    for (name, flag) in [("SlicerCAD", "--editor"), ("FastPhoto", "--realistic")] {
        let (w0, h0, rgb0) = render_perf_tier_rgb(flag, 0, "base");
        for tier in [1u8, 2u8, 3u8] {
            let (wt, ht, rgbt) = render_perf_tier_rgb(flag, tier, "orbit");
            assert_eq!((w0, h0), (wt, ht));
            let sum_abs: u64 = rgb0
                .iter()
                .zip(rgbt.iter())
                .map(|(&a, &b)| a.abs_diff(b) as u64)
                .sum();
            let mae = sum_abs as f64 / rgb0.len() as f64;
            let (mut m_sum, mut m_cnt) = (0u64, 0u64);
            for (c0, ct) in rgb0.chunks_exact(3).zip(rgbt.chunks_exact(3)) {
                if c0[0] > c0[1].saturating_add(30) {
                    m_sum += c0[0].abs_diff(ct[0]) as u64
                        + c0[1].abs_diff(ct[1]) as u64
                        + c0[2].abs_diff(ct[2]) as u64;
                    m_cnt += 3;
                }
            }
            let model_mae = m_sum as f64 / m_cnt.max(1) as f64;
            let max_full = match tier { 1 => 3.0, 2 => 11.0, _ => 16.0 };
            let max_model = match tier { 1 => 5.0, 2 => 22.0, _ => 26.0 };
            eprintln!("[{name}] perf_tier 0 vs {tier}: full MAE = {mae:.2}, model MAE = {model_mae:.2} sRGB");
            assert!(
                mae < max_full && model_mae < max_model,
                "[{name}] perf_tier {tier} shading diverged from tier 0 (full MAE={mae:.2}, model MAE={model_mae:.2}; check dummy_ao_view normal sentinel)"
            );
        }
    }
}
