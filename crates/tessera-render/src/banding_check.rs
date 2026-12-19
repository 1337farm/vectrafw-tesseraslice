//! Automated surface-banding & concentric Moiré regression detector.
//!
//! Catches both:
//! 1. High-frequency (1–2 px) bead-cap / shadow-map striations (e.g. overhang
//!    black shadow rings), via vertical first-difference standard deviation
//!    (`vert_diff_std`).
//! 2. Mid-frequency (3–10 px) concentric Moiré bullseye rings (e.g. depth-buffer
//!    finite-difference beating against 0.20 mm print layers), via 2D quadratic
//!    surface residual (`quad_residual_std`, `quad_residual_p95`) and 3×3
//!    box-filtered mid-band residual energy (`mid_band_std`).
//!
//! Operates on the dominant RGB channel in each ROI so crimson/saturated
//! filaments keep full 0..255 signal-to-noise ratio (Rec. 709 luminance
//! attenuates pure red by 4.7×). Zero external crate dependencies; WASM-safe.

/// Rectangular pixel region of interest `[y0, y1) × [x0, x1)` in an image.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PatchRoi {
    pub name: &'static str,
    pub y0: usize,
    pub y1: usize,
    pub x0: usize,
    pub x1: usize,
}

/// Measured banding statistics for a single [`PatchRoi`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BandingMetrics {
    /// Dominant RGB channel index (`0 = R`, `1 = G`, `2 = B`) in the ROI.
    pub dominant_channel: usize,
    /// Standard deviation of `(pixel - quadratic_surface_fit)` in 0..255 units.
    pub quad_residual_std: f32,
    /// Standard deviation of the 3×3 box-filtered quadratic residual, isolating
    /// 3–10 px wide concentric/periodic Moiré bands from 1-px dither noise.
    pub mid_band_std: f32,
    /// 95th percentile of `|pixel - quadratic_surface_fit|` in 0..255 units.
    pub quad_residual_p95: f32,
    /// Standard deviation of 1-px vertical finite differences `I[y+1, x] - I[y, x]`,
    /// catching 1–2 px horizontal layer striations and shadow-acne rings.
    pub vert_diff_std: f32,
}

/// Upper bounds for [`check_patch_banding`]. Exceeding any bound fails the check.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BandingThresholds {
    pub max_quad_std: f32,
    pub max_mid_band_std: f32,
    pub max_quad_p95: f32,
    pub max_vert_diff_std: f32,
}

/// Named ROI + threshold pair for a render mode.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BandingRule {
    pub roi: PatchRoi,
    pub thresholds: BandingThresholds,
}

/// Canonical 800×600 Benchy (`layer=160, t=1.0`) curved bow & hawsehole ROIs
/// for View 2: Fast Photo (`--v2 --realistic`).
///
/// Thresholds sit cleanly between the fixed Pass v46 multi-radius plane-fit
/// render and the banded v28 (1-px shadow rings) / v45 (4–6 px Moiré rings)
/// renders so either regression fails immediately.
pub const BENCHY_FAST_PHOTO_RULES: &[BandingRule] = &[
    BandingRule {
        roi: PatchRoi {
            name: "LeftBowMid",
            y0: 452,
            y1: 482,
            x0: 435,
            x1: 480,
        },
        thresholds: BandingThresholds {
            max_quad_std: 3.0,
            max_mid_band_std: 2.3,
            max_quad_p95: 6.5,
            max_vert_diff_std: 5.0,
        },
    },
    BandingRule {
        roi: PatchRoi {
            name: "HullBelow",
            y0: 468,
            y1: 492,
            x0: 435,
            x1: 485,
        },
        thresholds: BandingThresholds {
            max_quad_std: 2.6,
            max_mid_band_std: 1.9,
            max_quad_p95: 5.2,
            max_vert_diff_std: 5.0,
        },
    },
    BandingRule {
        roi: PatchRoi {
            name: "RightBow",
            y0: 445,
            y1: 478,
            x0: 552,
            x1: 576,
        },
        thresholds: BandingThresholds {
            max_quad_std: 7.0,
            max_mid_band_std: 5.8,
            max_quad_p95: 15.0,
            max_vert_diff_std: 6.0,
        },
    },
];

/// Canonical 800×600 Benchy (`layer=160, t=1.0`) curved bow & hawsehole ROIs
/// for View 1: Slicer / CAD (`--v2 --editor`).
pub const BENCHY_SLICER_CAD_RULES: &[BandingRule] = &[
    BandingRule {
        roi: PatchRoi {
            name: "HullBelow",
            y0: 468,
            y1: 492,
            x0: 435,
            x1: 485,
        },
        thresholds: BandingThresholds {
            max_quad_std: 1.4,
            max_mid_band_std: 1.0,
            max_quad_p95: 2.8,
            max_vert_diff_std: 4.0,
        },
    },
    BandingRule {
        roi: PatchRoi {
            name: "RightBow",
            y0: 445,
            y1: 478,
            x0: 552,
            x1: 576,
        },
        thresholds: BandingThresholds {
            max_quad_std: 8.0,
            max_mid_band_std: 6.5,
            max_quad_p95: 15.0,
            max_vert_diff_std: 8.0,
        },
    },
];

/// Solve a 6×6 symmetric linear system `A x = b` via Gaussian elimination with
/// partial pivoting.
fn solve_6x6(mut a: [[f64; 6]; 6], mut b: [f64; 6]) -> [f64; 6] {
    for col in 0..6 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for row in (col + 1)..6 {
            let v = a[row][col].abs();
            if v > best {
                best = v;
                pivot = row;
            }
        }
        if pivot != col {
            a.swap(col, pivot);
            b.swap(col, pivot);
        }
        let diag = a[col][col];
        if diag.abs() < 1e-12 {
            continue;
        }
        for row in (col + 1)..6 {
            let factor = a[row][col] / diag;
            a[row][col] = 0.0;
            for k in (col + 1)..6 {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0f64; 6];
    for row in (0..6).rev() {
        let mut sum = b[row];
        for k in (row + 1)..6 {
            sum -= a[row][k] * x[k];
        }
        let diag = a[row][row];
        x[row] = if diag.abs() < 1e-12 { 0.0 } else { sum / diag };
    }
    x
}

fn std_dev(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    let var = vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n;
    var.sqrt()
}

/// Measure 2D quadratic surface residual, 3×3 mid-band Moiré energy, and 1-px
/// vertical striation energy inside `roi` on an interleaved 8-bit RGB buffer.
pub fn analyze_patch_banding(
    rgb: &[u8],
    width: usize,
    height: usize,
    roi: PatchRoi,
) -> BandingMetrics {
    assert!(
        rgb.len() >= width * height * 3,
        "RGB buffer too small for {width}x{height}"
    );
    assert!(
        roi.y0 < roi.y1 && roi.y1 <= height && roi.x0 < roi.x1 && roi.x1 <= width,
        "ROI {:?} out of bounds for {width}x{height}",
        roi
    );
    let h = roi.y1 - roi.y0;
    let w = roi.x1 - roi.x0;
    assert!(h >= 4 && w >= 4, "ROI must be at least 4x4 pixels");

    // Pick the dominant RGB channel in the ROI so red/blue/green filaments all
    // retain full 0..255 dynamic range.
    let mut ch_sum = [0u64; 3];
    for y in roi.y0..roi.y1 {
        let row_off = y * width * 3;
        for x in roi.x0..roi.x1 {
            let p = row_off + x * 3;
            ch_sum[0] += rgb[p] as u64;
            ch_sum[1] += rgb[p + 1] as u64;
            ch_sum[2] += rgb[p + 2] as u64;
        }
    }
    let mut dominant_channel = 0usize;
    if ch_sum[1] > ch_sum[dominant_channel] {
        dominant_channel = 1;
    }
    if ch_sum[2] > ch_sum[dominant_channel] {
        dominant_channel = 2;
    }

    let mut patch = vec![0.0f64; h * w];
    for ly in 0..h {
        let row_off = (roi.y0 + ly) * width * 3;
        for lx in 0..w {
            let p = row_off + (roi.x0 + lx) * 3;
            patch[ly * w + lx] = rgb[p + dominant_channel] as f64;
        }
    }

    // Fit smooth 2D quadratic shading surface z(x, y) = c0 + c1*x + c2*y + c3*x^2 + c4*x*y + c5*y^2.
    let mut ata = [[0.0f64; 6]; 6];
    let mut atb = [0.0f64; 6];
    let half_w = (w as f64) * 0.5;
    let half_h = (h as f64) * 0.5;
    for ly in 0..h {
        let yn = (ly as f64 - half_h) / half_h.max(1.0);
        for lx in 0..w {
            let xn = (lx as f64 - half_w) / half_w.max(1.0);
            let basis = [1.0, xn, yn, xn * xn, xn * yn, yn * yn];
            let val = patch[ly * w + lx];
            for i in 0..6 {
                atb[i] += basis[i] * val;
                for j in 0..6 {
                    ata[i][j] += basis[i] * basis[j];
                }
            }
        }
    }
    let coef = solve_6x6(ata, atb);

    let mut residual = vec![0.0f64; h * w];
    let mut abs_residual = Vec::with_capacity(h * w);
    for ly in 0..h {
        let yn = (ly as f64 - half_h) / half_h.max(1.0);
        for lx in 0..w {
            let xn = (lx as f64 - half_w) / half_w.max(1.0);
            let pred = coef[0]
                + coef[1] * xn
                + coef[2] * yn
                + coef[3] * xn * xn
                + coef[4] * xn * yn
                + coef[5] * yn * yn;
            let r = patch[ly * w + lx] - pred;
            residual[ly * w + lx] = r;
            abs_residual.push(r.abs());
        }
    }

    let quad_residual_std = std_dev(&residual) as f32;

    abs_residual.sort_by(|a, b| a.total_cmp(b));
    let p95_pos = 0.95 * ((abs_residual.len() - 1) as f64);
    let lo = p95_pos.floor() as usize;
    let hi = p95_pos.ceil() as usize;
    let frac = p95_pos - (lo as f64);
    let quad_residual_p95 =
        (abs_residual[lo] * (1.0 - frac) + abs_residual[hi] * frac) as f32;

    // 3×3 box filter on the residual isolates 3–10 px periodic Moiré bands
    // while attenuating 1-px uncorrelated dither/Monte Carlo noise.
    let mut mid_band = Vec::with_capacity((h - 2) * (w - 2));
    for ly in 1..(h - 1) {
        for lx in 1..(w - 1) {
            let mut sum = 0.0;
            for dy in 0..3 {
                let row = (ly + dy - 1) * w;
                for dx in 0..3 {
                    sum += residual[row + lx + dx - 1];
                }
            }
            mid_band.push(sum / 9.0);
        }
    }
    let mid_band_std = std_dev(&mid_band) as f32;

    // 1-px vertical difference std catches high-frequency 1–2 px layer striations.
    let mut vdiff = Vec::with_capacity((h - 1) * w);
    for ly in 0..(h - 1) {
        for lx in 0..w {
            vdiff.push(patch[(ly + 1) * w + lx] - patch[ly * w + lx]);
        }
    }
    let vert_diff_std = std_dev(&vdiff) as f32;

    BandingMetrics {
        dominant_channel,
        quad_residual_std,
        mid_band_std,
        quad_residual_p95,
        vert_diff_std,
    }
}

/// Evaluate `roi` against `thresholds`, returning `Err(report)` if any banding
/// metric exceeds its upper bound.
pub fn check_patch_banding(
    rgb: &[u8],
    width: usize,
    height: usize,
    roi: PatchRoi,
    thresholds: BandingThresholds,
) -> Result<BandingMetrics, String> {
    let m = analyze_patch_banding(rgb, width, height, roi);
    let mut failures = Vec::new();
    if m.quad_residual_std > thresholds.max_quad_std {
        failures.push(format!(
            "quad_residual_std={:.2} > {:.2}",
            m.quad_residual_std, thresholds.max_quad_std
        ));
    }
    if m.mid_band_std > thresholds.max_mid_band_std {
        failures.push(format!(
            "mid_band_std={:.2} > {:.2}",
            m.mid_band_std, thresholds.max_mid_band_std
        ));
    }
    if m.quad_residual_p95 > thresholds.max_quad_p95 {
        failures.push(format!(
            "quad_residual_p95={:.2} > {:.2}",
            m.quad_residual_p95, thresholds.max_quad_p95
        ));
    }
    if m.vert_diff_std > thresholds.max_vert_diff_std {
        failures.push(format!(
            "vert_diff_std={:.2} > {:.2}",
            m.vert_diff_std, thresholds.max_vert_diff_std
        ));
    }
    if failures.is_empty() {
        Ok(m)
    } else {
        Err(format!(
            "BANDING DETECTED in ROI '{}' [{}:{}, {}:{}]: {} (full: {:?})",
            roi.name,
            roi.y0,
            roi.y1,
            roi.x0,
            roi.x1,
            failures.join(", "),
            m
        ))
    }
}

/// Evaluate all rules for an image, collecting every failing ROI into one
/// diagnostic error message.
pub fn check_all_banding_rules(
    label: &str,
    rgb: &[u8],
    width: usize,
    height: usize,
    rules: &[BandingRule],
) -> Result<Vec<(&'static str, BandingMetrics)>, String> {
    let mut results = Vec::with_capacity(rules.len());
    let mut errors = Vec::new();
    for rule in rules {
        match check_patch_banding(rgb, width, height, rule.roi, rule.thresholds) {
            Ok(m) => results.push((rule.roi.name, m)),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(results)
    } else {
        Err(format!(
            "[{label}] Banding regression test FAILED:\n  - {}",
            errors.join("\n  - ")
        ))
    }
}

/// Minimal binary PPM (`P6`) parser returning `(width, height, rgb_bytes)`.
pub fn parse_ppm_p6(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let mut i = 0usize;
    let mut tokens: Vec<String> = Vec::with_capacity(4);
    while tokens.len() < 4 && i < bytes.len() {
        // Skip whitespace and `# ... \n` comments.
        while i < bytes.len() {
            if bytes[i] == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else if bytes[i].is_ascii_whitespace() {
                i += 1;
            } else {
                break;
            }
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'#' {
            i += 1;
        }
        if start == i {
            break;
        }
        tokens.push(String::from_utf8_lossy(&bytes[start..i]).into_owned());
    }
    if tokens.len() < 4 || tokens[0] != "P6" {
        return Err(format!("invalid P6 PPM header: {tokens:?}"));
    }
    let w: usize = tokens[1]
        .parse()
        .map_err(|_| format!("invalid PPM width: {}", tokens[1]))?;
    let h: usize = tokens[2]
        .parse()
        .map_err(|_| format!("invalid PPM height: {}", tokens[2]))?;
    let maxval: usize = tokens[3]
        .parse()
        .map_err(|_| format!("invalid PPM maxval: {}", tokens[3]))?;
    if maxval != 255 {
        return Err(format!("unsupported PPM maxval: {maxval} (expected 255)"));
    }
    // P6 specifies exactly one whitespace byte between maxval and pixel payload.
    if i >= bytes.len() || !bytes[i].is_ascii_whitespace() {
        return Err("missing whitespace delimiter after PPM header".into());
    }
    i += 1;
    let expected = w * h * 3;
    if bytes.len() < i + expected {
        return Err(format!(
            "truncated PPM payload: need {expected} bytes, got {}",
            bytes.len().saturating_sub(i)
        ));
    }
    Ok((w, h, bytes[i..i + expected].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_curved_bow_patch(w: usize, h: usize, add_fn: impl Fn(usize, usize) -> f64) -> Vec<u8> {
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            let yn = (y as f64) / (h as f64) * 2.0 - 1.0;
            for x in 0..w {
                let xn = (x as f64) / (w as f64) * 2.0 - 1.0;
                // Smooth curved crimson PLA shading (matches Benchy bow luminance).
                let base = 132.0 + 24.0 * xn - 18.0 * yn - 12.0 * xn * xn - 8.0 * yn * yn;
                let r = (base + add_fn(x, y)).clamp(0.0, 255.0).round() as u8;
                let idx = (y * w + x) * 3;
                rgb[idx] = r;
                rgb[idx + 1] = 2;
                rgb[idx + 2] = 6;
            }
        }
        rgb
    }

    #[test]
    fn smooth_curved_hull_gradient_passes_banding_check() {
        let (w, h) = (48, 36);
        let rgb = make_curved_bow_patch(w, h, |_, _| 0.0);
        let roi = PatchRoi {
            name: "SmoothBow",
            y0: 0,
            y1: h,
            x0: 0,
            x1: w,
        };
        let m = check_patch_banding(
            &rgb,
            w,
            h,
            roi,
            BENCHY_FAST_PHOTO_RULES[0].thresholds,
        )
        .expect("smooth curved gradient must pass");
        assert_eq!(m.dominant_channel, 0, "crimson red channel selected");
        assert!(
            m.quad_residual_std < 0.4,
            "smooth quadratic bow residual should be near zero, got {}",
            m.quad_residual_std
        );
        assert!(m.mid_band_std < 0.2);
    }

    #[test]
    fn concentric_moire_rings_fail_banding_check() {
        // Synthesize 5-px concentric Moiré bullseye rings (amplitude 8 / 255),
        // matching the Pass v45 depth_n ±2px finite-difference artifact.
        let (w, h) = (48, 36);
        let rgb = make_curved_bow_patch(w, h, |x, y| {
            let dx = x as f64 - 46.0;
            let dy = y as f64 - 18.0;
            let dist = (dx * dx + dy * dy).sqrt();
            8.0 * (dist * std::f64::consts::TAU / 5.0).sin()
        });
        let roi = PatchRoi {
            name: "MoireBow",
            y0: 0,
            y1: h,
            x0: 0,
            x1: w,
        };
        let err = check_patch_banding(
            &rgb,
            w,
            h,
            roi,
            BENCHY_FAST_PHOTO_RULES[0].thresholds,
        )
        .expect_err("5-px concentric Moiré rings MUST fail banding check");
        assert!(
            err.contains("BANDING DETECTED") && err.contains("mid_band_std"),
            "error should flag mid_band_std: {err}"
        );
    }

    #[test]
    fn high_freq_shadow_rings_fail_banding_check() {
        // Synthesize 2-px horizontal black shadow/bead-cap rings (amplitude 25 / 255),
        // matching the Pass v28 overhang shadow-ring artifact.
        let (w, h) = (48, 36);
        let rgb = make_curved_bow_patch(w, h, |_, y| if y % 2 == 0 { 25.0 } else { -25.0 });
        let roi = PatchRoi {
            name: "ShadowRingsBow",
            y0: 0,
            y1: h,
            x0: 0,
            x1: w,
        };
        let err = check_patch_banding(
            &rgb,
            w,
            h,
            roi,
            BENCHY_FAST_PHOTO_RULES[0].thresholds,
        )
        .expect_err("2-px shadow rings MUST fail banding check");
        assert!(
            err.contains("vert_diff_std") && err.contains("quad_residual_std"),
            "error should flag vert_diff_std and quad_residual_std: {err}"
        );
    }

    #[test]
    fn ppm_p6_roundtrip_parses_rgb() {
        let mut raw = b"P6\n# test comment\n2 2\n255\n".to_vec();
        let pixels = vec![10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120];
        raw.extend_from_slice(&pixels);
        let (w, h, out) = parse_ppm_p6(&raw).expect("valid P6 PPM parses");
        assert_eq!((w, h), (2, 2));
        assert_eq!(out, pixels);
    }
}
