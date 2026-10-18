//! Tier 1: Neuro-Symbolic SLM Intent Compiler & GBNF Grammar Validator (`slm_gbnf_compiler.rs`).
//!
//! Converts either:
//! 1. Grammar-locked JSON output from a local 3B-parameter Small Language Model
//!    (e.g., Qwen-2.5-3B constrained by `TESSERA_INTENT_GBNF_GRAMMAR`), or
//! 2. Natural-language engineering prompts (via deterministic keyword/semantic scoring)
//! into a validated `IntentVector` and spatial `RegionModifier` list.
//! Prevents raw motion/thermal parameter hallucination by restricting output strictly
//! to normalized Pareto weights $\mathbf{w} \in [0, 1]^5$ and bounded region overrides.

extern crate alloc;
use alloc::vec::Vec;
use crate::intent_solver::{IntentVector, RegionModifier};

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
        let pos = json.find(key).ok_or("Missing required numeric field in SLM JSON")?;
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
        let bbox_pos = obj.find("\"bbox\"").ok_or("Missing bbox in region modifier")?;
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
