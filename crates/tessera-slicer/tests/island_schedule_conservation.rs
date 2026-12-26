//! Regression test for the island-major scheduling bead-loss audit (F1).
//!
//! Commit 3790675 scheduled stage 1 (walls → infill → skin → … → support) only for keys
//! below 10_000, decoded from synthetic IDs. Infill/skin IDs are
//! `50_000 + island_idx * 1_000 + b`, so a layer with ≥ 40 contours pushed island 40+
//! into the adhesion range (≥ 90_000), and its fill was never emitted. These tests slice
//! a 48-island plate and require every island's bottom skin to be emitted, plus
//! grouped == emitted (Lean §19 `schedule_complete`).

use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};

const COLS: usize = 8;
const ROWS: usize = 6;
const SIDE: f64 = 6.0;
const PITCH: f64 = 9.0;
const ORIGIN: f64 = 60.0;

fn plate() -> Vec<PolygonContour2D> {
    let mut v = Vec::new();
    for r in 0..ROWS {
        for c in 0..COLS {
            let x0 = ORIGIN + c as f64 * PITCH;
            let y0 = ORIGIN + r as f64 * PITCH;
            v.push(PolygonContour2D {
                vertices: vec![
                    [x0, y0],
                    [x0 + SIDE, y0],
                    [x0 + SIDE, y0 + SIDE],
                    [x0, y0 + SIDE],
                ],
                signed_area_mm2: SIDE * SIDE,
            });
        }
    }
    v
}

fn island_of(x: f64, y: f64) -> Option<usize> {
    let c = ((x - ORIGIN) / PITCH).floor();
    let r = ((y - ORIGIN) / PITCH).floor();
    if c < 0.0 || r < 0.0 || c as usize >= COLS || r as usize >= ROWS {
        return None;
    }
    let lx = x - (ORIGIN + c * PITCH);
    let ly = y - (ORIGIN + r * PITCH);
    (lx <= SIDE && ly <= SIDE).then_some(r as usize * COLS + c as usize)
}

fn run(travel_opt: bool) {
    let contours = plate();
    assert!(
        contours.len() >= 40,
        "plate must exceed the old 40-island overflow"
    );
    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.4, 0.5, 0.5), 215.0);
    pipe.profile.enable_travel_opt = travel_opt;
    pipe.profile.enable_ironing = false;
    let total_layers = 12u32;
    for layer in 0..3u32 {
        pipe.previous_contours_stack.clear();
        pipe.next_contours_stack = vec![contours.clone(); pipe.profile.solid_layers_top as usize];
        pipe.next_contours = pipe.next_contours_stack.first().cloned();
        pipe.previous_contours = None;
        let pkts = pipe.execute_full_layer_with_infill_and_supports(
            &contours,
            &[],
            layer,
            total_layers,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.2,
                feedrate_mm_s: 120.0,
            },
        );
        assert!(!pkts.is_empty(), "layer {layer}: no packets");
        assert_eq!(
            pipe.last_layer_emitted_beads, pipe.last_layer_grouped_beads,
            "layer {layer} (travel_opt={travel_opt}): schedule dropped or duplicated beads"
        );
        assert_eq!(
            pipe.last_layer_emitted_beads,
            pipe.last_ordered_layer_beads.len()
        );

        // Bottom layers are solid: every island needs walls *and* fill emitted.
        let mut has_wall = vec![false; contours.len()];
        let mut has_fill = vec![false; contours.len()];
        for b in &pipe.last_ordered_layer_beads {
            let Some(v) = b.vertices.get(b.vertices.len() / 2, &Default::default()) else {
                continue;
            };
            let Some(i) = island_of(v.x, v.y) else {
                continue;
            };
            if b.role_tag.starts_with("Perimeter::") {
                has_wall[i] = true;
            } else if b.role_tag.starts_with("Infill::") || b.role_tag.starts_with("Skin::") {
                has_fill[i] = true;
            }
        }
        let missing_wall: Vec<usize> = (0..contours.len()).filter(|&i| !has_wall[i]).collect();
        let missing_fill: Vec<usize> = (0..contours.len()).filter(|&i| !has_fill[i]).collect();
        assert!(
            missing_wall.is_empty(),
            "layer {layer}: islands without walls: {missing_wall:?}"
        );
        assert!(
            missing_fill.is_empty(),
            "layer {layer} (travel_opt={travel_opt}): islands without fill: {missing_fill:?}"
        );
    }
}

#[test]
fn many_island_plate_emits_every_island_with_travel_opt() {
    run(true);
}

#[test]
fn many_island_plate_emits_every_island_without_travel_opt() {
    run(false);
}
