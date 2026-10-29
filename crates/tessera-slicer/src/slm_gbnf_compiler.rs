//! Tier 1: Neuro-Symbolic SLM Intent Compiler & GBNF Grammar Validator (`slm_gbnf_compiler.rs`).
//!
//! Converts either:
//! 1. Grammar-locked JSON output from a local 3B-parameter Small Language Model
//!    (e.g., Qwen-2.5-3B constrained by `TESSERA_INTENT_GBNF_GRAMMAR`), or
//! 2. Natural-language engineering prompts (via deterministic keyword/semantic scoring)
//!    into a validated `IntentVector` and spatial `RegionModifier` list.
//!
//! Prevents raw motion/thermal parameter hallucination by restricting output strictly
//! to normalized Pareto weights $\mathbf{w} \in [0, 1]^5$ and bounded region overrides.

extern crate alloc;
use crate::intent_solver::{IntentVector, RegionModifier};
use alloc::vec::Vec;

/// Formal GGML BNF (`GBNF`) grammar locking local SLM generation strictly to valid
/// `TesseraSlice` intent JSON structures (Specification Section 6 & White Paper Section 8).
pub const TESSERA_INTENT_GBNF_GRAMMAR: &str = r#"
root ::= "{" ws
  "\"speed\":" ws float "," ws
  "\"quality\":" ws float "," ws
  "\"strength\":" ws float "," ws
  "\"economy\":" ws float ("," ws "\"support_free\":" ws float)? ("," ws "\"region_modifiers\":" ws modifiers)?
ws "}"
modifiers ::= "[" ws (modifier ("," ws modifier)*)? ws "]"
modifier ::= "{" ws
  "\"bbox\":" ws "[" ws num "," ws num "," ws num "," ws num "," ws num "," ws num ws "]," ws
  "\"force_brick_stacking\":" ws bool "," ws
  "\"perimeter_count_override\":" ws int
ws "}"
float ::= "0." [0-9]+ | "1.0" | "0" | "1"
num ::= "-"? [0-9]+ ("." [0-9]+)?
int ::= [1-9] [0-9]?
bool ::= "true" | "false"
ws ::= ([ \t\n\r])*
"#;

/// Compiled Neuro-Symbolic Intent Output containing the normalized 5-axis `IntentVector`
/// and any local 3D bounding-box `RegionModifier` overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledSlmIntent {
    pub intent: IntentVector,
    pub region_modifiers: Vec<RegionModifier>,
}

/// Zero-dependency, deterministic `no_std` parser for GBNF-constrained SLM JSON output
/// and natural-language engineering intent prompts.
pub struct NeuroSymbolicSlmCompiler;

impl NeuroSymbolicSlmCompiler {
    /// Parses a GBNF-locked JSON payload emitted by the local SLM into a `CompiledSlmIntent`.
    pub fn parse_gbnf_json(json: &str) -> Result<CompiledSlmIntent, &'static str> {
        let trimmed = json.trim();
        if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
            return Err("SLM JSON must be a top-level JSON object");
        }

        let speed = Self::extract_f32_field(trimmed, "\"speed\"")?;
        let quality = Self::extract_f32_field(trimmed, "\"quality\"")?;
        let strength = Self::extract_f32_field(trimmed, "\"strength\"")?;
        let economy = Self::extract_f32_field(trimmed, "\"economy\"")?;
        let support_free = Self::extract_f32_field(trimmed, "\"support_free\"").unwrap_or(0.50);

        let mut region_modifiers = Vec::new();
        if let Some(mods_pos) = trimmed.find("\"region_modifiers\"") {
            let after_key = &trimmed[mods_pos..];
            if let (Some(arr_start), Some(arr_end)) = (after_key.find('['), after_key.rfind(']')) {
                if arr_end > arr_start {
                    let arr_body = &after_key[arr_start + 1..arr_end];
                    let mut cursor = 0;
                    while let Some(obj_rel_start) = arr_body[cursor..].find('{') {
                        let obj_start = cursor + obj_rel_start;
                        let Some(obj_rel_end) = arr_body[obj_start..].find('}') else {
                            break;
                        };
                        let obj_end = obj_start + obj_rel_end;
                        let obj_str = &arr_body[obj_start..=obj_end];
                        if let Ok(m) = Self::parse_region_modifier_object(obj_str) {
                            region_modifiers.push(m);
                        }
                        cursor = obj_end + 1;
                    }
                }
            }
        }

        Ok(CompiledSlmIntent {
            intent: IntentVector::new(speed, quality, strength, economy, support_free).clamped(),
            region_modifiers,
        })
    }

    /// Compiles a natural-language user prompt (e.g., `"Outdoor bracket, high shear strength needed"`)
    /// into a deterministic `CompiledSlmIntent`.
    pub fn compile_natural_language_prompt(prompt: &str) -> CompiledSlmIntent {
        let mut speed = 0.50f32;
        let mut quality = 0.50f32;
        let mut strength = 0.50f32;
        let mut economy = 0.50f32;
        let mut support_free = 0.50f32;

        for raw_word in prompt.split(|c: char| !c.is_alphanumeric()) {
            if raw_word.is_empty() {
                continue;
            }
            if Self::eq_ignore_ascii_case(raw_word, "strength")
                || Self::eq_ignore_ascii_case(raw_word, "structural")
                || Self::eq_ignore_ascii_case(raw_word, "bracket")
                || Self::eq_ignore_ascii_case(raw_word, "shear")
                || Self::eq_ignore_ascii_case(raw_word, "tough")
                || Self::eq_ignore_ascii_case(raw_word, "load")
            {
                strength = (strength + 0.25).min(1.0);
                speed = (speed - 0.10).max(0.15);
            } else if Self::eq_ignore_ascii_case(raw_word, "fast")
                || Self::eq_ignore_ascii_case(raw_word, "draft")
                || Self::eq_ignore_ascii_case(raw_word, "rapid")
                || Self::eq_ignore_ascii_case(raw_word, "speed")
            {
                speed = (speed + 0.35).min(1.0);
                quality = (quality - 0.15).max(0.20);
            } else if Self::eq_ignore_ascii_case(raw_word, "fine")
                || Self::eq_ignore_ascii_case(raw_word, "detail")
                || Self::eq_ignore_ascii_case(raw_word, "precision")
                || Self::eq_ignore_ascii_case(raw_word, "smooth")
                || Self::eq_ignore_ascii_case(raw_word, "quality")
            {
                quality = (quality + 0.35).min(1.0);
                speed = (speed - 0.15).max(0.20);
            } else if Self::eq_ignore_ascii_case(raw_word, "light")
                || Self::eq_ignore_ascii_case(raw_word, "economy")
                || Self::eq_ignore_ascii_case(raw_word, "minimal")
            {
                economy = (economy + 0.35).min(1.0);
            } else if Self::eq_ignore_ascii_case(raw_word, "supportless")
                || Self::eq_ignore_ascii_case(raw_word, "overhang")
            {
                support_free = (support_free + 0.35).min(1.0);
            }
        }

        CompiledSlmIntent {
            intent: IntentVector::new(speed, quality, strength, economy, support_free).clamped(),
            region_modifiers: Vec::new(),
        }
    }

    fn eq_ignore_ascii_case(a: &str, b: &str) -> bool {
        a.as_bytes().eq_ignore_ascii_case(b.as_bytes())
    }

    fn extract_f32_field(json: &str, key: &str) -> Result<f32, &'static str> {
        let pos = json
            .find(key)
            .ok_or("Missing required numeric field in SLM JSON")?;
        let after = &json[pos + key.len()..];
        let colon = after.find(':').ok_or("Missing colon after field key")?;
        let val_slice = after[colon + 1..].trim_start();
        let end = val_slice
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .unwrap_or(val_slice.len());
        val_slice[..end]
            .parse::<f32>()
            .map_err(|_| "Invalid float literal in SLM JSON")
    }

    fn parse_region_modifier_object(obj: &str) -> Result<RegionModifier, &'static str> {
        let bbox_pos = obj
            .find("\"bbox\"")
            .ok_or("Missing bbox in region modifier")?;
        let after_bbox = &obj[bbox_pos..];
        let b_start = after_bbox.find('[').ok_or("Missing '[' for bbox")?;
        let b_end = after_bbox.find(']').ok_or("Missing ']' for bbox")?;
        let coords_str = &after_bbox[b_start + 1..b_end];

        let mut coords = [0.0f32; 6];
        let mut count = 0;
        for part in coords_str.split(',') {
            if count < 6 {
                coords[count] = part
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| "Invalid bbox coordinate")?;
                count += 1;
            }
        }
        if count != 6 {
            return Err("bbox must contain exactly 6 coordinates");
        }

        let force_brick = if let Some(p) = obj.find("\"force_brick_stacking\"") {
            obj[p..].contains("true")
        } else {
            false
        };

        let perim_override =
            Self::extract_f32_field(obj, "\"perimeter_count_override\"").unwrap_or(3.0) as u8;

        Ok(RegionModifier {
            bbox_min_mm: [coords[0], coords[1], coords[2]],
            bbox_max_mm: [coords[3], coords[4], coords[5]],
            force_brick_stacking: force_brick,
            perimeter_count_override: perim_override.clamp(1, 12),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_gbnf_json_not_object() {
        let res = NeuroSymbolicSlmCompiler::parse_gbnf_json("not json");
        assert!(res.is_err());
        assert_eq!(res.unwrap_err(), "SLM JSON must be a top-level JSON object");
    }

    #[test]
    fn test_parse_gbnf_json_missing_field() {
        let res = NeuroSymbolicSlmCompiler::parse_gbnf_json(r#"{"speed": 0.5}"#);
        assert!(res.is_err());
    }

    #[test]
    fn test_parse_gbnf_json_with_region_modifiers() {
        let json = r#"{
            "speed": 0.5,
            "quality": 0.8,
            "strength": 0.9,
            "economy": 0.2,
            "support_free": 0.4,
            "region_modifiers": [
                {"bbox": [0.0, 0.0, 0.0, 10.0, 10.0, 10.0], "force_brick_stacking": true, "perimeter_count_override": 5}
            ]
        }"#;
        let res = NeuroSymbolicSlmCompiler::parse_gbnf_json(json).unwrap();
        assert_eq!(res.region_modifiers.len(), 1);
        assert!(res.region_modifiers[0].force_brick_stacking);
        assert_eq!(res.region_modifiers[0].perimeter_count_override, 5);
    }

    #[test]
    fn test_parse_gbnf_json_bbox_wrong_count() {
        let json = r#"{
            "speed": 0.5,
            "quality": 0.8,
            "strength": 0.9,
            "economy": 0.2,
            "region_modifiers": [
                {"bbox": [0.0, 0.0, 0.0], "force_brick_stacking": false, "perimeter_count_override": 3}
            ]
        }"#;
        let res = NeuroSymbolicSlmCompiler::parse_gbnf_json(json).unwrap();
        // The modifier with wrong bbox count is skipped
        assert!(res.region_modifiers.is_empty());
    }

    #[test]
    fn test_compile_natural_language_prompt_keywords() {
        let r1 = NeuroSymbolicSlmCompiler::compile_natural_language_prompt(
            "strength structural bracket shear tough load",
        );
        assert!(r1.intent.strength > 0.5);
        let r2 =
            NeuroSymbolicSlmCompiler::compile_natural_language_prompt("fast draft rapid speed");
        assert!(r2.intent.speed > 0.5);
        let r3 = NeuroSymbolicSlmCompiler::compile_natural_language_prompt(
            "fine detail precision smooth quality",
        );
        assert!(r3.intent.quality > 0.5);
        let r4 = NeuroSymbolicSlmCompiler::compile_natural_language_prompt("light economy minimal");
        assert!(r4.intent.economy > 0.5);
        let r5 = NeuroSymbolicSlmCompiler::compile_natural_language_prompt("supportless overhang");
        assert!(r5.intent.support_free > 0.5);
        let r6 = NeuroSymbolicSlmCompiler::compile_natural_language_prompt("random words here");
        assert!(r6.intent.speed >= 0.0);
    }

    #[test]
    fn test_eq_ignore_ascii_case() {
        assert!(NeuroSymbolicSlmCompiler::eq_ignore_ascii_case(
            "Hello", "hello"
        ));
        assert!(!NeuroSymbolicSlmCompiler::eq_ignore_ascii_case(
            "Hello", "world"
        ));
    }

    #[test]
    fn test_parse_gbnf_json_region_modifier_no_bbox() {
        let json = r#"{
            "speed": 0.5,
            "quality": 0.8,
            "strength": 0.9,
            "economy": 0.2,
            "region_modifiers": [
                {"force_brick_stacking": true, "perimeter_count_override": 3}
            ]
        }"#;
        let res = NeuroSymbolicSlmCompiler::parse_gbnf_json(json).unwrap();
        // Modifier without bbox is skipped
        assert!(res.region_modifiers.is_empty());
    }

    #[test]
    fn test_parse_gbnf_json_empty_region_modifiers() {
        let json = r#"{"speed": 0.5, "quality": 0.5, "strength": 0.5, "economy": 0.5, "region_modifiers": []}"#;
        let res = NeuroSymbolicSlmCompiler::parse_gbnf_json(json).unwrap();
        assert!(res.region_modifiers.is_empty());
    }
}
