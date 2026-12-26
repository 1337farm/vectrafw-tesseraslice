//! Regression test for the outer wall on top/bottom solid layers
//! (commit 308becc "Add outer perimeter walls for top/bottom layers").
//!
//! The skin-boundary walls spawned on solid top/bottom layers must be based on
//! the FULL island contour of the layer, not on the inset infill polygon. If the
//! ring tagged `Perimeter::Outer` is generated from the infill boundary (already
//! inset by `perimeter_count * outer_wall_width`), the "outer wall" of a deck /
//! box top sits inside the true exterior boundary — the original
//! "box in the back of the boat missing its outer wall" defect.
//!
//! Test geometry: a 20 x 20 x 6 mm box resting at z = 0, built in memory as 12
//! `QuantizedTriangleMicron` triangles, sliced with `TesseraStreamingPipeline`
//! (solid_layers_top = solid_layers_bottom = 3, perimeter_count = 2).
//!
//! For EVERY solid top layer (last `solid_layers_top` printable layers) and EVERY
//! solid bottom layer (first `solid_layers_bottom` layers), the layer's beads
//! (collected from `pipeline.world` exactly like vectra-cli does: perimeters
//! filtered by `layer_index`, `topological_sort_entities`, then `world.beads`)
//! must contain at least one closed bead tagged `Perimeter::Outer` whose path
//! length is >= 0.9 x the island contour perimeter at that layer. Additionally,
//! NO closed `Perimeter::Outer` bead on those layers may be shorter than that
//! threshold, so an inset "outer wall" cannot hide behind a correct one.

use tessera_slicer::adhesion::AdhesionKind;
use tessera_slicer::ecs_world::{EntityId, ExtrusionBeadComponent};
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::{ActiveSweepPlaneHorizon, PolygonContour2D};
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
use tessera_slicer::SeamPolicy;

/// Layer height chosen as an exact binary fraction so every slice plane Z is
/// bit-exact (keeps the test fully deterministic at the top face, z = 6.0).
const LAYER_H_MM: f32 = 0.25;
const BOX_MIN: [f32; 3] = [10.0, 10.0, 0.0];
const BOX_SIZE: [f32; 3] = [20.0, 20.0, 6.0];
const SOLID_TOP: u8 = 3;
const SOLID_BOTTOM: u8 = 3;
const PERIMETER_COUNT: u8 = 2;
const WALL_W_MM: f32 = 0.42;

/// The 12 triangles of a 20 x 20 x 6 mm axis-aligned box resting at z = 0,
/// wound with outward-facing normals (right-hand rule).
fn box_triangles() -> Vec<QuantizedTriangleMicron> {
    let [mx, my, mz] = BOX_MIN;
    let [sx, sy, sz] = BOX_SIZE;
    let a = [mx, my, mz];
    let b = [mx + sx, my, mz];
    let c = [mx + sx, my + sy, mz];
    let d = [mx, my + sy, mz];
    let e = [mx, my, mz + sz];
    let f = [mx + sx, my, mz + sz];
    let g = [mx + sx, my + sy, mz + sz];
    let h = [mx, my + sy, mz + sz];
    let raw: [([f32; 3], [f32; 3], [f32; 3]); 12] = [
        (a, c, b), // bottom  (-Z)
        (a, d, c), // bottom  (-Z)
        (e, f, g), // top     (+Z)
        (e, g, h), // top     (+Z)
        (a, b, f), // y = min (-Y)
        (a, f, e), // y = min (-Y)
        (b, c, g), // x = max (+X)
        (b, g, f), // x = max (+X)
        (c, d, h), // y = max (+Y)
        (c, h, g), // y = max (+Y)
        (d, a, e), // x = min (-X)
        (d, e, h), // x = min (-X)
    ];
    let mut tris: Vec<QuantizedTriangleMicron> = raw
        .iter()
        .map(|(p0, p1, p2)| QuantizedTriangleMicron::from_mm(*p0, *p1, *p2, 0))
        .collect();
    // The sweep-plane horizon expects Z-min sorted triangles.
    tris.sort_unstable_by_key(|t| t.z_min_um());
    tris
}

/// Closed-loop perimeter length of a polygon contour (mm).
fn contour_perimeter_mm(contour: &PolygonContour2D) -> f64 {
    let v = &contour.vertices;
    let n = v.len();
    let mut len = 0.0;
    for i in 0..n {
        let p = v[i];
        let q = v[if i + 1 == n { 0 } else { i + 1 }];
        len += ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2)).sqrt();
    }
    len
}

/// Path length of an extrusion bead (mm). Closed loops carry a duplicated
/// closing vertex, so summing consecutive vertex pairs covers the whole loop.
fn bead_path_length_mm(bead: &ExtrusionBeadComponent) -> f64 {
    let v = bead.vertices.materialized(&Default::default());
    let mut len = 0.0;
    for i in 0..v.len().saturating_sub(1) {
        len += ((v[i + 1].x - v[i].x).powi(2) + (v[i + 1].y - v[i].y).powi(2)).sqrt();
    }
    len
}

/// Builds the pipeline with a deterministic profile: 3 solid layers top/bottom,
/// 2 perimeters, no adhesion / supports / bridging / adaptive layers / brick
/// stacking, so only the walls + skin under test are generated.
fn make_pipeline() -> TesseraStreamingPipeline {
    // support_free = 1.0 -> the support pass is skipped entirely.
    let mut pipe = TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 1.0), 215.0);
    pipe.profile.layer_height_mm = LAYER_H_MM;
    pipe.profile.solid_layers_top = SOLID_TOP;
    pipe.profile.solid_layers_bottom = SOLID_BOTTOM;
    pipe.profile.perimeter_count = PERIMETER_COUNT;
    pipe.profile.outer_wall_width_mm = WALL_W_MM;
    pipe.profile.inner_wall_width_mm = WALL_W_MM;
    pipe.profile.adhesion_kind = AdhesionKind::None;
    pipe.profile.enable_bridging = false;
    pipe.profile.enable_adaptive_layers = false;
    pipe.profile.enable_brick_stacking = false;
    pipe.profile.enable_ironing = false;
    pipe.profile.enable_fuzzy_skin = false;
    // Deterministic seam on a long-edge corner vertex: the 1.6 mm guillotine
    // wipe vertex then stays inside the part, so the clip pass never opens the
    // layer-0 outer loop (an open loop is not a closed wall).
    pipe.seam_policy = SeamPolicy::Rear;
    pipe
}

/// Collects the beads of one layer from the world, the same way vectra-cli does:
/// `world.perimeters` filtered by `layer_index`, topologically sorted, then
/// looked up in `world.beads`.
fn layer_beads(pipe: &TesseraStreamingPipeline, layer_idx: u32) -> Vec<ExtrusionBeadComponent> {
    let raw_ids: Vec<EntityId> = pipe
        .world
        .perimeters
        .iter()
        .filter(|(_, m)| m.layer_index == layer_idx)
        .map(|(id, _)| *id)
        .collect();
    let sorted_ids = pipe.world.topological_sort_entities(&raw_ids);
    sorted_ids
        .iter()
        .filter_map(|id| pipe.world.beads.get(id).cloned())
        .map(|mut b| {
            b.vertices.make_varied_mut(&pipe.world.bead_styles);
            b
        })
        .collect()
}

#[test]
fn outer_wall_on_solid_top_bottom_layers_follows_island_contour() {
    let tris = box_triangles();
    let z_min_mm = BOX_MIN[2] as f64;
    let z_max_mm = (BOX_MIN[2] + BOX_SIZE[2]) as f64;
    let h_mm = LAYER_H_MM as f64;
    let total_layers = ((z_max_mm - z_min_mm) / h_mm).ceil() as u32;
    assert_eq!(
        total_layers, 24,
        "20x20x6 mm box at 0.25 mm layers = 24 layers"
    );

    let mut pipe = make_pipeline();
    let mut horizon = ActiveSweepPlaneHorizon::new();
    let mut all_contours: Vec<Vec<PolygonContour2D>> = Vec::with_capacity(total_layers as usize);
    // The world keeps only a 16-layer sliding window, so each layer's beads must
    // be collected right after the layer executes — exactly like vectra-cli does.
    let mut all_layer_beads: Vec<Vec<ExtrusionBeadComponent>> =
        Vec::with_capacity(total_layers as usize);

    // Slice all layers through the streaming pipeline, exactly like the CLI loop:
    // sweep the horizon to z_layer, stitch contours, execute the full layer.
    for layer_idx in 0..total_layers {
        let z_layer = z_min_mm + (layer_idx as f64 + 1.0) * h_mm;
        let contours = horizon.slice_contours_at_z(&tris, z_layer);
        assert_eq!(
            contours.len(),
            1,
            "layer {}: box must yield exactly one island contour",
            layer_idx
        );
        assert!(
            contours[0].signed_area_mm2 > 0.0,
            "layer {}: island contour must be CCW (positive signed area), got {}",
            layer_idx,
            contours[0].signed_area_mm2
        );
        let _pkts = pipe.execute_full_layer_with_infill_and_supports(
            &contours,
            &tris,
            layer_idx,
            total_layers,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 120.0,
            },
        );
        all_layer_beads.push(layer_beads(&pipe, layer_idx));
        all_contours.push(contours);
    }

    // Solid top layers = last `solid_layers_top` printable layers;
    // solid bottom layers = first `solid_layers_bottom` layers.
    let solid_top_layers: Vec<u32> = (0..total_layers)
        .filter(|&l| (l + SOLID_TOP as u32) >= total_layers)
        .collect();
    let solid_bottom_layers: Vec<u32> = (0..total_layers)
        .filter(|&l| l < SOLID_BOTTOM as u32)
        .collect();
    assert_eq!(solid_top_layers.len(), SOLID_TOP as usize);
    assert_eq!(solid_bottom_layers.len(), SOLID_BOTTOM as usize);

    let mut checked_layers = 0usize;
    for &layer_idx in solid_top_layers.iter().chain(solid_bottom_layers.iter()) {
        let island = &all_contours[layer_idx as usize][0];
        let island_perim = contour_perimeter_mm(island);
        // Sanity: the box island is a 20x20 square -> ~80 mm perimeter.
        assert!(
            (island_perim - 80.0).abs() < 1e-6,
            "layer {}: expected 80 mm island perimeter, got {:.6}",
            layer_idx,
            island_perim
        );

        let beads = &all_layer_beads[layer_idx as usize];
        let outer_closed: Vec<&ExtrusionBeadComponent> = beads
            .iter()
            .filter(|b| b.role_tag == "Perimeter::Outer" && b.is_closed_loop)
            .collect();
        assert!(
            !outer_closed.is_empty(),
            "layer {} (solid top/bottom): no closed Perimeter::Outer bead emitted",
            layer_idx
        );

        let threshold = 0.9 * island_perim;
        let max_len = outer_closed
            .iter()
            .map(|b| bead_path_length_mm(b))
            .fold(0.0_f64, f64::max);
        assert!(
            max_len >= threshold,
            "layer {} (solid top/bottom): outer wall path {:.3} mm < 0.9 x island perimeter {:.3} mm \
             (outer wall sits inside the true exterior boundary)",
            layer_idx,
            max_len,
            threshold
        );

        // Stricter regression guard: EVERY closed outer wall on a solid top/bottom
        // layer must follow the island contour; an inset duplicate tagged
        // `Perimeter::Outer` (the 308becc bug) is shorter and must not exist.
        for b in &outer_closed {
            let len = bead_path_length_mm(b);
            assert!(
                len >= threshold,
                "layer {} (solid top/bottom): inset Perimeter::Outer bead with path {:.3} mm < {:.3} mm",
                layer_idx,
                len,
                threshold
            );
        }
        checked_layers += 1;
    }
    assert_eq!(checked_layers, (SOLID_TOP + SOLID_BOTTOM) as usize);
}
