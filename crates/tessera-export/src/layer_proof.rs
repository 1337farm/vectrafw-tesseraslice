//! Q7/Q4 certificate I/O: per-layer proof records as deterministic JSON.
//!
//! Pure, deterministic `no_std`-compatible helpers. Encoding is done
//! manually with [`alloc::string::String`] and stack UTF-8 buffers (no serde)
//! so the output is byte-stable across platforms: fixed field order and
//! exactly six decimal places for every float, rounded via integers,
//! never scientific notation.

use alloc::string::String;

/// Per-layer proof record (Q7/Q4 certificate entry).
///
/// `census_mode`: 0 = W, 1 = O, 2 = S.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerProof {
    /// Zero-based layer index.
    pub layer_index: u32,
    /// Layer top height in mm.
    pub z_top_mm: f64,
    /// Layer height in mm.
    pub h_mm: f64,
    /// Fraction of solid samples missed.
    pub miss_frac: f64,
    /// Fraction of phantom (void-covering) samples.
    pub phantom_frac: f64,
    /// Fraction of solid samples covered twice or more.
    pub double_frac: f64,
    /// Number of repair beads issued for this layer.
    pub repairs: usize,
    /// Census mode: 0 = W, 1 = O, 2 = S.
    pub census_mode: u8,
}

/// Q7 layer-proof schema version.
///
/// Bumped only on breaking certificate format changes; slicing behavior
/// must not depend on it (tessera-export only).
pub const LAYER_PROOF_SCHEMA_VERSION: u32 = 1;

/// BROKEN-004 deck/solid invariant: maximum tolerated role-4 (sparse
/// `Infill::*`) fraction of the infill-region beads on a classifier-solid
/// layer (`docs/audit/DECK_INVARIANT_GATE.md` §3: `role4_frac < 0.02`;
/// clipped fragments at region edges are tolerated below this).
pub const SOLID_INVARIANT_ROLE4_MAX_FRAC: f64 = 0.02;

/// Per-layer solid-invariant census row (BROKEN-004 gate, PLAN T4).
///
/// `n_skin` = role-3 beads (`Skin::*`, `Infill::Solid*`, `Ironing::*`),
/// `n_sparse` = role-4 beads (`Infill::*` except `Infill::Solid*`); walls
/// (role 1/2/11/12, `Perimeter::*`) and every other role are excluded from
/// the denominator. `solid_marked` is set by the caller when the layer is
/// model-global top/bottom or the geometric classifier (`kind_at`) marks any
/// of its cross-section solid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidRoleCensus {
    /// Zero-based layer index.
    pub layer_index: u32,
    /// Layer top height in mm.
    pub z_top_mm: f64,
    /// Role-3 (solid skin) bead count.
    pub n_skin: usize,
    /// Role-4 (sparse infill) bead count.
    pub n_sparse: usize,
    /// Layer is classifier-solid (model-global top/bottom or geometric).
    pub solid_marked: bool,
    /// Model-global `is_top_layer` (last `solid_layers_top` layers).
    pub global_top: bool,
    /// Model-global `is_bottom_layer` (first `solid_layers_bottom` layers).
    pub global_bottom: bool,
    /// Geometric roof/floor via `SolidRegionClassifier::kind_at`.
    pub geometric: bool,
    /// Infill-region bead segments checked (denominator for the mismatch fraction).
    pub bead_segments: usize,
    /// Per-bead consistency violations: infill-region bead segments whose
    /// midpoint classifies opposite to the bead's role (skin bead in a sparse
    /// region, or sparse bead in a solid region — the E1/E2 speck classes).
    pub bead_mismatches: usize,
    /// `bead_mismatches > 0`, or for model-global top/bottom layers
    /// (fully solid by construction) `role4_frac >= SOLID_INVARIANT_ROLE4_MAX_FRAC`.
    pub violates: bool,
}

/// Per-bead role/classifier consistency (the precise BROKEN-004 invariant):
/// a solid-skin bead (role 3) must have its midpoint in a classifier-solid
/// region, and a sparse-infill bead (role 4) in a sparse region.
/// `skin_role` = the bead's role-3 test, `region_solid` = `kind_at(mid) != SparseInternal`.
pub fn bead_matches_classifier(skin_role: bool, region_solid: bool) -> bool {
    skin_role == region_solid
}

/// Per-bead mismatch fraction; boundary-clipped fragments are tolerated below
/// [`SOLID_INVARIANT_ROLE4_MAX_FRAC`] (same tolerance as the layer-level rule).
/// Empty segment set is a vacuous pass. Never NaN.
pub fn bead_mismatch_frac(bead_mismatches: usize, bead_segments: usize) -> f64 {
    if bead_segments == 0 {
        return 0.0;
    }
    (bead_mismatches as f64) / (bead_segments as f64)
}

/// `true` when the per-bead mismatch fraction reaches the tolerance.
pub fn bead_mismatch_violates(bead_mismatches: usize, bead_segments: usize) -> bool {
    bead_mismatch_frac(bead_mismatches, bead_segments) >= SOLID_INVARIANT_ROLE4_MAX_FRAC
}

/// Role-3 fraction of the infill-region beads (`n_skin / (n_skin + n_sparse)`).
///
/// A zero denominator (empty infill region on the layer) is a vacuous pass
/// and returns `1.0`; the caller is expected to log it separately
/// (`DECK_INVARIANT_GATE.md` §2b). Never returns `NaN`.
pub fn solid_role3_frac(n_skin: usize, n_sparse: usize) -> f64 {
    let denom = n_skin + n_sparse;
    if denom == 0 {
        return 1.0;
    }
    (n_skin as f64) / (denom as f64)
}

/// `true` when the (n_skin, n_sparse) census violates the solid invariant:
/// a non-empty infill region whose role-4 fraction is at or above
/// [`SOLID_INVARIANT_ROLE4_MAX_FRAC`] (role 3 not ≈ 100 %). An empty infill
/// region (`denom == 0`) is a vacuous pass, mirroring
/// [`solid_role3_frac`].
pub fn solid_invariant_violates(n_skin: usize, n_sparse: usize) -> bool {
    let denom = n_skin + n_sparse;
    if denom == 0 {
        return false;
    }
    (n_sparse as f64) / (denom as f64) >= SOLID_INVARIANT_ROLE4_MAX_FRAC
}

/// Append `v` formatted with exactly six decimal places.
///
/// Rounds half away from zero via integer arithmetic
/// (`(v * 1e6 +/- 0.5) as i64`), so the output never uses scientific
/// notation. Non-finite inputs encode as `0.000000` to keep the
/// certificate deterministic.
#[inline]
fn push_u64(out: &mut String, mut n: u64) {
    let mut buf = [0u8; 24];
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let s = core::str::from_utf8(&buf[pos..]).expect("ASCII digits");
    out.push_str(s);
}

fn push_f6(out: &mut String, v: f64) {
    if !v.is_finite() {
        out.push_str("0.000000");
        return;
    }
    let scaled = v * 1_000_000.0;
    // Half-away-from-zero rounding without relying on float `round()`
    // (hand-rolled `no_std` math in this workspace lacks `round_f64`).
    // `as i64` truncates toward zero, so offset by +/-0.5 first.
    // Saturating cast keeps huge values deterministic.
    let rounded: i64 = if scaled >= 0.0 {
        (scaled + 0.5) as i64
    } else {
        (scaled - 0.5) as i64
    };
    // Use wrapping arithmetic defensively; `rounded` magnitude fits
    // comfortably for certificate ranges, and `as u64` of the negation
    // is exact except for `i64::MIN` (saturating-cast territory).
    let mag: u64 = if rounded == i64::MIN {
        i64::MAX as u64 + 1
    } else if rounded < 0 {
        (-rounded) as u64
    } else {
        rounded as u64
    };
    let mut int_part = mag / 1_000_000;
    let mut frac_part = mag % 1_000_000;

    let mut buf = [0u8; 24];
    let mut pos = buf.len();
    for _ in 0..6 {
        pos -= 1;
        buf[pos] = b'0' + (frac_part % 10) as u8;
        frac_part /= 10;
    }
    pos -= 1;
    buf[pos] = b'.';
    loop {
        pos -= 1;
        buf[pos] = b'0' + (int_part % 10) as u8;
        int_part /= 10;
        if int_part == 0 {
            break;
        }
    }
    if rounded < 0 {
        pos -= 1;
        buf[pos] = b'-';
    }
    let s = core::str::from_utf8(&buf[pos..]).expect("ASCII float");
    out.push_str(s);
}

/// Encode layer proofs as a deterministic JSON array.
///
/// Fixed field order per object:
/// `layer`, `z_top`, `h`, `miss`, `phantom`, `double`, `repairs`, `mode`.
/// Floats use exactly six decimal places (see [`push_f6`]).
pub fn encode_proof_json(proofs: &[LayerProof]) -> String {
    let mut out = String::with_capacity(2 + proofs.len() * 112);
    out.push('[');
    for (i, p) in proofs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"layer\":");
        push_u64(&mut out, p.layer_index as u64);
        out.push_str(",\"z_top\":");
        push_f6(&mut out, p.z_top_mm);
        out.push_str(",\"h\":");
        push_f6(&mut out, p.h_mm);
        out.push_str(",\"miss\":");
        push_f6(&mut out, p.miss_frac);
        out.push_str(",\"phantom\":");
        push_f6(&mut out, p.phantom_frac);
        out.push_str(",\"double\":");
        push_f6(&mut out, p.double_frac);
        out.push_str(",\"repairs\":");
        push_u64(&mut out, p.repairs as u64);
        out.push_str(",\"mode\":");
        push_u64(&mut out, p.census_mode as u64);
        out.push('}');
    }
    out.push(']');
    out
}

/// Count the top-level proof objects in `json`.
///
/// Counts occurrences of the exact substring `"layer":`. Simple and
/// deterministic; not a full JSON parser.
pub fn decode_proof_count(json: &str) -> usize {
    json.matches("\"layer\":").count()
}

/// Deterministic content hash over the canonical proof encoding.
///
/// FNV-1a 64 over `encode_proof_json(proofs).as_bytes()` with offset basis
/// `14695981039346656037` and prime `1099511628211` (wrapping mul/add).
/// `core`-only loop; the only allocation is the canonical JSON itself.
pub fn proof_content_hash(proofs: &[LayerProof]) -> u64 {
    let json = encode_proof_json(proofs);
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for b in json.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_encodes_empty_array_and_counts_zero() {
        assert_eq!(encode_proof_json(&[]), "[]");
        assert_eq!(decode_proof_count("[]"), 0);
        assert_eq!(decode_proof_count(""), 0);
    }

    #[test]
    fn single_proof_encodes_expected_substrings_and_round_trips() {
        let proofs = [LayerProof {
            layer_index: 0,
            z_top_mm: 0.2,
            h_mm: 0.2,
            miss_frac: 0.0,
            phantom_frac: 0.0,
            double_frac: 0.0,
            repairs: 0,
            census_mode: 0,
        }];
        let json = encode_proof_json(&proofs);
        assert_eq!(
            json,
            "[{\"layer\":0,\"z_top\":0.200000,\"h\":0.200000,\
             \"miss\":0.000000,\"phantom\":0.000000,\"double\":0.000000,\
             \"repairs\":0,\"mode\":0}]"
        );
        assert!(json.contains("\"layer\":0"));
        assert!(json.contains("\"z_top\":0.200000"));
        assert!(json.contains("\"h\":0.200000"));
        assert!(json.contains("\"miss\":0.000000"));
        assert!(json.contains("\"phantom\":0.000000"));
        assert!(json.contains("\"double\":0.000000"));
        assert!(json.contains("\"repairs\":0"));
        assert!(json.contains("\"mode\":0"));
        assert_eq!(decode_proof_count(&json), 1);
    }

    #[test]
    fn float_formatting_has_exactly_six_decimals() {
        let proofs = [LayerProof {
            layer_index: 3,
            z_top_mm: 1.5,
            h_mm: 0.123456789,
            miss_frac: 0.1,
            phantom_frac: 2.0,
            double_frac: 0.0000005,
            repairs: 7,
            census_mode: 2,
        }];
        let json = encode_proof_json(&proofs);
        // Exact rounding expectations via integer half-away-from-zero.
        assert!(
            json.contains("\"z_top\":1.500000"),
            "z_top formatting wrong: {json}"
        );
        assert!(json.contains("\"h\":0.123457"), "h rounding wrong: {json}");
        assert!(
            json.contains("\"miss\":0.100000"),
            "miss formatting wrong: {json}"
        );
        assert!(
            json.contains("\"phantom\":2.000000"),
            "phantom formatting wrong: {json}"
        );
        // 0.0000005 * 1e6 = 0.5 -> rounds to 1 -> 0.000001.
        assert!(
            json.contains("\"double\":0.000001"),
            "double rounding wrong: {json}"
        );
        // No scientific notation in any numeric field: exponents would
        // show up as `e+`/`e-`/`E` adjacent to digits.
        assert!(
            !json.contains("e+") && !json.contains("e-") && !json.contains('E'),
            "no sci notation: {json}"
        );
        for key in [
            "\"z_top\":",
            "\"h\":",
            "\"miss\":",
            "\"phantom\":",
            "\"double\":",
        ] {
            let pos = json
                .find(key)
                .unwrap_or_else(|| panic!("missing {key} in {json}"));
            let rest = &json[pos + key.len()..];
            let dot = rest.find('.').expect("float must contain '.'");
            let digits: String = rest[dot + 1..].chars().take(6).collect();
            assert_eq!(digits.len(), 6, "six decimals after {key} in {json}");
            assert!(
                digits.chars().all(|c| c.is_ascii_digit()),
                "six digits after {key} in {json}"
            );
            let seventh = rest[dot + 1..].chars().nth(6);
            assert!(
                !matches!(seventh, Some(c) if c.is_ascii_digit()),
                "exactly six decimals after {key} in {json}"
            );
        }
        assert_eq!(decode_proof_count(&json), 1);
    }

    #[test]
    fn two_proofs_count_two_and_order_preserved() {
        let proofs = [
            LayerProof {
                layer_index: 0,
                z_top_mm: 0.2,
                h_mm: 0.2,
                miss_frac: 0.0,
                phantom_frac: 0.0,
                double_frac: 0.0,
                repairs: 0,
                census_mode: 0,
            },
            LayerProof {
                layer_index: 1,
                z_top_mm: 0.4,
                h_mm: 0.2,
                miss_frac: 0.25,
                phantom_frac: 0.125,
                double_frac: 0.5,
                repairs: 2,
                census_mode: 1,
            },
        ];
        let json = encode_proof_json(&proofs);
        assert_eq!(decode_proof_count(&json), 2);
        let first = json.find("\"layer\":0").expect("first proof missing");
        let second = json.find("\"layer\":1").expect("second proof missing");
        assert!(first < second, "order not preserved: {json}");
        assert!(json.starts_with("[{\"layer\":0"));
        assert!(json.ends_with("\"mode\":1}]"));
        assert!(json.contains("\"z_top\":0.400000"));
        assert!(json.contains("\"miss\":0.250000"));
        assert!(json.contains("\"repairs\":2"));
    }

    #[test]
    fn schema_version_is_one() {
        assert_eq!(LAYER_PROOF_SCHEMA_VERSION, 1);
    }

    #[test]
    fn solid_role3_frac_guards_zero_denominator() {
        // Empty infill region is a vacuous pass, never NaN.
        assert_eq!(solid_role3_frac(0, 0), 1.0);
        assert!(!solid_role3_frac(0, 0).is_nan());
        assert_eq!(solid_role3_frac(10, 0), 1.0);
        assert_eq!(solid_role3_frac(0, 10), 0.0);
        assert!((solid_role3_frac(3, 1) - 0.75).abs() < 1e-12);
        assert!((solid_role3_frac(1, 3) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn solid_invariant_threshold_is_strictly_below_two_percent() {
        // role4_frac < 0.02 passes (≤ 2 % clipped edge fragments tolerated).
        assert!(!solid_invariant_violates(99, 1)); // 1/100 = 0.01
        assert!(!solid_invariant_violates(50, 0));
        // Empty infill region: vacuous pass, not a violation.
        assert!(!solid_invariant_violates(0, 0));
        // role4_frac >= 0.02 fails: the §3 boundary is strict (< 0.02 passes).
        assert!(solid_invariant_violates(98, 2)); // exactly 0.02
        assert!(solid_invariant_violates(0, 5)); // fully sparse deck
        assert!(solid_invariant_violates(1, 1)); // 0.5 speckled solid
        assert!(solid_invariant_violates(24, 1)); // 1/25 = 0.04
    }

    #[test]
    fn solid_role_census_copies_and_pins_fields() {
        let c = SolidRoleCensus {
            layer_index: 42,
            z_top_mm: 8.6,
            n_skin: 98,
            n_sparse: 2,
            solid_marked: true,
            global_top: false,
            global_bottom: false,
            geometric: true,
            bead_segments: 0,
            bead_mismatches: 0,
            violates: true,
        };
        let copy = c;
        assert_eq!(copy, c);
        assert_eq!(copy.layer_index, 42);
        assert!(copy.solid_marked && copy.geometric && copy.violates);
        assert!(!copy.global_top && !copy.global_bottom);
        assert_eq!(copy.bead_mismatches, 0);
    }

    #[test]
    fn bead_matches_classifier_pins_role_region_consistency() {
        // skin bead in solid region: ok; sparse bead in sparse region: ok
        assert!(bead_matches_classifier(true, true));
        assert!(bead_matches_classifier(false, false));
        // E1 speck (skin in sparse) and E2 crossing (sparse in solid): violations
        assert!(!bead_matches_classifier(true, false));
        assert!(!bead_matches_classifier(false, true));
    }

    #[test]
    fn bead_mismatch_frac_pins_tolerance() {
        assert_eq!(bead_mismatch_frac(0, 0), 0.0); // vacuous, never NaN
        assert!(!bead_mismatch_violates(1, 100)); // 1% < 2% tolerated (edge fragments)
        assert!(bead_mismatch_violates(2, 100)); // exactly 2% fails (strict)
        assert!(bead_mismatch_violates(30, 130)); // ~23% systematic disagreement
    }

    #[test]
    fn content_hash_deterministic_sensitive_and_empty_pinned() {
        let proofs = [LayerProof {
            layer_index: 0,
            z_top_mm: 0.2,
            h_mm: 0.2,
            miss_frac: 0.0,
            phantom_frac: 0.0,
            double_frac: 0.0,
            repairs: 0,
            census_mode: 0,
        }];
        // Deterministic: same input twice hashes identically.
        let h1 = proof_content_hash(&proofs);
        let h2 = proof_content_hash(&proofs);
        assert_eq!(h1, h2);
        // Sensitive: changing any field changes the hash.
        let mut altered = proofs;
        altered[0].miss_frac = 0.5;
        assert_ne!(proof_content_hash(&altered), h1);
        // Empty LayerProof slice encodes as "[]"; pin FNV-1a over those bytes.
        let empty_json = encode_proof_json(&[]);
        assert_eq!(empty_json, "[]");
        let mut expected: u64 = 14_695_981_039_346_656_037;
        for b in empty_json.as_bytes() {
            expected ^= *b as u64;
            expected = expected.wrapping_mul(1_099_511_628_211);
        }
        assert_eq!(proof_content_hash(&[]), expected);
        // FNV-1a of zero bytes is the offset basis itself.
        let empty_bytes: &[u8] = &[];
        let mut zero_len: u64 = 14_695_981_039_346_656_037;
        for b in empty_bytes {
            zero_len ^= *b as u64;
            zero_len = zero_len.wrapping_mul(1_099_511_628_211);
        }
        assert_eq!(zero_len, 14_695_981_039_346_656_037);
    }

    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut h: u64 = 14_695_981_039_346_656_037;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(1_099_511_628_211);
        }
        h
    }

    fn ref_push_f6(out: &mut String, v: f64) {
        use core::fmt::Write as _;
        if !v.is_finite() {
            out.push_str("0.000000");
            return;
        }
        let scaled = v * 1_000_000.0;
        let rounded: i64 = if scaled >= 0.0 {
            (scaled + 0.5) as i64
        } else {
            (scaled - 0.5) as i64
        };
        if rounded < 0 {
            out.push('-');
        }
        let mag: u64 = if rounded == i64::MIN {
            i64::MAX as u64 + 1
        } else if rounded < 0 {
            (-rounded) as u64
        } else {
            rounded as u64
        };
        let int_part = mag / 1_000_000;
        let frac_part = mag % 1_000_000;
        let _ = write!(out, "{int_part}.{frac_part:06}");
    }

    fn ref_encode_proof_json(proofs: &[LayerProof]) -> String {
        use core::fmt::Write as _;
        let mut out = String::new();
        out.push('[');
        for (i, p) in proofs.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"layer\":");
            let _ = write!(out, "{}", p.layer_index);
            out.push_str(",\"z_top\":");
            ref_push_f6(&mut out, p.z_top_mm);
            out.push_str(",\"h\":");
            ref_push_f6(&mut out, p.h_mm);
            out.push_str(",\"miss\":");
            ref_push_f6(&mut out, p.miss_frac);
            out.push_str(",\"phantom\":");
            ref_push_f6(&mut out, p.phantom_frac);
            out.push_str(",\"double\":");
            ref_push_f6(&mut out, p.double_frac);
            out.push_str(",\"repairs\":");
            let _ = write!(out, "{}", p.repairs);
            out.push_str(",\"mode\":");
            let _ = write!(out, "{}", p.census_mode);
            out.push('}');
        }
        out.push(']');
        out
    }

    #[test]
    fn encode_proof_json_and_hash_pin_negative_ties_nonfinite_and_large() {
        let proofs = [
            LayerProof {
                layer_index: 0,
                z_top_mm: -0.0000005,
                h_mm: 0.0000005,
                miss_frac: -0.0000004,
                phantom_frac: -0.0,
                double_frac: -1.2345678,
                repairs: 0,
                census_mode: 0,
            },
            LayerProof {
                layer_index: 42,
                z_top_mm: f64::NAN,
                h_mm: f64::INFINITY,
                miss_frac: f64::NEG_INFINITY,
                phantom_frac: 1e20,
                double_frac: -1e20,
                repairs: 999,
                census_mode: 2,
            },
        ];
        let expected = "[{\"layer\":0,\"z_top\":-0.000001,\"h\":0.000001,\
                         \"miss\":0.000000,\"phantom\":0.000000,\"double\":-1.234568,\
                         \"repairs\":0,\"mode\":0},\
                         {\"layer\":42,\"z_top\":0.000000,\"h\":0.000000,\
                         \"miss\":0.000000,\"phantom\":9223372036854.775807,\
                         \"double\":-9223372036854.775808,\"repairs\":999,\"mode\":2}]";
        let actual = encode_proof_json(&proofs);
        assert_eq!(actual, expected);
        assert_eq!(proof_content_hash(&proofs), fnv1a_64(expected.as_bytes()));
    }

    #[test]
    fn encode_proof_json_matches_core_fmt_reference_byte_for_byte() {
        let cases = [
            LayerProof {
                layer_index: 0,
                z_top_mm: 0.0,
                h_mm: -0.0,
                miss_frac: 0.00000049,
                phantom_frac: -0.00000049,
                double_frac: 1.0,
                repairs: 0,
                census_mode: 0,
            },
            LayerProof {
                layer_index: 123_456,
                z_top_mm: -0.0000005,
                h_mm: 0.0000005,
                miss_frac: -99.9999999,
                phantom_frac: 1_234_567.8901234,
                double_frac: f64::NAN,
                repairs: 42_000,
                census_mode: 2,
            },
            LayerProof {
                layer_index: u32::MAX,
                z_top_mm: f64::INFINITY,
                h_mm: f64::NEG_INFINITY,
                miss_frac: 1e20,
                phantom_frac: -1e20,
                double_frac: -0.5,
                repairs: usize::MAX,
                census_mode: u8::MAX,
            },
        ];
        for i in 0..=cases.len() {
            let slice = &cases[..i];
            let actual = encode_proof_json(slice);
            let expected = ref_encode_proof_json(slice);
            assert_eq!(actual, expected, "mismatch for slice len {i}");
            assert_eq!(proof_content_hash(slice), fnv1a_64(expected.as_bytes()));
        }
    }

    #[test]
    fn solid_role3_frac_and_violation_boundary_cases() {
        // 0/0 vacuous pass boundaries
        assert_eq!(solid_role3_frac(0, 0), 1.0);
        assert!(!solid_invariant_violates(0, 0));
        assert_eq!(bead_mismatch_frac(0, 0), 0.0);
        assert!(!bead_mismatch_violates(0, 0));

        // Exact 0.02 threshold boundaries (strict `< 0.02` passes, `>= 0.02` violates)
        assert!(!solid_invariant_violates(99, 2)); // 2/101 = 0.01980198... < 0.02
        assert!(solid_invariant_violates(98, 2));  // 2/100 = 0.02
        assert!(!solid_invariant_violates(50, 1)); // 1/51 = 0.0196078... < 0.02
        assert!(solid_invariant_violates(49, 1));  // 1/50 = 0.02

        assert!(!bead_mismatch_violates(2, 101));
        assert!(bead_mismatch_violates(2, 100));
        assert!(!bead_mismatch_violates(1, 51));
        assert!(bead_mismatch_violates(1, 50));
    }
}
