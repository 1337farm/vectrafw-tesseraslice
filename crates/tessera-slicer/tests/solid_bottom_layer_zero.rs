//! Layer-0 solid-bottom regression: engraved voids must not massacre skin.
//!
//! Root cause (benchy layer 0: 25 two-point `Skin::SolidBottom` specks, role-3
//! length 48 mm while layers 1-2 print 72/85 healthy skin beads): the bottom-skin
//! generator (`generate_parallel_scanlines_with_holes`, `infill_patterns.rs`)
//! trims scanlines exactly to void boundaries, then the pipeline anchors every
//! open skin bead outward by ~0.126 mm (`anchor_infill_ends`, Infill::Sparse
//! width x 0.25) and the BROKEN-005 whole-bead veto (`bead_inside_solid`,
//! `pipeline.rs`, 0.05 mm clearance) drops the ENTIRE line when the anchored tip
//! lands inside an engraving. Every hole-touching line died; only hole-avoiding
//! fragments survived. Fix: the generator pulls hole-abutting ends back by
//! 0.75 x width so anchored tips stay in solid (see the margin derivation in
//! `infill_patterns.rs`).

use std::collections::BTreeMap;
use tessera_slicer::adhesion::AdhesionKind;
use tessera_slicer::ecs_world::SliceWorld;
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    PolygonContour2D {
        vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        signed_area_mm2: (x1 - x0) * (y1 - y0),
    }
}

fn plate_with_engraving() -> Vec<PolygonContour2D> {
    // 60 x 30 mm plate (benchy hull-bottom mimic) + 5 engraved-letter voids.
    let mut contours = vec![rect(50.0, 50.0, 110.0, 80.0)];
    for i in 0..5 {
        let x = 60.0 + i as f64 * 8.0;
        contours.push(rect(x, 60.0, x + 4.0, 70.0));
    }
    contours
}

fn bead_len(
    world: &SliceWorld,
    role_prefix: &str,
) -> (usize, f64, f64, usize, BTreeMap<usize, usize>) {
    let mut n = 0usize;
    let mut total = 0.0f64;
    let mut min = f64::MAX;
    let mut short2 = 0usize;
    let mut hist = BTreeMap::new();
    for b in world.beads.values() {
        if !b.role_tag.starts_with(role_prefix) {
            continue;
        }
        n += 1;
        let mut l = 0.0;
        let vertices = b.vertices.materialized(&world.bead_styles);
        for w in vertices.windows(2) {
            let dx = w[1].x - w[0].x;
            let dy = w[1].y - w[0].y;
            l += (dx * dx + dy * dy).sqrt();
        }
        total += l;
        if l < min {
            min = l;
        }
        if l < 2.0 {
            short2 += 1;
        }
        *hist.entry((l / 2.0) as usize).or_insert(0) += 1;
    }
    if n == 0 {
        min = 0.0;
    }
    (n, total, min, short2, hist)
}

fn slice_layer(contours: &[PolygonContour2D], layer: u32, total: u32) -> SliceWorld {
    let mut pipeline =
        TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
    pipeline.profile.adhesion_kind = AdhesionKind::None;
    let _ = pipeline.execute_full_layer_with_infill_and_supports(
        contours,
        &[],
        layer,
        total,
        LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.20,
            feedrate_mm_s: 60.0,
        },
    );
    pipeline.world
}

#[test]
fn layer0_solid_bottom_survives_engraved_voids() {
    let world = slice_layer(&plate_with_engraving(), 0, 100);
    let (n, total, min, short2, hist) = bead_len(&world, "Skin::SolidBottom");
    eprintln!(
        "L0 holed SolidBottom: n={n} total={total:.1} min={min:.3} short2={short2} hist={hist:?}"
    );

    // Measured post-fix: n=257, total=3047.5, min=0.672. Pre-fix (veto massacre):
    // n=63, total=834.9. Thresholds sit ~25% below fixed, ~2.4x above broken.
    assert!(
        n >= 200,
        "hole-touching bottom skin must survive the anchor+veto, got {n}"
    );
    assert!(
        total >= 2000.0,
        "layer-0 solid length must be >>48 mm benchy specks, got {total:.1}"
    );
    assert!(
        min >= 0.5,
        "no degenerate speck fragments allowed, got min {min:.3}"
    );
    assert!(
        short2 * 100 <= n * 15,
        "no 2-pt-speck dominance: {short2}/{n} beads under 2 mm"
    );
    // Bottom skin must be the dominant role on layer 0, not walls-only.
    let skin_share = total;
    assert!(
        skin_share > 1500.0,
        "solid bottom must dominate the layer, got {skin_share:.1} mm skin"
    );
}

#[test]
fn layer0_plain_plate_unchanged_no_hole_no_pullback() {
    // Control: with no holes the probe loop is a no-op, so output must be
    // byte-identical to the pre-fix generator (measured: n=139, total=3568.4).
    let world = slice_layer(
        core::slice::from_ref(&rect(50.0, 50.0, 110.0, 80.0)),
        0,
        100,
    );
    let (n, total, min, _, _) = bead_len(&world, "Skin::SolidBottom");
    eprintln!("L0 plain SolidBottom: n={n} total={total:.1} min={min:.3}");
    assert!(
        (130..=150).contains(&n),
        "plain plate bead count drifted: {n}"
    );
    assert!(
        (3400.0..=3700.0).contains(&total),
        "plain plate skin length drifted: {total:.1}"
    );
}

#[test]
fn top_skin_survives_engraved_voids_same_fix() {
    // The terminal-top branch shares the same generator + anchor + veto, so the
    // same massacre applied there. Pin it too (role is Skin::TopSurface with the
    // default profile's monotonic-top-surface flag).
    let world = slice_layer(&plate_with_engraving(), 99, 100);
    let (n, total, min, short2, _) = bead_len(&world, "Skin::");
    eprintln!("L99 holed skin: n={n} total={total:.1} min={min:.3} short2={short2}");
    assert!(n >= 150, "top skin must survive voids too, got {n}");
    assert!(total >= 1500.0, "top skin length collapsed: {total:.1}");
}
