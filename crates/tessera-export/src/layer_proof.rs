//! Q7/Q4 certificate I/O: per-layer proof records as deterministic JSON.
//!
//! Pure, deterministic `no_std`-compatible helpers. Encoding is done
//! manually with [`alloc::string::String`] and [`core::fmt`] (no serde)
//! so the output is byte-stable across platforms: fixed field order and
//! exactly six decimal places for every float, rounded via integers,
//! never scientific notation.

use alloc::string::String;
use core::fmt::Write as _;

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

/// Append `v` formatted with exactly six decimal places.
///
/// Rounds half away from zero via integer arithmetic
/// (`(v * 1e6 +/- 0.5) as i64`), so the output never uses scientific
/// notation. Non-finite inputs encode as `0.000000` to keep the
/// certificate deterministic.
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
    if rounded < 0 {
        out.push('-');
    }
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
    let int_part = mag / 1_000_000;
    let frac_part = mag % 1_000_000;
    // `write!` on `alloc::string::String` is `core::fmt`-only.
    let _ = write!(out, "{int_part}.{frac_part:06}");
}

/// Encode layer proofs as a deterministic JSON array.
///
/// Fixed field order per object:
/// `layer`, `z_top`, `h`, `miss`, `phantom`, `double`, `repairs`, `mode`.
/// Floats use exactly six decimal places (see [`push_f6`]).
pub fn encode_proof_json(proofs: &[LayerProof]) -> String {
    let mut out = String::new();
    out.push('[');
    for (i, p) in proofs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"layer\":");
        let _ = write!(out, "{}", p.layer_index);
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
        let _ = write!(out, "{}", p.repairs);
        out.push_str(",\"mode\":");
        let _ = write!(out, "{}", p.census_mode);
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
        assert!(
            json.contains("\"h\":0.123457"),
            "h rounding wrong: {json}"
        );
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
        for key in ["\"z_top\":", "\"h\":", "\"miss\":", "\"phantom\":", "\"double\":"] {
            let pos = json.find(key).unwrap_or_else(|| panic!("missing {key} in {json}"));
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
}
