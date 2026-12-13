//! Milestone A (CLAIM-1142) acceptance: jump-derived travel moves on `.vir`.
//!
//! `.vir` stores extrusion packets only — audits derive travel from
//! packet-to-packet jumps. A layer's jumps (packet k end → packet k+1
//! start, same layer) must surface as `extrude:false` travel segments in
//! the model (the lane `viz::push_travel` / `current_line` already render
//! as thin hairlines + `TRAVEL` HUD on the `.gcode` path), with duration
//! so `Layer::dur` = beads + travels.
//!
//! Failing-first: gap/duration/HUD/count tests fail until the flatten-side
//! derivation lands; zero-gap and split-range identity pass before and
//! after (they pin the no-regression arms).

use tessera_export::VirWriter;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};
use vectra_layer_viz::{camera, flatten, model, viz};

const TICK_SECONDS: f32 = 0.000_250;
const EPS: f32 = 1.0e-5;
/// Bead width the model path bakes (`viz::bead_instance` fixed 0.42 mm).
const BEAD_W: f32 = 0.42;
/// Travel hairline width (`viz::push_travel` thin tube, ~1/3 bead).
const TRAVEL_W: f32 = 0.12;

fn packet(
    poly_x: [f32; 6],
    poly_y: [f32; 6],
    poly_z: [f32; 6],
    role: u8,
    duration_ticks: u32,
) -> VectraIrQuinticSplinePacket {
    let mut packet = VectraIrQuinticSplinePacket {
        poly_x,
        poly_y,
        poly_z,
        area_poly: [0.084, 0.0, 0.0, 0.0],
        duration_ticks,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 210.0,
        part_fan_pwm: 0,
        reserved_pad: role,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    packet.seal();
    packet
}

fn straight_packet(
    a: [f32; 3],
    b: [f32; 3],
    role: u8,
    duration_ticks: u32,
) -> VectraIrQuinticSplinePacket {
    packet(
        [a[0], b[0] - a[0], 0.0, 0.0, 0.0, 0.0],
        [a[1], b[1] - a[1], 0.0, 0.0, 0.0, 0.0],
        [a[2], b[2] - a[2], 0.0, 0.0, 0.0, 0.0],
        role,
        duration_ticks,
    )
}

fn layer_time_us(packets: &[VectraIrQuinticSplinePacket]) -> u64 {
    packets
        .iter()
        .map(|p| u64::from(p.duration_ticks) * 250)
        .sum()
}

/// Single-layer sealed container at z = 0.2 mm.
fn sealed_vir(packets: &[VectraIrQuinticSplinePacket]) -> Vec<u8> {
    assert!(packets.iter().all(VectraIrQuinticSplinePacket::verify));
    let mut writer = VirWriter::new();
    writer.push_layer(200_000, layer_time_us(packets), packets);
    writer.finish()
}

/// Multi-layer sealed container; `layers` = (z_nm, packets) in file order.
fn sealed_vir_layers(layers: &[(u64, Vec<VectraIrQuinticSplinePacket>)]) -> Vec<u8> {
    let mut writer = VirWriter::new();
    let mut acc_us = 0u64;
    for (z_nm, packets) in layers {
        assert!(packets.iter().all(VectraIrQuinticSplinePacket::verify));
        acc_us += layer_time_us(packets);
        writer.push_layer(*z_nm, acc_us, packets);
    }
    writer.finish()
}

fn panel(model: &model::Model, layer_idx: usize, t_frac: f32) -> viz::Panel {
    viz::panel_for(
        model,
        layer_idx,
        t_frac,
        (0.0, 0.0, 800.0, 600.0),
        [1.0; 3],
        0.5,
        &camera::OrbitCamera::default(),
        &viz::HeatSpec::role(),
    )
}

/// Fraction of `layer.dur()` elapsed just past the middle of seg `seg_idx`.
fn mid_seg_t(layer: &model::Layer, seg_idx: usize) -> f32 {
    let before: f32 = layer.segs[..seg_idx].iter().map(|s| s.dur).sum();
    (before + 0.5 * layer.segs[seg_idx].dur) / layer.dur()
}

/// Above-plate hairlines (travels) vs beads, independent of how travels are
/// encoded as line types: beads bake 0.42 mm, hairlines 0.12 mm.
fn bead_and_travel_counts(p: &viz::Panel) -> (usize, usize) {
    let mut beads = 0;
    let mut travels = 0;
    for i in &p.instances {
        if i.start_pos[2] <= 0.01 {
            continue; // plate chrome at z ~= 0
        }
        if (i.extrusion_width - BEAD_W).abs() < 1e-6 {
            beads += 1;
        } else if (i.extrusion_width - TRAVEL_W).abs() < 1e-6 {
            travels += 1;
        }
    }
    (beads, travels)
}

#[test]
fn travel_gap_between_packets_emits_exactly_one_travel_with_duration() {
    // A starts at machine home ([110,110], CLAIM-1151) so the layer-0
    // entry hop Skips and this probe pins only the inter-packet gap;
    // gap travel runs [120,110] -> B [20,0]->[30,0]. 1.0 s beads each.
    let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let b = straight_packet([20.0, 0.0, 0.2], [30.0, 0.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let m = model::load_vir("gap.vir", &bytes).expect("valid gap .vir must load");

    assert_eq!(m.layers.len(), 1);
    let layer = &m.layers[0];
    assert_eq!(
        layer.segs.len(),
        3,
        "bead, travel, bead — got {:?}",
        layer
            .segs
            .iter()
            .map(|s| (s.extrude, s.a, s.b))
            .collect::<Vec<_>>()
    );
    assert!(layer.segs[0].extrude && layer.segs[2].extrude);
    let travel = &layer.segs[1];
    assert!(!travel.extrude, "middle seg must be the derived travel");
    assert_eq!(travel.a, [120.0, 110.0]);
    assert_eq!(travel.b, [20.0, 0.0]);
    assert!(travel.dur > 0.0, "emitted travel carries duration");
    // Layer dur = beads + travels by design (L87 goes ~zero -> non-zero).
    assert!((layer.dur() - (2.0 + travel.dur)).abs() < EPS);
    assert!((m.total_dur - layer.dur()).abs() < EPS);

    // HUD names the move; nozzle rides through it.
    let t = mid_seg_t(layer, 1);
    assert!(
        viz::current_line(&m, 0, t).starts_with("TRAVEL"),
        "HUD must read TRAVEL mid-travel, got {:?}",
        viz::current_line(&m, 0, t)
    );
    let p = panel(&m, 0, t);
    let (_, travels) = bead_and_travel_counts(&p);
    assert_eq!(travels, 1, "exactly one travel hairline mid-travel");
}

#[test]
fn travel_zero_gap_emits_no_travel() {
    // B starts exactly where A ends: no jump, no travel, no dwell. A
    // starts at home so the layer-0 entry hop Skips (this pins contiguity).
    let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let b = straight_packet([120.0, 110.0, 0.2], [130.0, 110.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let m = model::load_vir("contig.vir", &bytes).expect("valid .vir must load");

    assert_eq!(m.layers.len(), 1);
    let layer = &m.layers[0];
    assert_eq!(layer.segs.len(), 2);
    assert!(layer.segs.iter().all(|s| s.extrude));
    assert!((layer.dur() - 2.0).abs() < EPS, "zero gap adds no dwell");
    let p = panel(&m, 0, 1.0);
    assert_eq!(
        bead_and_travel_counts(&p),
        (2, 0),
        "two beads, zero travel hairlines"
    );
}

#[test]
fn travel_duration_scales_with_gap_length() {
    // Travel speed is a constant: doubling the gap doubles the duration.
    // (Pins linearity without knowing the speed constant.)
    // A starts at home (entry hop Skips) so `travels` is exactly the gap
    // hop this linearity probe pins.
    let vir_for_gap = |gap: f32| {
        let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
        let b = straight_packet(
            [120.0 + gap, 110.0, 0.2],
            [130.0 + gap, 110.0, 0.2],
            1,
            4_000,
        );
        sealed_vir(&[a, b])
    };
    let dur_for = |gap: f32| {
        let m = model::load_vir("gap.vir", &vir_for_gap(gap)).expect("load");
        let travels: Vec<_> = m.layers[0].segs.iter().filter(|s| !s.extrude).collect();
        assert_eq!(travels.len(), 1, "one travel for gap {gap}");
        travels[0].dur
    };
    let d10 = dur_for(10.0);
    let d20 = dur_for(20.0);
    assert!(d10 > 0.0);
    assert!(
        ((d20 / d10) - 2.0).abs() < 0.05,
        "travel duration must scale with gap: d10={d10} d20={d20}"
    );
}

#[test]
fn travel_zhop_degenerate_skipped_but_dwell_preserved() {
    // Same-XY jump (pure Z lift 0.2 -> 0.5): no 2D geometry, but the move
    // takes time — dwell duration is preserved, nozzle still animates.
    // A starts at home (entry hop Skips): the only jump is the pure-Z
    // lift this degeneracy probe pins.
    let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let b = straight_packet([120.0, 110.0, 0.5], [130.0, 110.0, 0.5], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let m = model::load_vir("zhop.vir", &bytes).expect("valid .vir must load");

    let layer = &m.layers[0];
    assert!(
        layer.dur() > 2.0 + 1e-6,
        "degenerate hop keeps dwell: total {} > bead sum 2.0",
        layer.dur()
    );
    let p = panel(&m, 0, 1.0);
    let (beads, travels) = bead_and_travel_counts(&p);
    assert_eq!(travels, 0, "degenerate hop draws no hairline");
    assert_eq!(beads, 2);
    assert!(
        p.instances
            .iter()
            .any(|i| i.line_type == vectra_layer_viz::nozzle::NOZZLE_LINE_TYPE),
        "nozzle still animates through the hop"
    );
}

#[test]
fn travel_nan_jump_emits_no_geometry_but_keeps_dwell() {
    // Non-finite jump endpoint: no instance anywhere, dwell kept
    // (mirrors the adaptive_spans non-finite guard).
    let a = straight_packet([0.0, 0.0, 0.2], [10.0, 0.0, 0.2], 1, 4_000);
    let b = straight_packet([f32::NAN, 0.0, 0.2], [20.0, 0.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let flat = flatten::flatten_vir(&bytes).expect("NaN .vir must flatten");
    assert_eq!(flat.len(), 1);
    assert!(
        flat[0].instances.iter().all(|i| {
            i.start_pos.iter().chain(&i.end_pos).all(|v| v.is_finite())
        }),
        "no non-finite draw geometry"
    );
    let m = model::load_vir("nan.vir", &bytes).expect("NaN .vir must load");
    assert!(
        m.total_dur > 2.0 + 1e-6,
        "NaN jump keeps dwell: total {} > bead sum 2.0",
        m.total_dur
    );
}

#[test]
fn travel_split_range_vs_atomic_identity_incl_travels() {
    // Tiling [0,n) in >= 2 chunks (concat + z-sort) must reproduce the
    // atomic parse exactly — including the entering layer's entry-hop, so
    // the chunked/streaming loader draws the same travels.
    let l0 = vec![straight_packet([0.0, 0.0, 0.2], [5.0, 0.0, 0.2], 1, 4_000)];
    let l1 = vec![
        straight_packet([0.0, 0.0, 0.4], [10.0, 0.0, 0.4], 1, 4_000),
        straight_packet([25.0, 0.0, 0.4], [35.0, 0.0, 0.4], 4, 2_000),
    ];
    let l2 = vec![straight_packet([0.0, 0.0, 0.6], [8.0, 0.0, 0.6], 3, 4_000)];
    let bytes = sealed_vir_layers(&[
        (200_000, l0),
        (400_000, l1),
        (600_000, l2),
    ]);

    // Flat-level identity over every public field.
    let atomic = flatten::flatten_vir(&bytes).expect("atomic flatten");
    let mut chunked = Vec::new();
    for (start, count) in [(0u32, 2u32), (2u32, 1u32)] {
        chunked.extend(
            flatten::flatten_vir_range(&bytes, start, count).expect("range flatten"),
        );
    }
    chunked.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    assert_eq!(atomic.len(), chunked.len());
    for (a, c) in atomic.iter().zip(chunked.iter()) {
        assert!((a.z_mm - c.z_mm).abs() < EPS);
        assert_eq!(a.ranges, c.ranges);
        assert_eq!(a.instances.len(), c.instances.len());
        for (ai, ci) in a.instances.iter().zip(c.instances.iter()) {
            assert_eq!(ai.start_pos, ci.start_pos);
            assert_eq!(ai.end_pos, ci.end_pos);
            assert_eq!(ai.line_type, ci.line_type);
            assert_eq!(ai.extrusion_width, ci.extrusion_width);
            assert_eq!(ai.layer_height, ci.layer_height);
            assert_eq!(ai.heat_rgb, ci.heat_rgb);
        }
        assert_eq!(a.playback, c.playback);
        assert_eq!(a.bbox_min, c.bbox_min);
        assert_eq!(a.bbox_max, c.bbox_max);
        assert_eq!(a.is_empty(), c.is_empty());
    }

    // Model-level identity (carries travels): chunked records assembled
    // exactly like the atomic path must match seg-for-seg.
    let atomic_m = model::load_vir("split.vir", &bytes).expect("atomic model");
    let mut recs = Vec::new();
    for (start, count) in [(0u32, 2u32), (2u32, 1u32)] {
        recs.extend(
            model::vir_layer_records(&bytes, start, count).expect("chunk records"),
        );
    }
    let chunked_m = model::assemble_vir_model("split.vir", recs);
    assert_eq!(atomic_m.layers.len(), chunked_m.layers.len());
    assert!((atomic_m.total_dur - chunked_m.total_dur).abs() < 1e-3);
    for (al, cl) in atomic_m.layers.iter().zip(chunked_m.layers.iter()) {
        assert!((al.z - cl.z).abs() < EPS);
        assert!((al.t0 - cl.t0).abs() < 1e-3);
        assert_eq!(al.segs.len(), cl.segs.len());
        for (a, c) in al.segs.iter().zip(cl.segs.iter()) {
            assert_eq!((a.extrude, a.role), (c.extrude, c.role));
            assert_eq!(a.a, c.a);
            assert_eq!(a.b, c.b);
            assert!((a.dur - c.dur).abs() < 1e-6);
        }
    }
}

#[test]
fn travel_stationary_packets_joined_by_jump_are_non_empty() {
    // Two stationary (zero-length, timed) packets 50 mm apart: no bead
    // geometry at all, but the derived jump draws one hairline — the layer
    // reads non-empty (`is_empty` keys off beads AND travels) so
    // travel-linked layers reach the bead pipeline instead of blanking.
    // `a` sits exactly at machine home: the layer-0 entry hop Skips, so
    // the a->b jump is the one pinned hairline (dwell, travel, dwell).
    let a = straight_packet([110.0, 110.0, 0.2], [110.0, 110.0, 0.2], 1, 4_000);
    let b = straight_packet([50.0, 0.0, 0.2], [50.0, 0.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let flat = flatten::flatten_vir(&bytes).expect("valid .vir must flatten");
    assert_eq!(flat.len(), 1);
    assert!(flat[0].instances.is_empty(), "no bead geometry");
    assert_eq!(flat[0].travels.len(), 1, "one jump-derived hairline");
    assert!(!flat[0].is_empty(), "travel-only layer is non-empty");
    assert!(flatten::union_bbox(&flat).is_some());
    let m = model::load_vir("stat.vir", &bytes).expect("load");
    assert_eq!(m.layers[0].segs.len(), 3, "dwell, travel, dwell");
    assert_eq!(m.layers[0].segs.iter().filter(|s| !s.extrude).count(), 1);
}

#[test]
fn travels_not_counted_as_outer_walls() {
    // Two outer-wall beads + one gap travel: bead count is unaffected by
    // travel presence, and the travel draws thin + distinct, never as a
    // bead (whatever line_type encoding the implementer chooses — width
    // separation is encoding-proof).
    // A starts at home (entry hop Skips) so exactly the gap travel
    // separates the bead counts this probe pins.
    let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let b = straight_packet([20.0, 0.0, 0.2], [30.0, 0.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let m = model::load_vir("outer.vir", &bytes).expect("valid .vir must load");

    let layer = &m.layers[0];
    let beads: Vec<_> = layer.segs.iter().filter(|s| s.extrude).collect();
    let travels: Vec<_> = layer.segs.iter().filter(|s| !s.extrude).collect();
    assert_eq!(beads.len(), 2, "both outer-wall beads retained");
    assert!(beads.iter().all(|s| s.role == 1));
    assert_eq!(travels.len(), 1, "exactly one derived travel");

    let p = panel(&m, 0, 1.0);
    let (bead_geoms, travel_geoms) = bead_and_travel_counts(&p);
    assert_eq!(bead_geoms, 2, "bead geometry count ignores travels");
    assert_eq!(travel_geoms, 1, "travel draws exactly one thin hairline");
    // Bead duration accounting is travel-free: 2 x 4000 ticks x 250 us.
    let bead_dur: f32 = beads.iter().map(|s| s.dur).sum();
    assert!((bead_dur - 2.0 * 4_000.0 * TICK_SECONDS).abs() < EPS);
}

#[test]
fn travel_hairline_renders_in_all_heat_modes() {
    // Milestone A follow-up: the 0.12 mm travel hairline must survive all 8
    // heat modes (headless GPU capture is environmentally blocked, so
    // panel + pure-function assertions are the acceptance). Travel physics
    // per `viz::heat_albedo`: ambient temp, zero healing/pressure/flow.
    // A starts at home (entry hop Skips) so `find(!extrude)` is the gap
    // travel whose speed/heat this probe pins, in every mode.
    let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let b = straight_packet([20.0, 0.0, 0.2], [30.0, 0.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let m = model::load_vir("heat.vir", &bytes).expect("valid .vir must load");
    let layer = &m.layers[0];
    let travel = layer.segs.iter().find(|s| !s.extrude).expect("one travel");
    // Implied travel speed pins the velocity-mode tint basis.
    let gap_len = ((travel.b[0] - travel.a[0]).powi(2)
        + (travel.b[1] - travel.a[1]).powi(2))
    .sqrt();
    let speed = gap_len / travel.dur;
    assert!(
        (speed - 120.0).abs() / 120.0 < 0.05,
        "travel speed pins velocity tint: got {speed:.1} mm/s"
    );
    let t = mid_seg_t(layer, 1);
    let lin = viz::srgb_to_linear;
    for mode in 0..8u32 {
        let spec = viz::HeatSpec::wire(mode, 25.0, 215.0);
        let p = viz::panel_for(
            &m,
            0,
            t,
            (0.0, 0.0, 800.0, 600.0),
            [1.0; 3],
            0.5,
            &camera::OrbitCamera::default(),
            &spec,
        );
        let hairs: Vec<_> = p
            .instances
            .iter()
            .filter(|i| {
                i.start_pos[2] > 0.01
                    && (i.extrusion_width - TRAVEL_W).abs() < 1e-6
            })
            .collect();
        assert_eq!(hairs.len(), 1, "hairline must render in mode {mode}");
        let heat = hairs[0].heat_rgb;
        assert!(
            heat.iter().all(|v| v.is_finite()),
            "mode {mode}: finite heat, got {heat:?}"
        );
        // Panel bake matches the pure function exactly.
        let expect = viz::heat_albedo(&spec, travel, layer.z);
        for (h, e) in heat.iter().zip(expect.iter()) {
            assert!((h - e).abs() < 1e-6, "mode {mode}: panel==heat_albedo");
        }
        match mode {
            0 => assert_eq!(heat, [0.0; 3], "role mode bakes zeros"),
            2 => {
                // Thermal reads AMBIENT for travels: identical to a bead
                // held at ambient, distinct from a hot bead.
                let mut beadish = travel.clone();
                beadish.extrude = true;
                beadish.temp_c = 25.0;
                assert_eq!(viz::heat_albedo(&spec, &beadish, layer.z), expect);
                let hot = layer.segs.iter().find(|s| s.extrude).unwrap();
                assert_ne!(viz::heat_albedo(&spec, hot, layer.z), expect);
            }
            4 => {
                // Z mode keys off layer elevation only: travel == bead.
                let bead = layer.segs.iter().find(|s| s.extrude).unwrap();
                assert_eq!(viz::heat_albedo(&spec, bead, layer.z), expect);
            }
            5 => assert!(
                heat.iter().any(|v| *v != 0.0),
                "flow-zero still draws a tint, got {heat:?}"
            ),
            6 => assert_eq!(
                heat,
                [lin(0.85), lin(0.0), lin(0.0)],
                "healing-zero pin"
            ),
            7 => assert_eq!(
                heat,
                [lin(0.1), lin(0.2), lin(0.95)],
                "pressure-zero pin"
            ),
            _ => {}
        }
    }
    // Degenerate timing guard: zero-duration segs must not panic or
    // poison any mode (speed falls back to 0 inside `heat_albedo`).
    let mut zero = travel.clone();
    zero.dur = 0.0;
    for mode in 0..8u32 {
        let spec = viz::HeatSpec::wire(mode, 25.0, 215.0);
        let h = viz::heat_albedo(&spec, &zero, layer.z);
        assert!(h.iter().all(|v| v.is_finite()), "mode {mode} zero-dur finite");
    }
}
