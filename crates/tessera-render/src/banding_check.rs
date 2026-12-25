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


/// Result of deterministic CV Difference-of-Gaussians + 8-connected-component
/// elongated ripple/band blob detection inside a [`PatchRoi`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RippleBlobReport {
    /// Number of elongated (`elongation >= min_elongation`, `area >= min_blob_area`)
    /// positive or negative band/ripple blobs found in the ROI.
    pub ripple_blob_count: usize,
    /// Total pixel area covered by all elongated ripple/band blobs.
    pub total_ripple_area: usize,
    /// Area of the largest single elongated ripple/band blob.
    pub max_blob_area: usize,
    /// 95th percentile of `|DoG|` band-pass amplitude in 0..255 units.
    pub dog_p95: f32,
    /// Maximum PCA elongation ratio (`sqrt(lambda_max / max(lambda_min, 0.25))`)
    /// among detected blobs (high values = vertical/curved banded lines).
    pub max_elongation: f32,
}

/// Upper bounds for [`check_ripple_blobs`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RippleBlobThresholds {
    pub dog_threshold: f32,
    pub min_blob_area: usize,
    pub min_elongation: f32,
    pub max_ripple_blobs: usize,
    pub max_total_area: usize,
    pub max_dog_p95: f32,
}

/// Named ROI + CV ripple-blob rule.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RippleBlobRule {
    pub roi: PatchRoi,
    pub thresholds: RippleBlobThresholds,
}

/// Sobel gradient edge-firmness metrics for verifying geometric rims (such as
/// the Benchy hawsehole / port hole) stay crisp and un-rounded.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EdgeFirmnessMetrics {
    pub grad_p90: f32,
    pub grad_p95: f32,
    pub sharp_edge_pixels: usize,
}

/// Canonical 800×600 Benchy CV ripple-blob rules for View 2: Fast Photo.
/// Catches vertical/curved ripples both left AND right of the port hole
/// (fails v28, v45, and v46; passes v50).
pub const BENCHY_FAST_PHOTO_BLOB_RULES: &[RippleBlobRule] = &[
    RippleBlobRule {
        roi: PatchRoi {
            name: "RightOfPortHole",
            y0: 446,
            y1: 480,
            x0: 550,
            x1: 573,
        },
        thresholds: RippleBlobThresholds {
            dog_threshold: 2.2,
            min_blob_area: 12,
            min_elongation: 1.8,
            max_ripple_blobs: 5,
            max_total_area: 235,
            max_dog_p95: 7.0,
        },
    },
    RippleBlobRule {
        roi: PatchRoi {
            name: "LeftOfPortHole",
            y0: 454,
            y1: 486,
            x0: 435,
            x1: 486,
        },
        thresholds: RippleBlobThresholds {
            dog_threshold: 2.2,
            min_blob_area: 12,
            min_elongation: 1.8,
            max_ripple_blobs: 4,
            max_total_area: 160,
            max_dog_p95: 4.5,
        },
    },
];

/// Canonical 800×600 Benchy CV ripple-blob rules for View 1: Slicer / CAD.
pub const BENCHY_SLICER_CAD_BLOB_RULES: &[RippleBlobRule] = &[
    RippleBlobRule {
        roi: PatchRoi {
            name: "RightOfPortHole",
            y0: 446,
            y1: 480,
            x0: 550,
            x1: 573,
        },
        thresholds: RippleBlobThresholds {
            dog_threshold: 2.2,
            min_blob_area: 12,
            min_elongation: 1.8,
            max_ripple_blobs: 5,
            max_total_area: 320,
            max_dog_p95: 9.5,
        },
    },
    RippleBlobRule {
        roi: PatchRoi {
            name: "LeftOfPortHole",
            y0: 454,
            y1: 486,
            x0: 435,
            x1: 486,
        },
        thresholds: RippleBlobThresholds {
            dog_threshold: 2.2,
            min_blob_area: 12,
            min_elongation: 1.8,
            max_ripple_blobs: 3,
            max_total_area: 340,
            max_dog_p95: 7.2,
        },
    },
];

/// Canonical 800×600 Benchy hawsehole / port-hole rim ROI.
pub const BENCHY_PORTHOLE_RIM_ROI: PatchRoi = PatchRoi {
    name: "PortHoleRim",
    y0: 434,
    y1: 484,
    x0: 488,
    x1: 546,
};

fn gaussian_blur_2d(src: &[f64], w: usize, h: usize, sigma: f64) -> Vec<f64> {
    let r = ((3.0 * sigma).round() as usize).max(1);
    let mut k = vec![0.0f64; 2 * r + 1];
    let mut ksum = 0.0;
    for i in 0..k.len() {
        let x = (i as f64) - (r as f64);
        let v = (-0.5 * (x / sigma) * (x / sigma)).exp();
        k[i] = v;
        ksum += v;
    }
    for v in &mut k {
        *v /= ksum;
    }
    let mut tmp = vec![0.0f64; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, &kv) in k.iter().enumerate() {
                let sx = (x as isize + ki as isize - r as isize).clamp(0, (w - 1) as isize) as usize;
                acc += src[row + sx] * kv;
            }
            tmp[row + x] = acc;
        }
    }
    let mut out = vec![0.0f64; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, &kv) in k.iter().enumerate() {
                let sy = (y as isize + ki as isize - r as isize).clamp(0, (h - 1) as isize) as usize;
                acc += tmp[sy * w + x] * kv;
            }
            out[y * w + x] = acc;
        }
    }
    out
}

fn find_elongated_blobs(
    mask: &[bool],
    w: usize,
    h: usize,
    min_area: usize,
    min_elongation: f32,
) -> Vec<(usize, f32)> {
    let mut vis = vec![false; w * h];
    let mut queue = std::collections::VecDeque::new();
    let mut out = Vec::new();
    const DIRS: [(isize, isize); 8] = [
        (-1, 0), (1, 0), (0, -1), (0, 1),
        (-1, -1), (-1, 1), (1, -1), (1, 1),
    ];
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if !mask[idx] || vis[idx] {
                continue;
            }
            vis[idx] = true;
            queue.clear();
            queue.push_back((x, y));
            pts.clear();
            while let Some((cx, cy)) = queue.pop_front() {
                pts.push((cx as f64, cy as f64));
                for (dx, dy) in DIRS {
                    let nx = cx as isize + dx;
                    let ny = cy as isize + dy;
                    if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                        let nidx = (ny as usize) * w + (nx as usize);
                        if mask[nidx] && !vis[nidx] {
                            vis[nidx] = true;
                            queue.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }
            let area = pts.len();
            if area < min_area {
                continue;
            }
            let n = area as f64;
            let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
            let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
            let mut cxx = 0.0;
            let mut cyy = 0.0;
            let mut cxy = 0.0;
            for (px, py) in &pts {
                let dx = px - mx;
                let dy = py - my;
                cxx += dx * dx;
                cyy += dy * dy;
                cxy += dx * dy;
            }
            let denom = (n - 1.0).max(1.0);
            cxx /= denom;
            cyy /= denom;
            cxy /= denom;
            // Eigenvalues of 2x2 symmetric covariance matrix:
            let tr = cxx + cyy;
            let disc = ((cxx - cyy) * (cxx - cyy) + 4.0 * cxy * cxy).sqrt();
            let l_max = 0.5 * (tr + disc);
            let l_min = 0.5 * (tr - disc);
            let elong = (l_max.max(1e-4) / l_min.max(0.25)).sqrt() as f32;
            if elong >= min_elongation {
                out.push((area, elong));
            }
        }
    }
    out
}

/// Deterministic CV ripple & banded-line detector using Difference-of-Gaussians
/// (`sigma = 0.8` vs `sigma = 3.0`) followed by 8-connected-component PCA
/// elongated-blob analysis on both bright ridges and dark troughs.
pub fn detect_ripple_blobs(
    rgb: &[u8],
    width: usize,
    height: usize,
    roi: PatchRoi,
    dog_threshold: f32,
    min_blob_area: usize,
    min_elongation: f32,
) -> RippleBlobReport {
    assert!(rgb.len() >= width * height * 3);
    assert!(roi.y0 < roi.y1 && roi.y1 <= height && roi.x0 < roi.x1 && roi.x1 <= width);

    // Dominant channel inside ROI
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
    let mut dom = 0usize;
    if ch_sum[1] > ch_sum[dom] { dom = 1; }
    if ch_sum[2] > ch_sum[dom] { dom = 2; }

    // Extract padded window (margin = 10 px) so Gaussian blur has zero ROI border artifacts
    let pad = 10usize;
    let wy0 = roi.y0.saturating_sub(pad);
    let wx0 = roi.x0.saturating_sub(pad);
    let wy1 = (roi.y1 + pad).min(height);
    let wx1 = (roi.x1 + pad).min(width);
    let ww = wx1 - wx0;
    let wh = wy1 - wy0;

    let mut win = vec![0.0f64; ww * wh];
    for ly in 0..wh {
        let row_off = (wy0 + ly) * width * 3;
        for lx in 0..ww {
            win[ly * ww + lx] = rgb[row_off + (wx0 + lx) * 3 + dom] as f64;
        }
    }
    let g_lo = gaussian_blur_2d(&win, ww, wh, 0.8);
    let g_hi = gaussian_blur_2d(&win, ww, wh, 3.0);

    let rw = roi.x1 - roi.x0;
    let rh = roi.y1 - roi.y0;
    let oy = roi.y0 - wy0;
    let ox = roi.x0 - wx0;
    let mut pos_mask = vec![false; rw * rh];
    let mut neg_mask = vec![false; rw * rh];
    let mut abs_dog = Vec::with_capacity(rw * rh);
    let thr = dog_threshold as f64;
    for y in 0..rh {
        for x in 0..rw {
            let d = g_lo[(oy + y) * ww + (ox + x)] - g_hi[(oy + y) * ww + (ox + x)];
            abs_dog.push(d.abs());
            if d > thr {
                pos_mask[y * rw + x] = true;
            } else if d < -thr {
                neg_mask[y * rw + x] = true;
            }
        }
    }
    abs_dog.sort_by(|a, b| a.total_cmp(b));
    let p95_pos = 0.95 * ((abs_dog.len() - 1) as f64);
    let lo = p95_pos.floor() as usize;
    let hi = p95_pos.ceil() as usize;
    let frac = p95_pos - (lo as f64);
    let dog_p95 = (abs_dog[lo] * (1.0 - frac) + abs_dog[hi] * frac) as f32;

    let mut blobs = find_elongated_blobs(&pos_mask, rw, rh, min_blob_area, min_elongation);
    blobs.extend(find_elongated_blobs(&neg_mask, rw, rh, min_blob_area, min_elongation));

    let ripple_blob_count = blobs.len();
    let total_ripple_area = blobs.iter().map(|b| b.0).sum();
    let max_blob_area = blobs.iter().map(|b| b.0).max().unwrap_or(0);
    let max_elongation = blobs.iter().map(|b| b.1).fold(0.0f32, f32::max);

    RippleBlobReport {
        ripple_blob_count,
        total_ripple_area,
        max_blob_area,
        dog_p95,
        max_elongation,
    }
}

/// Evaluate CV ripple-blob rules for an image, failing if elongated ripple
/// blobs exceed count, area, or band-pass amplitude limits.
pub fn check_all_ripple_blob_rules(
    label: &str,
    rgb: &[u8],
    width: usize,
    height: usize,
    rules: &[RippleBlobRule],
) -> Result<Vec<(&'static str, RippleBlobReport)>, String> {
    let mut results = Vec::with_capacity(rules.len());
    let mut errors = Vec::new();
    let mut fails = String::new();
    for rule in rules {
        let t = rule.thresholds;
        let r = detect_ripple_blobs(
            rgb,
            width,
            height,
            rule.roi,
            t.dog_threshold,
            t.min_blob_area,
            t.min_elongation,
        );
        fails.clear();
        if r.ripple_blob_count > t.max_ripple_blobs {
            let _ = core::fmt::Write::write_fmt(
                &mut fails,
                format_args!("blobs={} > {}", r.ripple_blob_count, t.max_ripple_blobs),
            );
        }
        if r.total_ripple_area > t.max_total_area {
            if !fails.is_empty() {
                fails.push_str(", ");
            }
            let _ = core::fmt::Write::write_fmt(
                &mut fails,
                format_args!("area={}px > {}px", r.total_ripple_area, t.max_total_area),
            );
        }
        if r.dog_p95 > t.max_dog_p95 {
            if !fails.is_empty() {
                fails.push_str(", ");
            }
            let _ = core::fmt::Write::write_fmt(
                &mut fails,
                format_args!("dog_p95={:.2} > {:.2}", r.dog_p95, t.max_dog_p95),
            );
        }
        if fails.is_empty() {
            results.push((rule.roi.name, r));
        } else {
            push_ripple_error(&mut errors, &rule.roi, &fails, &r);
        }
    }
    if errors.is_empty() {
        Ok(results)
    } else {
        Err(format!("[{label}] CV ripple-blob regression FAILED:
  - {}", errors.join("
  - ")))
    }
}

/// Measure Sobel gradient firmness on a geometric rim ROI (e.g. the port hole)
/// to ensure anti-banding filters never round or blur crisp feature edges.
pub fn measure_edge_firmness(
    rgb: &[u8],
    width: usize,
    height: usize,
    roi: PatchRoi,
) -> EdgeFirmnessMetrics {
    assert!(rgb.len() >= width * height * 3 && roi.y1 <= height && roi.x1 <= width);
    let rw = roi.x1 - roi.x0;
    let rh = roi.y1 - roi.y0;
    let mut ch_sum = [0u64; 3];
    for y in roi.y0..roi.y1 {
        let row = y * width * 3;
        for x in roi.x0..roi.x1 {
            let p = row + x * 3;
            ch_sum[0] += rgb[p] as u64;
            ch_sum[1] += rgb[p + 1] as u64;
            ch_sum[2] += rgb[p + 2] as u64;
        }
    }
    let mut dom = 0usize;
    if ch_sum[1] > ch_sum[dom] { dom = 1; }
    if ch_sum[2] > ch_sum[dom] { dom = 2; }

    let mut patch = vec![0.0f64; rw * rh];
    for ly in 0..rh {
        let row = (roi.y0 + ly) * width * 3;
        for lx in 0..rw {
            patch[ly * rw + lx] = rgb[row + (roi.x0 + lx) * 3 + dom] as f64;
        }
    }
    let at = |x: isize, y: isize| -> f64 {
        let cx = x.clamp(0, (rw - 1) as isize) as usize;
        let cy = y.clamp(0, (rh - 1) as isize) as usize;
        patch[cy * rw + cx]
    };
    let mut mags = Vec::with_capacity(rw * rh);
    let mut sharp_edge_pixels = 0usize;
    for y in 0..rh as isize {
        for x in 0..rw as isize {
            let gx = (-at(x-1, y-1) + at(x+1, y-1) - 2.0*at(x-1, y) + 2.0*at(x+1, y) - at(x-1, y+1) + at(x+1, y+1)) * 0.25;
            let gy = (-at(x-1, y-1) - 2.0*at(x, y-1) - at(x+1, y-1) + at(x-1, y+1) + 2.0*at(x, y+1) + at(x+1, y+1)) * 0.25;
            let m = (gx * gx + gy * gy).sqrt();
            if m > 20.0 {
                sharp_edge_pixels += 1;
            }
            mags.push(m);
        }
    }
    mags.sort_by(|a, b| a.total_cmp(b));
    let pct = |q: f64| -> f32 {
        let pos = q * ((mags.len() - 1) as f64);
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        let f = pos - (lo as f64);
        (mags[lo] * (1.0 - f) + mags[hi] * f) as f32
    };
    EdgeFirmnessMetrics {
        grad_p90: pct(0.90),
        grad_p95: pct(0.95),
        sharp_edge_pixels,
    }
}


/// Measures the concentric bullseye-halo overshoot of a raised circular collar
/// around `(cx, cy)` (with horizontal aspect `aspect_x`): returns
/// `mean_R(r in collar_r) - mean_R(r in hull_r)` in sRGB units.
///
/// A bloated depth-normal or rim-shadow bullseye ring spikes this value > +50,
/// whereas a clean physical rim stays close to the path-traced reference (~+30).
pub fn measure_radial_collar_overshoot(
    rgb: &[u8],
    width: usize,
    height: usize,
    cx: f64,
    cy: f64,
    aspect_x: f64,
    collar_r: (f64, f64),
    hull_r: (f64, f64),
) -> f32 {
    let max_r = collar_r.1.max(hull_r.1);
    let y0 = (cy - max_r - 2.0).floor().max(0.0) as usize;
    let y1 = ((cy + max_r + 2.0).ceil() as usize).min(height);
    let x0 = (cx - max_r * aspect_x - 2.0).floor().max(0.0) as usize;
    let x1 = ((cx + max_r * aspect_x + 2.0).ceil() as usize).min(width);
    let mut ring_sum = 0.0f64;
    let mut ring_cnt = 0usize;
    let mut hull_sum = 0.0f64;
    let mut hull_cnt = 0usize;
    for y in y0..y1 {
        let row = y * width * 3;
        let dy = y as f64 - cy;
        for x in x0..x1 {
            let dx = (x as f64 - cx) / aspect_x;
            let r = (dx * dx + dy * dy).sqrt();
            let v = rgb[row + x * 3] as f64;
            if r >= collar_r.0 && r <= collar_r.1 {
                ring_sum += v;
                ring_cnt += 1;
            } else if r >= hull_r.0 && r <= hull_r.1 {
                hull_sum += v;
                hull_cnt += 1;
            }
        }
    }
    ((ring_sum / ring_cnt.max(1) as f64) - (hull_sum / hull_cnt.max(1) as f64)) as f32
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
    #[test]
    fn cv_blob_detector_catches_vertical_and_curved_ripple_lines() {
        let (w, h) = (64, 48);
        let roi = PatchRoi { name: "Synth", y0: 4, y1: h - 4, x0: 4, x1: w - 4 };

        // 1. Smooth curved hull -> 0 elongated ripple blobs
        let smooth = make_curved_bow_patch(w, h, |_, _| 0.0);
        let rep_smooth = detect_ripple_blobs(&smooth, w, h, roi, 2.2, 12, 1.8);
        assert_eq!(rep_smooth.ripple_blob_count, 0, "smooth bow has zero ripple blobs: {rep_smooth:?}");

        // 2. Vertical banded lines (period 6 px, amp 7 / 255) -> caught as elongated blobs
        let vert = make_curved_bow_patch(w, h, |x, _| 7.0 * (x as f64 * std::f64::consts::TAU / 6.0).sin());
        let rep_vert = detect_ripple_blobs(&vert, w, h, roi, 2.2, 12, 1.8);
        assert!(
            rep_vert.ripple_blob_count >= 4 && rep_vert.max_elongation >= 2.5,
            "vertical banded lines MUST be caught by CV blob detector: {rep_vert:?}"
        );

        // 3. Curved concentric ripples -> caught as elongated blobs
        let curved = make_curved_bow_patch(w, h, |x, y| {
            let d = ((x as f64 + 8.0).powi(2) + (y as f64 - 24.0).powi(2)).sqrt();
            7.0 * (d * std::f64::consts::TAU / 6.0).sin()
        });
        let rep_curved = detect_ripple_blobs(&curved, w, h, roi, 2.2, 12, 1.8);
        assert!(
            rep_curved.ripple_blob_count >= 4 && rep_curved.total_ripple_area >= 150,
            "curved ripples MUST be caught by CV blob detector: {rep_curved:?}"
        );
    }

    #[test]
    fn edge_firmness_detector_catches_rounded_porthole_rim() {
        let (w, h) = (48, 48);
        let roi = PatchRoi { name: "Rim", y0: 2, y1: h - 2, x0: 2, x1: w - 2 };
        let mut crisp = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let d = ((x as f64 - 24.0).powi(2) + (y as f64 - 24.0).powi(2)).sqrt();
                let val = if d < 12.0 { 40u8 } else { 180u8 };
                let p = (y * w + x) * 3;
                crisp[p] = val;
            }
        }
        let m_crisp = measure_edge_firmness(&crisp, w, h, roi);
        // Simulate an over-blurred / rounded port-hole edge
        let ch: Vec<f64> = (0..w * h).map(|i| crisp[i * 3] as f64).collect();
        let blurred_ch = gaussian_blur_2d(&ch, w, h, 3.0);
        let mut rounded = vec![0u8; w * h * 3];
        for i in 0..w * h {
            rounded[i * 3] = blurred_ch[i].clamp(0.0, 255.0).round() as u8;
        }
        let m_round = measure_edge_firmness(&rounded, w, h, roi);
        assert!(
            m_crisp.grad_p95 > m_round.grad_p95 * 2.0,
            "crisp port-hole rim ({:.1}) must be >2x sharper than rounded rim ({:.1})",
            m_crisp.grad_p95,
            m_round.grad_p95
        );
    }


    #[test]
    fn bullseye_detector_catches_concentric_halo_and_passes_clean_rim() {
        let (w, h) = (96, 96);
        let (cx, cy, ax) = (48.0, 48.0, 1.18);
        let mut clean = vec![0u8; w * h * 3];
        let mut bullseye = vec![0u8; w * h * 3];
        for y in 0..h {
            for x in 0..w {
                let r = (((x as f64 - cx) / ax).powi(2) + (y as f64 - cy).powi(2)).sqrt();
                let base = 115.0f64;
                let gentle = base + 22.0 * (-((r - 16.0) / 1.8).powi(2)).exp();
                let halo = base + 68.0 * (-((r - 16.0) / 2.2).powi(2)).exp()
                    - 18.0 * (-((r - 20.5) / 1.5).powi(2)).exp();
                let idx = (y * w + x) * 3;
                clean[idx] = gentle.clamp(0.0, 255.0) as u8;
                bullseye[idx] = halo.clamp(0.0, 255.0) as u8;
            }
        }
        let clean_over = measure_radial_collar_overshoot(&clean, w, h, cx, cy, ax, (15.0, 17.0), (19.0, 22.0));
        let halo_over = measure_radial_collar_overshoot(&bullseye, w, h, cx, cy, ax, (15.0, 17.0), (19.0, 22.0));
        assert!(clean_over < 30.0, "clean rim should stay low, got {clean_over}");
        assert!(halo_over > 50.0, "synthetic bullseye halo must trip detector, got {halo_over}");
    }
}

fn push_ripple_error(
    errors: &mut Vec<String>,
    roi: &PatchRoi,
    fails: &str,
    r: &RippleBlobReport,
) {
    errors.push(format!(
        "RIPPLE BLOBS DETECTED in '{}' [{}:{}, {}:{}]: {} (full: {:?})",
        roi.name, roi.y0, roi.y1, roi.x0, roi.x1, fails, r
    ));
}
