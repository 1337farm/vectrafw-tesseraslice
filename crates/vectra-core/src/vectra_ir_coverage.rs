#![cfg(test)]

//! Lean coverage for `vectra-core::vectra_ir`: quintic spline eval derivatives,
//! CRC seal/verify, `from_bead_chord_continuous`, feedforward flags, homing
//! interrupt frame. Pure deterministic math — no I/O.

extern crate alloc;
use vectra_core::vectra_ir::{
    BeadChordSpec, FeedforwardEventFlags, HomingSwitchId, SplitMcuHomingInterruptFrame,
    VectraIrQuinticSplinePacket, VECTRA_IR_MAGIC,
};
fn f32_approx(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol.max(1e-5)
}

// ---------------------------------------------------------------------------
// Packet construction / seal / verify / crc
// ---------------------------------------------------------------------------

#[test]
fn packet_default_zeroes() {
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0; 6],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.0; 4],
        duration_ticks: 0,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    assert!(pkt.poly_x.iter().all(|&v| v == 0.0));
    assert!(pkt.poly_y.iter().all(|&v| v == 0.0));
    assert!(pkt.poly_z.iter().all(|&v| v == 0.0));
    assert!(pkt.area_poly.iter().all(|&v| v == 0.0));
    assert_eq!(pkt.duration_ticks, 0);
    assert_eq!(pkt.target_extruder_mm, 0.0);
    assert_eq!(pkt.target_hotend_temp_c, 0.0);
    assert_eq!(pkt.part_fan_pwm, 0);
    assert_eq!(pkt.reserved_pad, 0);
    assert_eq!(pkt.feedforward_flags, FeedforwardEventFlags::NONE);
    assert_eq!(pkt.crc32c, 0);
}

#[test]
fn packet_compute_crc_is_deterministic() {
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.5, 0.0, 0.0, 0.0],
        duration_ticks: 400,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 128,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::BRICK_STACKED_PERIMETER,
        crc32c: 0,
    };
    let c1 = pkt.compute_crc32c();
    let c2 = pkt.compute_crc32c();
    assert_eq!(c1, c2);
}

#[test]
fn packet_seal_then_verify() {
    let mut pkt = VectraIrQuinticSplinePacket {
        poly_x: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        poly_y: [2.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
        area_poly: [0.084, 0.0, 0.0, 0.0],
        duration_ticks: 400,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    assert!(!pkt.verify());
    pkt.seal();
    assert!(pkt.verify());
}

#[test]
fn packet_verify_fails_after_corrupting_payload() {
    let mut pkt = VectraIrQuinticSplinePacket {
        poly_x: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        poly_y: [2.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
        area_poly: [0.084, 0.0, 0.0, 0.0],
        duration_ticks: 400,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    pkt.seal();
    assert!(pkt.verify());
    pkt.poly_x[0] += 1.0; // corrupt payload without re-sealing
    assert!(!pkt.verify());
}

// ---------------------------------------------------------------------------
// Horner position eval
// ---------------------------------------------------------------------------

#[test]
fn eval_position_power_basis_start_and_end() {
    // poly_x = [x0, x1-x0, 0,0,0,0] => p(u) = x0 + (x1-x0)*u
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [10.0, 5.0, 0.0, 0.0, 0.0, 0.0], // p(u) = 10 + 5u
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.0; 4],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    assert!((pkt.eval_position(0.0)[0] - 10.0).abs() < 1e-5);
    assert!((pkt.eval_position(1.0)[0] - 15.0).abs() < 1e-5);
    assert!((pkt.eval_position(0.5)[0] - 12.5).abs() < 1e-5);
}

#[test]
fn eval_position_y_and_z_independent() {
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0; 6],
        poly_y: [5.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        poly_z: [0.0, 0.2, 0.0, 0.0, 0.0, 0.0], // z(u) = 0.2*u
        area_poly: [0.0; 4],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    let p1 = pkt.eval_position(1.0);
    assert!((p1[0] - 0.0).abs() < 1e-5);
    assert!((p1[1] - 5.0).abs() < 1e-5);
    assert!((p1[2] - 0.2).abs() < 1e-5);
}

// ---------------------------------------------------------------------------
// eval_area
// ---------------------------------------------------------------------------

#[test]
fn eval_area_constant() {
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0; 6],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.5, 0.0, 0.0, 0.0],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    assert!((pkt.eval_area(0.0) - 0.5).abs() < 1e-5);
    assert!((pkt.eval_area(1.0) - 0.5).abs() < 1e-5);
    assert!((pkt.eval_area(0.5) - 0.5).abs() < 1e-5);
}

#[test]
fn eval_area_linear() {
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0; 6],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.2, 0.3, 0.0, 0.0], // A(u) = 0.2 + 0.3*u
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    assert!((pkt.eval_area(0.0) - 0.2).abs() < 1e-5);
    assert!((pkt.eval_area(1.0) - 0.5).abs() < 1e-5);
    assert!((pkt.eval_area(0.5) - 0.35).abs() < 1e-5);
}

// ---------------------------------------------------------------------------
// Derivatives 1..4 for power basis
// ---------------------------------------------------------------------------

#[test]
fn derivative1_linear_poly_is_constant() {
    // p(u) = 10 + 5u => p'(u) = 5
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [10.0, 5.0, 0.0, 0.0, 0.0, 0.0],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.0; 4],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    let d = pkt.eval_derivative1(0.0);
    assert!((d[0] - 5.0).abs() < 1e-5);
    let d2 = pkt.eval_derivative1(1.0);
    assert!((d2[0] - 5.0).abs() < 1e-5);
}

#[test]
fn derivative2_quad_poly() {
    // p(u) = 0 + 0*u + 2*u^2 => p''(u) = 4
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0, 0.0, 2.0, 0.0, 0.0, 0.0],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.0; 4],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    let d = pkt.eval_derivative2(0.0);
    assert!((d[0] - 4.0).abs() < 1e-5);
    let d2 = pkt.eval_derivative2(1.0);
    assert!((d2[0] - 4.0).abs() < 1e-5);
}

#[test]
fn derivative3_cubic_poly() {
    // p(u) = u^3 => p'''(u) = 6
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.0; 4],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    let d = pkt.eval_derivative3(0.0);
    assert!((d[0] - 6.0).abs() < 1e-5);
    let d2 = pkt.eval_derivative3(1.0);
    assert!((d2[0] - 6.0).abs() < 1e-5);
}

#[test]
fn derivative4_quartic_poly() {
    // p(u) = u^4 => p''''(u) = 4! = 24 (constant; horner6_d4 = 120*c5*u + 24*c4)
    let pkt = VectraIrQuinticSplinePacket {
        poly_x: [0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        poly_y: [0.0; 6],
        poly_z: [0.0; 6],
        area_poly: [0.0; 4],
        duration_ticks: 100,
        target_extruder_mm: 0.0,
        target_hotend_temp_c: 0.0,
        part_fan_pwm: 0,
        reserved_pad: 0,
        feedforward_flags: FeedforwardEventFlags::NONE,
        crc32c: 0,
    };
    assert!((pkt.eval_derivative4(0.0)[0] - 24.0).abs() < 1e-5);
    assert!((pkt.eval_derivative4(0.5)[0] - 24.0).abs() < 1e-5);
    assert!((pkt.eval_derivative4(1.0)[0] - 24.0).abs() < 1e-5);
}

// ---------------------------------------------------------------------------
// from_bead_chord_continuous — C^4 junction matching
// ---------------------------------------------------------------------------

#[test]
fn from_bead_chord_continuous_zero_velocity_accel_straight_line() {
    let spec = BeadChordSpec {
        p0: [0.0, 0.0, 0.0],
        p1: [10.0, 0.0, 0.0],
        v0: [0.0; 3],
        v1: [0.0; 3],
        a0: [0.0; 3],
        a1: [0.0; 3],
        duration_ticks: 1000,
        area_0: 0.084,
        area_1: 0.084,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
    };
    let pkt = VectraIrQuinticSplinePacket::from_bead_chord_continuous(spec);
    assert!(pkt.verify());
    // straight line with zero velocity/accel: coefficients collapse
    assert!((pkt.eval_position(0.0)[0] - 0.0).abs() < 1e-4);
    assert!((pkt.eval_position(1.0)[0] - 10.0).abs() < 1e-4);
    assert!((pkt.eval_position(0.5)[0] - 5.0).abs() < 1e-4);
}

#[test]
fn from_bead_chord_continuous_area_poly_linear() {
    let spec = BeadChordSpec {
        p0: [0.0, 0.0, 0.0],
        p1: [10.0, 0.0, 0.0],
        v0: [0.0; 3],
        v1: [0.0; 3],
        a0: [0.0; 3],
        a1: [0.0; 3],
        duration_ticks: 1000,
        area_0: 0.084,
        area_1: 0.168,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
    };
    let pkt = VectraIrQuinticSplinePacket::from_bead_chord_continuous(spec);
    assert!((pkt.eval_area(0.0) - 0.084).abs() < 1e-5);
    assert!((pkt.eval_area(1.0) - 0.168).abs() < 1e-5);
    assert!((pkt.area_poly[1] - 0.084).abs() < 1e-5);
}

#[test]
fn from_bead_chord_continuous_preserves_fields() {
    let spec = BeadChordSpec {
        p0: [0.0; 3],
        p1: [1.0; 3],
        v0: [0.0; 3],
        v1: [0.0; 3],
        a0: [0.0; 3],
        a1: [0.0; 3],
        duration_ticks: 500,
        area_0: 0.1,
        area_1: 0.2,
        target_extruder_mm: 2.5,
        target_hotend_temp_c: 220.0,
        part_fan_pwm: 100,
        reserved_pad: 6,
        feedforward_flags: FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN,
    };
    let pkt = VectraIrQuinticSplinePacket::from_bead_chord_continuous(spec);
    assert_eq!(pkt.duration_ticks, 500);
    assert_eq!(pkt.target_extruder_mm, 2.5);
    assert_eq!(pkt.target_hotend_temp_c, 220.0);
    assert_eq!(pkt.part_fan_pwm, 100);
    assert_eq!(pkt.reserved_pad, 6);
    assert!(pkt
        .feedforward_flags
        .contains(FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN));
}

// ---------------------------------------------------------------------------
// FeedforwardEventFlags
// ---------------------------------------------------------------------------

#[test]
fn flags_none_and_each_variant() {
    assert_eq!(FeedforwardEventFlags::NONE.0, 0);
    assert_eq!(FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN.0, 1 << 0);
    assert_eq!(FeedforwardEventFlags::PRE_HEAT_VOLUMETRIC_SPIKE.0, 1 << 1);
    assert_eq!(FeedforwardEventFlags::GUILLOTINE_SHEAR_WIPE.0, 1 << 2);
    assert_eq!(FeedforwardEventFlags::BRICK_STACKED_PERIMETER.0, 1 << 3);
    assert_eq!(FeedforwardEventFlags::AERO_WINDBREAK_FIN.0, 1 << 4);
}

#[test]
fn flags_contains() {
    let a = FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN
        .union(FeedforwardEventFlags::PRE_HEAT_VOLUMETRIC_SPIKE);
    assert!(a.contains(FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN));
    assert!(a.contains(FeedforwardEventFlags::PRE_HEAT_VOLUMETRIC_SPIKE));
    assert!(!a.contains(FeedforwardEventFlags::GUILLOTINE_SHEAR_WIPE));
    assert!(
        !FeedforwardEventFlags::NONE.contains(FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN)
    );
}

#[test]
fn flags_union() {
    let a = FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN;
    let b = FeedforwardEventFlags::BRICK_STACKED_PERIMETER;
    let u = a.union(b);
    assert_eq!(u.0, (1 << 0) | (1 << 3));
    assert_eq!(u.union(a), u);
}

// ---------------------------------------------------------------------------
// SplitMcuHomingInterruptFrame
// ---------------------------------------------------------------------------

#[test]
fn homing_frame_new_each_switch_id() {
    let x = SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15);
    assert_eq!(x.sync0, 0xFF);
    assert_eq!(x.sync1, 0xEE);
    assert_eq!(x.switch_id, 0x01);
    let y = SplitMcuHomingInterruptFrame::new(HomingSwitchId::YAxisPb11);
    assert_eq!(y.switch_id, 0x02);
    let both = SplitMcuHomingInterruptFrame::new(HomingSwitchId::BothXY);
    assert_eq!(both.switch_id, 0x03);
}

#[test]
fn homing_frame_to_bytes_from_bytes_roundtrip() {
    let frame = SplitMcuHomingInterruptFrame::new(HomingSwitchId::BothXY);
    let bytes = frame.to_bytes();
    assert_eq!(bytes.len(), 4);
    assert_eq!(bytes, [0xFF, 0xEE, 0x03, frame.crc8]);
    let switch = SplitMcuHomingInterruptFrame::from_bytes(bytes).expect("roundtrip");
    assert_eq!(switch, HomingSwitchId::BothXY);
}

#[test]
fn homing_frame_from_bytes_bad_sync_returns_none() {
    let frame = SplitMcuHomingInterruptFrame::new(HomingSwitchId::XAxisPa15);
    let mut bytes = frame.to_bytes();
    bytes[0] = 0x00;
    assert!(SplitMcuHomingInterruptFrame::from_bytes(bytes).is_none());
}

#[test]
fn homing_frame_from_bytes_bad_crc_returns_none() {
    let frame = SplitMcuHomingInterruptFrame::new(HomingSwitchId::YAxisPb11);
    let mut bytes = frame.to_bytes();
    bytes[3] ^= 0xFF;
    assert!(SplitMcuHomingInterruptFrame::from_bytes(bytes).is_none());
}

#[test]
fn homing_frame_from_bytes_unknown_switch_returns_none() {
    // sync ok, crc ok, but switch_id not in enum
    let mut bytes = [0xFF, 0xEE, 0x07, 0x00];
    // recompute crc for bytes[0..3]
    let crc = vectra_core::math::crc8_tmc2209(&bytes[..3]);
    bytes[3] = crc;
    assert!(SplitMcuHomingInterruptFrame::from_bytes(bytes).is_none());
}

// ---------------------------------------------------------------------------
// VECTRA_IR_MAGIC
// ---------------------------------------------------------------------------

#[test]
fn vectra_ir_magic_const() {
    assert_eq!(VECTRA_IR_MAGIC, *b"VCIR");
}

#[test]
fn contract_adjacent_chords_satisfy_c0_and_c1_continuity() {
    let p1 = VectraIrQuinticSplinePacket::from_bead_chord_continuous(BeadChordSpec {
        p0: [0.0, 0.0, 0.2],
        p1: [10.0, 5.0, 0.2],
        v0: [0.0, 0.0, 0.0],
        v1: [1.0, 0.5, 0.0],
        a0: [0.0, 0.0, 0.0],
        a1: [0.0, 0.0, 0.0],
        duration_ticks: 1000,
        area_0: 0.084,
        area_1: 0.084,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
    });
    let p2 = VectraIrQuinticSplinePacket::from_bead_chord_continuous(BeadChordSpec {
        p0: [10.0, 5.0, 0.2],
        p1: [20.0, 10.0, 0.2],
        v0: [1.0, 0.5, 0.0],
        v1: [0.0, 0.0, 0.0],
        a0: [0.0, 0.0, 0.0],
        a1: [0.0, 0.0, 0.0],
        duration_ticks: 1000,
        area_0: 0.084,
        area_1: 0.084,
        target_extruder_mm: 1.0,
        target_hotend_temp_c: 215.0,
        part_fan_pwm: 200,
        reserved_pad: 1,
        feedforward_flags: FeedforwardEventFlags::NONE,
    });
    let end1 = p1.eval_position(1.0);
    let start2 = p2.eval_position(0.0);
    for axis in 0..3 {
        assert!(f32_approx(end1[axis], start2[axis], 1e-4));
    }
    let d1_end = p1.eval_derivative1(1.0);
    let d1_start = p2.eval_derivative1(0.0);
    for axis in 0..3 {
        assert!(f32_approx(d1_end[axis], d1_start[axis], 1e-3));
    }
}
