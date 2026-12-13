//! Gate 2 empirical probes (challenger track) for milestone A travel tubes.
//!
//! Black-box boundary / concurrency probes against the public
//! `flatten` + `model` API. Complements the writer's
//! `travel_derivation.rs` (gap, zero-gap, zhop, NaN, 2-chunk split,
//! stationary, outer-wall count, heat modes) with the cases it does not
//! cover: empty layers (chain-break + chunk seeded after an empty layer),
//! single-packet layers, +/-Inf jumps, huge-but-finite jumps, overflow-scale
//! jumps (no-panic), many-packet travel counts, and concurrent disjoint
//! range flattening. Every test below passes on the current implementation;
//! behavioural observations that merit writer follow-up are noted inline.

use tessera_export::VirWriter;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};
use vectra_layer_viz::{flatten, model};

const TICK_SECONDS: f32 = 0.000_250;
const TRAVEL_SPEED_MM_S: f32 = 120.0;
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

fn layer_time_us(packets: &[VectraIrQuinticSplinePacket]) -> u64 {
    packets
        .iter()
        .map(|p| u64::from(p.duration_ticks) * 250)
        .sum()
}

/// Multi-layer sealed container; `layers` = (z_nm, packets) in file order.
/// Empty packet slices are legal (zero-packet layers).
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

fn sorted(mut layers: Vec<flatten::FlatLayer>) -> Vec<flatten::FlatLayer> {
    layers.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    layers
}

#[test]
fn probe_empty_layer_is_empty_and_breaks_entry_chain() {
    // L0 starts at machine home ([110,110], CLAIM-1151: entry hop Skips);
    // L1 empty; L2 single packet at x=0..5. The empty layer must read
    // empty AND break the entry-hop chain, so L2 derives no entry travel
    // (strictly intra-layer travels). This probe pins the empty-break,
    // not the home hop.
    let l0 = vec![straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4)];
    let l2 = vec![straight_packet([0.0, 0.0, 0.6], [5.0, 0.0, 0.6], 1, 4)];
    let bytes = sealed_vir_layers(&[
        (200_000, l0),
        (400_000, Vec::new()),
        (600_000, l2),
    ]);
    let flat = flatten::flatten_vir(&bytes).expect("atomic flatten");
    assert_eq!(flat.len(), 3);
    assert!(flat[1].is_empty(), "zero-packet layer reads empty");
    assert!(flat[1].travels.is_empty());
    assert!(flat[1].playback.is_empty());
    assert!(
        flat[2].travels.is_empty(),
        "no entry hop across the empty layer"
    );
    assert!(
        flat[2].playback.iter().all(|s| s.extrude),
        "L2 playback is beads only"
    );
    assert!(flatten::union_bbox(&flat).is_some());

    // Model level: no extrude:false segs anywhere in this container.
    let m = model::load_vir("empty_chain.vir", &bytes).expect("load");
    assert_eq!(m.layers.len(), 3);
    assert!(
        m.layers.iter().flat_map(|l| &l.segs).all(|s| s.extrude),
        "no travels derived across the empty layer"
    );

    // Split identity with a chunk boundary on BOTH sides of the empty
    // layer: [(0,2),(2,1)] seeds chunk 2 from empty L1 (-> None), while
    // [(0,1),(1,2)] threads the break intra-chunk. Both must equal atomic.
    for tiling in [[(0u32, 2u32), (2u32, 1u32)], [(0u32, 1u32), (1u32, 2u32)]] {
        let mut chunked = Vec::new();
        for (start, count) in tiling {
            chunked.extend(
                flatten::flatten_vir_range(&bytes, start, count).expect("range"),
            );
        }
        let chunked = sorted(chunked);
        assert_eq!(flat.len(), chunked.len());
        for (a, c) in flat.iter().zip(chunked.iter()) {
            assert!((a.z_mm - c.z_mm).abs() < EPS);
            assert_eq!(a.instances.len(), c.instances.len());
            assert_eq!(a.travels.len(), c.travels.len());
            for (at, ct) in a.travels.iter().zip(c.travels.iter()) {
                assert_eq!(at.start_pos, ct.start_pos);
                assert_eq!(at.end_pos, ct.end_pos);
            }
            assert_eq!(a.playback, c.playback);
            assert_eq!(a.is_empty(), c.is_empty());
        }
    }
}

#[test]
fn probe_single_packet_layer_emits_no_travels() {
    // Single packet starting at machine home: the layer-0 entry hop Skips
    // (zero-gap), so nothing to jump from/to — pins the Skip arm.
    let bytes = sealed_vir_layers(&[(
        200_000,
        vec![straight_packet([110.0, 110.0, 0.2], [120.0, 110.0, 0.2], 1, 4)],
    )]);
    let flat = flatten::flatten_vir(&bytes).expect("flatten");
    assert_eq!(flat.len(), 1);
    assert!(flat[0].travels.is_empty(), "nothing to jump from/to");
    assert!(!flat[0].is_empty());
    assert!(flat[0].playback.iter().all(|s| s.extrude));
    let dur: f32 = flat[0].playback.iter().map(|s| s.duration_secs).sum();
    assert!(
        (dur - 4.0 * TICK_SECONDS).abs() < 1e-9,
        "layer dur is exactly the packet ticks, got {dur}"
    );
}

#[test]
fn probe_inf_jump_emits_no_geometry_keeps_dwell_without_panic() {
    // Second packet starts at +Inf: non-finite policy (same arm as NaN) —
    // no travel instance, single-tick dwell preserved, beads intact.
    // NOTE (writer follow-up): the dwell arm joins [a, s] into the bbox
    // unconditionally, so +/-Inf (unlike NaN, whose comparisons are false)
    // propagates into bbox_max/min. Bead spans share the pattern, so any
    // hardening belongs at container validation, not in derive_travel.
    // `a` starts at home (entry hop Skips): the only jump is the +Inf one.
    let a = straight_packet([110.0, 110.0, 0.2], [5.0, 0.0, 0.2], 1, 4);
    let b = straight_packet([f32::INFINITY, 0.0, 0.2], [10.0, 0.0, 0.2], 1, 4);
    let bytes = sealed_vir_layers(&[(200_000, vec![a, b])]);
    let flat = flatten::flatten_vir(&bytes).expect("flatten must not panic");
    assert!(flat[0].travels.is_empty(), "no geometry for +Inf jump");
    let dwells: Vec<_> = flat[0].playback.iter().filter(|s| !s.extrude).collect();
    assert_eq!(dwells.len(), 1, "exactly one dwell-only travel seg");
    assert!((dwells[0].duration_secs - TICK_SECONDS).abs() < 1e-9);
    assert_eq!(
        flat[0].playback.iter().filter(|s| s.extrude).count(),
        2,
        "both beads intact"
    );
}

#[test]
fn probe_huge_finite_jump_stays_sane() {
    // 1e6 mm gap: representable, duration = len / 120 mm/s, one hairline.
    // `a` starts at home (entry hop Skips): the only travel is the huge
    // but finite gap this sanity probe pins.
    let a = straight_packet([110.0, 110.0, 0.2], [5.0, 0.0, 0.2], 1, 4);
    let b = straight_packet([1_000_005.0, 0.0, 0.2], [1_000_010.0, 0.0, 0.2], 1, 4);
    let bytes = sealed_vir_layers(&[(200_000, vec![a, b])]);
    let flat = flatten::flatten_vir(&bytes).expect("flatten");
    assert_eq!(flat[0].travels.len(), 1);
    let inst = &flat[0].travels[0];
    assert_eq!(inst.start_pos, [5.0, 0.0, 0.2]);
    assert_eq!(inst.end_pos, [1_000_005.0, 0.0, 0.2]);
    let dwells: Vec<_> = flat[0].playback.iter().filter(|s| !s.extrude).collect();
    assert_eq!(dwells.len(), 1);
    let expect = 1_000_000.0 / TRAVEL_SPEED_MM_S;
    assert!(
        (dwells[0].duration_secs - expect).abs() / expect < 1e-5,
        "travel dur = gap / speed, got {}",
        dwells[0].duration_secs
    );
    assert!(dwells[0].duration_secs.is_finite());
}

#[test]
fn probe_overflow_scale_jump_never_panics() {
    // 1e20 mm gap: f32 len_sq overflows to +Inf, so the derived duration
    // is +Inf (same f32-sqrt pattern as the bead span-speed path — any
    // hardening belongs there jointly, not in travel code alone). Pinned
    // here: flatten succeeds without panic and emits at most one travel.
    // `a` starts at home (entry hop Skips): at most the overflow jump
    // itself may draw; flatten must not panic either way.
    let a = straight_packet([110.0, 110.0, 0.2], [5.0, 0.0, 0.2], 1, 4);
    let b = straight_packet([1e20, 0.0, 0.2], [1e20 + 5.0, 0.0, 0.2], 1, 4);
    let flat = flatten::flatten_vir(&sealed_vir_layers(&[(200_000, vec![a, b])]))
        .expect("flatten must not panic");
    assert!(flat[0].travels.len() <= 1);
}

#[test]
fn probe_many_packet_layer_travel_count_and_timing() {
    // 500 packets, 5 mm gaps, rowed at y=110 starting from home x=110:
    // the layer-0 entry hop Skips so exactly the 499 internal jumps draw.
    let mut pkts = Vec::new();
    for i in 0..500u32 {
        let x = 110.0 + (i as f32) * 10.0;
        pkts.push(straight_packet([x, 110.0, 0.2], [x + 5.0, 110.0, 0.2], 1, 4));
    }
    let bytes = sealed_vir_layers(&[(200_000, pkts)]);
    let t0 = std::time::Instant::now();
    let flat = flatten::flatten_vir(&bytes).expect("flatten");
    let dt = t0.elapsed();
    assert_eq!(flat[0].travels.len(), 499);
    let travel_dur: f32 = flat[0]
        .playback
        .iter()
        .filter(|s| !s.extrude)
        .map(|s| s.duration_secs)
        .sum();
    let expect = 499.0 * 5.0 / TRAVEL_SPEED_MM_S;
    assert!(
        (travel_dur - expect).abs() / expect < 1e-4,
        "travel dur sums gaps/speed, got {travel_dur}"
    );
    eprintln!("probe: 500-packet layer flattened in {dt:?}");
}

#[test]
fn probe_concurrent_disjoint_range_flatten_matches_atomic() {
    // Four threads flatten disjoint quarters of an 8-layer container
    // (every layer carries an internal gap -> travels); concat + z-sort
    // must reproduce the atomic parse exactly, travels lane included.
    let mut layers: Vec<(u64, Vec<VectraIrQuinticSplinePacket>)> = Vec::new();
    for li in 0..8u32 {
        let z = 0.2 + (li as f32) * 0.2;
        layers.push((
            (li as u64 + 1) * 200_000,
            vec![
                straight_packet([0.0, 0.0, z], [5.0, 0.0, z], 1, 4),
                straight_packet([15.0, 0.0, z], [20.0, 0.0, z], 4, 4),
            ],
        ));
    }
    let bytes = sealed_vir_layers(&layers);
    let atomic = flatten::flatten_vir(&bytes).expect("atomic");
    for (li, l) in atomic.iter().enumerate() {
        // Every layer carries 2 travels: the internal 10 mm jump, plus
        // the entry hop — machine-home hop on L0 (CLAIM-1151), previous
        // layer's end (x=20 -> x=0) above. Chunked ranges seed identically.
        assert_eq!(l.travels.len(), 2, "layer {li}");
        let _ = li;
    }

    let b = &bytes;
    let parts: Vec<Vec<flatten::FlatLayer>> = std::thread::scope(|s| {
        let handles: Vec<_> = [(0u32, 2u32), (2, 2), (4, 2), (6, 2)]
            .into_iter()
            .map(|(start, count)| {
                s.spawn(move || flatten::flatten_vir_range(b, start, count).expect("range"))
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("thread")).collect()
    });
    let chunked = sorted(parts.into_iter().flatten().collect());
    assert_eq!(atomic.len(), chunked.len());
    for (a, c) in atomic.iter().zip(chunked.iter()) {
        assert!((a.z_mm - c.z_mm).abs() < EPS);
        assert_eq!(a.instances.len(), c.instances.len());
        assert_eq!(a.travels.len(), c.travels.len());
        for (at, ct) in a.travels.iter().zip(c.travels.iter()) {
            assert_eq!(at.start_pos, ct.start_pos);
            assert_eq!(at.end_pos, ct.end_pos);
            assert_eq!(at.line_type, ct.line_type);
        }
        assert_eq!(a.playback, c.playback);
        assert_eq!(a.is_empty(), c.is_empty());
    }
}
