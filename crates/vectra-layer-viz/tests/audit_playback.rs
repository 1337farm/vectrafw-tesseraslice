//! Failing-first regressions for the high-severity viewer audit findings.
//!
//! Every fixture is a real CRC-sealed `.vir` container. Remediated AUDIT tests
//! and controls run together so fixture construction and packet math cannot
//! silently bit-rot.

use tessera_export::VirWriter;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};
use vectra_layer_viz::{camera, flatten, model, viz};

const TICK_SECONDS: f32 = 0.000_250;
const EPS: f32 = 1.0e-5;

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

fn sealed_vir(packets: &[VectraIrQuinticSplinePacket]) -> Vec<u8> {
    assert!(packets.iter().all(VectraIrQuinticSplinePacket::verify));
    let cumulative_time_us = packets
        .iter()
        .map(|packet| u64::from(packet.duration_ticks) * 250)
        .sum();
    let mut writer = VirWriter::new();
    writer.push_layer(200_000, cumulative_time_us, packets);
    writer.finish()
}

fn panel_at(model: &model::Model, t_frac: f32) -> viz::Panel {
    viz::panel_for(
        model,
        0,
        t_frac,
        (0.0, 0.0, 800.0, 600.0),
        [1.0; 3],
        0.0,
        &camera::OrbitCamera::default(),
        &viz::HeatSpec::role(),
    )
}

fn nozzle_tip(panel: &viz::Panel) -> [f32; 3] {
    panel
        .instances
        .iter()
        .find(|instance| instance.line_type == 21)
        .expect("panel must contain a nozzle marker")
        .start_pos
}

#[test]
fn control_curved_packet_eval_has_equal_endpoints_and_bowed_midpoint() {
    let curved = packet(
        [0.0, 0.0, 4.0, -4.0, 0.0, 0.0],
        [0.0; 6],
        [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
        1,
        4_000,
    );

    assert!(curved.verify());
    assert_eq!(curved.eval_position(0.0)[0], 0.0);
    assert_eq!(curved.eval_position(1.0)[0], 0.0);
    // x(u) = 4u² - 4u³, hence x(1/2) = 4/4 - 4/8 = 1/2.
    assert!((curved.eval_position(0.5)[0] - 0.5).abs() < EPS);
    assert_eq!(curved.duration_ticks, 4_000);
    assert!((curved.duration_ticks as f32 * TICK_SECONDS - 1.0).abs() < EPS);
}

#[test]
fn control_valid_straight_vir_loads_with_nonempty_duration() {
    // Fixture starts at machine home ([110,110]): the layer-0 entry hop
    // Skips, so this control pins the bead load, not the home hop.
    let straight = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[straight]);
    assert!(bytes.starts_with(b"VIRC"));

    let flat = flatten::flatten_vir(&bytes).expect("valid sealed .vir must flatten");
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].instances.len(), 1);
    assert_eq!(flat[0].instances[0].start_pos, [110.0, 110.0, 0.2]);
    assert_eq!(flat[0].instances[0].end_pos, [120.0, 110.0, 0.2]);

    let model = model::load_vir("straight.vir", &bytes).expect("valid sealed .vir must load");
    assert_eq!(model.layers.len(), 1);
    assert_eq!(model.layers[0].segs.len(), 1);
    assert_eq!(model.layers[0].segs[0].a, [110.0, 110.0]);
    assert_eq!(model.layers[0].segs[0].b, [120.0, 110.0]);
    assert!(model.layers[0].segs[0].dur.is_finite());
    assert!(model.layers[0].segs[0].dur > 0.0);
    assert!(model.total_dur > 0.0);
}

#[test]
fn control_empty_and_comment_only_gcode_loading_is_safe() {
    for (name, bytes) in [
        ("empty.gcode", &b""[..]),
        ("comments.gcode", &b"; audit fixture\n;TYPE:Infill\n\n"[..]),
    ] {
        let model = model::load_gcode(name, bytes).expect("empty G-code is valid input");
        assert!(model.layers.is_empty(), "unexpected layers for {name}");
        assert_eq!(model.total_dur, 0.0, "unexpected duration for {name}");
        assert_eq!(model::locate(&model, 1.0), (0, 0, 0.0));
        assert!(viz::current_line(&model, 0, 0.5).is_empty());
    }
}

#[test]
fn rnd01_panel_for_accepts_default_and_empty_gcode_models() {
    // A direct call is intentional: the current implementation panics here.
    let default_panel = viz::panel_for(
        &model::Model::default(),
        0,
        0.0,
        (0.0, 0.0, 390.0, 844.0),
        [1.0; 3],
        0.0,
        &camera::OrbitCamera::default(),
        &viz::HeatSpec::role(),
    );
    assert!(!default_panel.instances.is_empty());
    // Fixed 220 bed only: flat chrome 15 (grid) + 16 (border) + 17 (green
    // center) + RGB axes 18/19/20 — no beads, no nozzle.
    assert!(default_panel.instances.iter().all(|i| (15..=20).contains(&i.line_type)));
    assert_eq!(default_panel.instances.iter().filter(|i| i.line_type == 17).count(), 2);

    for (name, bytes) in [
        ("empty.gcode", &b""[..]),
        ("comments.gcode", &b"; comment only\n;TYPE:Infill\n"[..]),
    ] {
        let model = model::load_gcode(name, bytes).expect("empty G-code is valid input");
        let panel = panel_at(&model, 0.5);
        // Fixed 220 bed only for empty models (flat chrome 15..=20).
        assert!(!panel.instances.is_empty(), "plate grid missing for {name}");
        assert!(
            panel.instances.iter().all(|i| (15..=20).contains(&i.line_type)),
            "unexpected geometry for {name}"
        );
    }
}

#[test]
fn rnd08_curved_quintic_tessellates_and_bounds_include_interior() {
    let curved = packet(
        [0.0, 0.0, 4.0, -4.0, 0.0, 0.0],
        [0.0; 6],
        [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
        1,
        4_000,
    );
    let bytes = sealed_vir(&[curved]);
    let flat = flatten::flatten_vir(&bytes).expect("valid curved .vir must flatten");

    assert_eq!(flat.len(), 1);
    assert!(
        flat[0].instances.len() >= 2,
        "a curved packet needs multiple tessellated segments, got {}",
        flat[0].instances.len()
    );
    assert!(
        flat[0].bbox_max[0] >= 0.5 - EPS,
        "interior x(0.5)=0.5 is outside flattened bounds: {:?}..={:?}",
        flat[0].bbox_min,
        flat[0].bbox_max
    );
}

#[test]
fn rnd09_model_and_nozzle_keep_packet_order_across_role_buckets() {
    // A is written first but belongs to the later infill draw bucket. B is
    // written second and belongs to the earlier outer-wall draw bucket.
    // A starts at machine home (entry hop Skips): playback stays in
    // packet order [A, travel, B], independent of render draw buckets.
    let a = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 4, 4_000);
    let b = straight_packet([20.0, 0.0, 0.2], [30.0, 0.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[a, b]);
    let model = model::load_vir("ordered.vir", &bytes).expect("valid ordered .vir must load");

    assert_eq!(model.layers.len(), 1);
    let segs = &model.layers[0].segs;
    // A 10 mm gap separates the packets, so flatten derives one travel hop
    // between them: playback stays in packet order [A, travel, B],
    // independent of render draw buckets.
    assert_eq!(segs.len(), 3, "bead A, derived travel, bead B");
    assert!(segs[0].extrude && !segs[1].extrude && segs[2].extrude);
    let actual_order: Vec<(u32, [f32; 2], [f32; 2])> =
        segs.iter().map(|seg| (seg.role, seg.a, seg.b)).collect();
    assert_eq!(
        actual_order,
        vec![
            (4, [110.0, 110.0], [120.0, 110.0]),
            (0, [120.0, 110.0], [20.0, 0.0]),
            (1, [20.0, 0.0], [30.0, 0.0]),
        ],
        "playback must remain [A, travel, B], independent of render draw buckets"
    );
    // Mid-bead probe fractions come from the timed segs (bead A spans
    // [0, 1.0] s, the travel ride follows, bead B closes), not wall-clock
    // quarters — layer dur is beads + travels now.
    let total = model.layers[0].dur();
    let mid_a = nozzle_tip(&panel_at(&model, 0.5 * segs[0].dur / total));
    assert_eq!(mid_a, [115.0, 110.0, 0.2], "nozzle must traverse A first");
    let mid_b_at = segs[0].dur + segs[1].dur + 0.5 * segs[2].dur;
    let mid_b = nozzle_tip(&panel_at(&model, mid_b_at / total));
    assert_eq!(mid_b, [25.0, 0.0, 0.2], "nozzle must traverse B second");
}

#[test]
fn rnd10_packet_ticks_drive_model_playback_duration() {
    // Fixture starts at home: no entry hop, total stays exactly the ticks.
    let straight = straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4_000);
    let bytes = sealed_vir(&[straight]);
    let model = model::load_vir("duration.vir", &bytes).expect("valid timed .vir must load");

    // VectraIR runs at 4 kHz: 4000 ticks × 250 µs/tick = 1 second.
    assert!(
        (model.total_dur - 1.0).abs() < EPS,
        "got {} s",
        model.total_dur
    );
    assert_eq!(model.layers[0].segs.len(), 1);
    assert!((model.layers[0].segs[0].dur - 1.0).abs() < EPS);
}

#[test]
fn rnd10_pure_z_packet_with_differing_endpoint_z_is_not_discarded() {
    // Vertical bead at home XY: the layer-0 entry hop Skips (zero 2D gap),
    // so the pure-Z packet stands alone as this probe requires.
    let vertical = straight_packet([110.0, 110.0, 0.2], [110.0, 110.0, 0.4], 1, 4_000);
    let bytes = sealed_vir(&[vertical]);

    // The flatten representation is 3D and proves that the fixture really has
    // distinct endpoint Z values. Public model::Seg is currently XY-only, so
    // model retention and packet-timed playback are its strongest assertions.
    let flat = flatten::flatten_vir(&bytes).expect("valid vertical .vir must flatten");
    assert_eq!(flat[0].instances.len(), 1);
    assert_eq!(flat[0].instances[0].start_pos, [110.0, 110.0, 0.2]);
    assert_eq!(flat[0].instances[0].end_pos, [110.0, 110.0, 0.4]);

    let model = model::load_vir("vertical.vir", &bytes).expect("valid vertical .vir must load");
    assert_eq!(model.layers.len(), 1);
    assert_eq!(
        model.layers[0].segs.len(),
        1,
        "pure-Z packet must remain in model playback"
    );
    assert!((model.layers[0].segs[0].dur - 1.0).abs() < EPS);
    assert!((model.total_dur - 1.0).abs() < EPS);
}
