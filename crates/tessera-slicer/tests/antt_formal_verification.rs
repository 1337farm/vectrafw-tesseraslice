//! AnTT Formal Verification Suite Integrity Tests
//!
//! Validates:
//! 1. `antt/antt-project.json` exists and configures `"native-extensions": ["nat"]`.
//! 2. Every `.antt` module in `antt/src/` is registered in `antt/src/Lib.antt`.
//! 3. Zero unproven holes (`?`), zero `sorry`/`admit`/`axiom`/`postulate` tokens outside comments.
//! 4. All 27 core `TesseraSliceSpec` theorems, Pass 40–60 optimization theorems, and
//!    unconditional 0.004 mm (4 µm) precision-gate theorems are present.

use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn test_antt_project_and_modules_complete_zero_holes() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let antt_root = Path::new(manifest_dir).join("../../antt");
    let project_json = antt_root.join("antt-project.json");
    let src_dir = antt_root.join("src");
    let lib_antt = src_dir.join("Lib.antt");

    assert!(project_json.exists(), "antt/antt-project.json must exist");
    let proj_str = std::fs::read_to_string(&project_json).expect("read antt-project.json");
    assert!(
        proj_str.contains("\"native-extensions\"") && proj_str.contains("\"nat\""),
        "antt-project.json must enable native-extensions: [\"nat\"]"
    );

    assert!(lib_antt.exists(), "antt/src/Lib.antt must exist");
    let lib_str = std::fs::read_to_string(&lib_antt).expect("read Lib.antt");
    let declared_mods: BTreeSet<String> = lib_str
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub mod ").map(|m| m.trim().to_string()))
        .collect();

    let mut file_mods: BTreeSet<String> = BTreeSet::new();
    let mut all_code = String::new();

    for entry in std::fs::read_dir(&src_dir).expect("read antt/src") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("antt") {
            continue;
        }
        let stem = path.file_stem().unwrap().to_str().unwrap().to_string();
        if stem != "Lib" {
            file_mods.insert(stem.clone());
        }
        let content = std::fs::read_to_string(&path).expect("read .antt file");
        assert!(!content.trim().is_empty(), "{} must not be empty", path.display());

        for (line_idx, line) in content.lines().enumerate() {
            let code_part = line.split_once("--").map_or(line, |(c, _)| c);
            assert!(
                !code_part.contains('?'),
                "Unproven AnTT hole '?' in {}:{}",
                path.display(),
                line_idx + 1
            );
            for forbidden in &["sorry", "admit", "axiom", "postulate"] {
                if let Some(pos) = code_part.find(forbidden) {
                    let before = if pos == 0 { ' ' } else { code_part.as_bytes()[pos - 1] as char };
                    let after = code_part.as_bytes().get(pos + forbidden.len()).copied().unwrap_or(b' ') as char;
                    if !before.is_alphanumeric() && before != '_' && !after.is_alphanumeric() && after != '_' {
                        panic!("Forbidden token '{}' in {}:{}", forbidden, path.display(), line_idx + 1);
                    }
                }
            }
            all_code.push_str(code_part);
            all_code.push('\n');
        }
    }

    assert_eq!(
        file_mods, declared_mods,
        "Every .antt module in antt/src/ must match `pub mod` in antt/src/Lib.antt"
    );
    assert!(
        file_mods.len() >= 30,
        "Expected >= 27 AnTT modules (22 lean + 4 slicer_verify + SlicerOptimizations), got {}",
        file_mods.len()
    );

    let required_decls = [
        "commuted_ray_cast_short_circuit_sound",
        "aabb_filter_preserves_intersections",
        "terminal_cap_only_leaves_air_gap",
        "brick_column_exact_adjoining_and_partition",
        "brick_dag_tier_strictly_increasing",
        "three_point_shortcut_unsound",
        "zero_crossings_single_sample_exact",
        "quintic_c5_only_clamp_can_overshoot_midpoint",
        "linear_chord_clamp_bounded_on_unit_interval",
        "nozzle_lags_extrusion_head_by_radius",
        "anchored_skin_run_invariant",
        "unmerged_role_boundary_leaves_hanging_endpoint",
        "solid_layer_endpoints_intersect_walls",
        "unanchored_gap_fails_wall_intersection",
        "any_containment_unsound_bridges_cavity",
        "even_odd_parity_excludes_hole_bridging",
        "thermal_three_group_schedule_transitive",
        "sequential_bridge_phase_strictly_precedes_skin",
        "sequential_bridge_phase_strictly_precedes_infill",
        "floor_thickness_continuity",
        "concentric_insets_strictly_nested_nonintersecting",
        "concentric_insets_adjacent_clearance_gap",
        "scanline_segments_strictly_monotonic_are_disjoint",
        "scanline_even_odd_parity_inside_segment",
        "medial_axis_variable_width_coverage_exact",
        "two_opt_swap_preserves_order_lock_soundness",
        "curvature_bounded_feedrate_prevents_centripetal_overshoot",
        "tol_strictly_below_third_microstep",
        "empty_samples_pass_gate",
        "workop_size_is_128",
        "workop_dominates_refl",
        "workop_dominates_trans",
        "bowtie_write_le_read_keep",
        "bowtie_write_le_read_merge",
        "ring_cache_layer_match",
        "unit_range_flip_involutive",
        "scarf_splice_len_exact",
        "spin_double_acquire_fails",
        "freelist_split_conserved",
        "freelist_coalesce_adjacent",
        "iwdg_timeout_strictly_lt_20ms",
        "watchdog_sat_bounded",
        "peripherals_take_once",
        "ring_push_occupancy_bound",
        "idmac_desc_range_in_arena",
        "flash_iap_word_within_app",
        "counting_alloc_realloc_grow",
    ];
    for decl in &required_decls {
        assert!(
            all_code.contains(decl),
            "Required AnTT declaration '{}' missing from antt/src/",
            decl
        );
    }

    // If the sibling `rattle` AnTT typechecker binary is built on this machine,
    // execute real live formal verification with zero errors and zero warnings.
    let antt_bin = antt_root.join("../../rattle/antt/target/release/antt");
    if antt_bin.is_file() {
        let out = std::process::Command::new(&antt_bin)
            .args(["check", "--no-cache", "src"])
            .current_dir(&antt_root)
            .output()
            .expect("failed to invoke antt typechecker");
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success(),
            "antt check failed:
{}",
            combined
        );
        assert!(
            !combined.contains("warning:"),
            "antt check emitted warnings:
{}",
            combined
        );
    }
}
