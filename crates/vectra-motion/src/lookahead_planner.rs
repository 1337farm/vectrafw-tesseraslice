//! Multi-Block Lookahead Motion Planner & Helical Arc Subdivider.
//!
//! Replaces simple stop-at-corner moves with continuous centripetal virtual-fillet
//! junction transitions and bidirectional trapezoidal velocity profile smoothing,
//! synthesizing $C^4$-continuous `VectraIrQuinticSplinePacket`s directly for Core 1.

extern crate alloc;

use alloc::vec::Vec;
use vectra_core::math::{
    abs_f32, acos_f32, ceil_f32, cos_f32, hypot_f32, round_f32, sin_f32, sqrt_f32, TAU,
};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

/// Maximum block capacity for the fixed-size lookahead ring buffer.
pub const LOOKAHEAD_CAPACITY: usize = 64;

/// Default junction deviation in millimeters (AD5M tuned value).
pub const DEFAULT_JUNCTION_DEVIATION_MM: f32 = 0.02;

/// Default chordal tolerance for helical arc decomposition in millimeters.
pub const DEFAULT_CHORDAL_TOLERANCE_MM: f32 = 0.01;

/// Discrete linear motion block inside the lookahead queue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlannerBlock {
    /// 3D start position [X, Y, Z] in mm.
    pub start_pos: [f32; 3],
    /// 3D end position [X, Y, Z] in mm.
    pub end_pos: [f32; 3],
    /// Extrusion length delta in mm.
    pub delta_e: f32,
    /// Commanded nominal feedrate in mm/s.
    pub nominal_feedrate_mms: f32,
    /// Maximum allowed axis/junction acceleration in mm/s^2.
    pub max_acceleration_mms2: f32,
    /// 3D Euclidean distance in mm.
    pub distance_mm: f32,
    /// Unit direction vector [ux, uy, uz].
    pub unit_direction: [f32; 3],
    /// Planned entry speed in mm/s.
    pub entry_speed_mms: f32,
    /// Maximum allowable entry speed constrained by preceding junction fillet.
    pub max_entry_speed_mms: f32,
    /// Planned exit speed in mm/s.
    pub exit_speed_mms: f32,
    /// Hotend target temperature in Celsius.
    pub target_hotend_temp_c: f32,
    /// Part cooling fan PWM duty (0..=255).
    pub part_fan_pwm: u8,
    /// Non-causal feedforward event flags.
    pub feedforward_flags: FeedforwardEventFlags,
}

impl PlannerBlock {
    pub fn new(
        start_pos: [f32; 3],
        end_pos: [f32; 3],
        delta_e: f32,
        nominal_feedrate_mms: f32,
        max_acceleration_mms2: f32,
    ) -> Self {
        let dx = end_pos[0] - start_pos[0];
        let dy = end_pos[1] - start_pos[1];
        let dz = end_pos[2] - start_pos[2];
        let dist = sqrt_f32(dx * dx + dy * dy + dz * dz);
        let unit_direction = if dist > 1e-6 {
            [dx / dist, dy / dist, dz / dist]
        } else {
            [0.0, 0.0, 0.0]
        };

        Self {
            start_pos,
            end_pos,
            delta_e,
            nominal_feedrate_mms,
            max_acceleration_mms2,
            distance_mm: dist,
            unit_direction,
            entry_speed_mms: 0.0,
            max_entry_speed_mms: nominal_feedrate_mms,
            exit_speed_mms: 0.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
        }
    }
}

/// Solves maximum allowable junction velocity between two blocks using the centripetal
/// virtual-fillet junction deviation metric:
/// $$\cos\theta = -\mathbf{u}_{\text{prev}} \cdot \mathbf{u}_{\text{curr}}$$
/// $$R = \frac{\delta \cdot \sin(\theta/2)}{1 - \sin(\theta/2)}, \quad v = \sqrt{a R}$$
pub fn compute_junction_speed(
    prev: &PlannerBlock,
    curr: &PlannerBlock,
    junction_deviation_mm: f32,
) -> f32 {
    let u_prev = prev.unit_direction;
    let u_curr = curr.unit_direction;
    let dot = u_prev[0] * u_curr[0] + u_prev[1] * u_curr[1] + u_prev[2] * u_curr[2];
    let cos_theta = -dot;
    let v_limit = prev.nominal_feedrate_mms.min(curr.nominal_feedrate_mms);

    if cos_theta > 0.99999 {
        // Complete 180-degree reversal: must come to complete stop
        0.0
    } else if cos_theta < -0.99999 {
        // Collinear straight line: maintain full speed
        v_limit
    } else {
        let half_sin = sqrt_f32((1.0 - cos_theta) * 0.5);
        if half_sin >= 0.99999 {
            v_limit
        } else {
            let r = junction_deviation_mm * half_sin / (1.0 - half_sin);
            let accel = prev.max_acceleration_mms2.min(curr.max_acceleration_mms2);
            let v_centripetal = sqrt_f32(accel * r);
            v_centripetal.min(v_limit)
        }
    }
}

/// Multi-block lookahead motion planner maintaining a 64-block lookahead window.
pub struct LookaheadMotionPlanner {
    pub blocks: [Option<PlannerBlock>; LOOKAHEAD_CAPACITY],
    pub count: usize,
    pub junction_deviation_mm: f32,
}

impl LookaheadMotionPlanner {
    pub fn new(junction_deviation_mm: f32) -> Self {
        Self {
            blocks: [None; LOOKAHEAD_CAPACITY],
            count: 0,
            junction_deviation_mm,
        }
    }

    pub fn with_default_deviation() -> Self {
        Self::new(DEFAULT_JUNCTION_DEVIATION_MM)
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn is_full(&self) -> bool {
        self.count >= LOOKAHEAD_CAPACITY
    }

    pub fn clear(&mut self) {
        self.blocks = [None; LOOKAHEAD_CAPACITY];
        self.count = 0;
    }

    /// Pushes a new `PlannerBlock` into the lookahead queue, computes junction speed
    /// against the preceding block, and recalculates trapezoidal profiles.
    pub fn push_block(&mut self, mut block: PlannerBlock) -> Result<(), ()> {
        if self.is_full() {
            return Err(());
        }

        if self.count > 0 {
            if let Some(prev) = &self.blocks[self.count - 1] {
                let v_junc = compute_junction_speed(prev, &block, self.junction_deviation_mm);
                block.max_entry_speed_mms = v_junc;
            }
        } else {
            block.max_entry_speed_mms = 0.0; // Starting from rest
        }

        self.blocks[self.count] = Some(block);
        self.count += 1;
        self.recalculate_trapezoids();
        Ok(())
    }

    /// Pops the oldest completed block from the head of the queue.
    pub fn pop_block(&mut self) -> Option<PlannerBlock> {
        if self.count == 0 {
            return None;
        }

        let first = self.blocks[0].take();
        for i in 1..self.count {
            self.blocks[i - 1] = self.blocks[i].take();
        }
        self.count -= 1;
        first
    }

    /// Runs bidirectional backward and forward passes to enforce acceleration and velocity limits:
    /// - Backward pass: $v_{\text{entry}, i} \le \sqrt{v_{\text{exit}, i}^2 + 2 a_i L_i}$
    /// - Forward pass: $v_{\text{exit}, i} \le \sqrt{v_{\text{entry}, i}^2 + 2 a_i L_i}$
    pub fn recalculate_trapezoids(&mut self) {
        let n = self.count;
        if n == 0 {
            return;
        }

        // 1. Initialize entry/exit speeds
        for i in 0..n {
            if let Some(b) = &mut self.blocks[i] {
                b.entry_speed_mms = b.max_entry_speed_mms.min(b.nominal_feedrate_mms);
                b.exit_speed_mms = b.nominal_feedrate_mms;
            }
        }

        // Tail block must stop at end of lookahead horizon
        if let Some(last) = &mut self.blocks[n - 1] {
            last.exit_speed_mms = 0.0;
        }

        // 2. Backward Pass
        for i in (0..n).rev() {
            let (v_exit, a, d) = if let Some(b) = &self.blocks[i] {
                (b.exit_speed_mms, b.max_acceleration_mms2, b.distance_mm)
            } else {
                continue;
            };

            let v_max_entry = sqrt_f32(v_exit * v_exit + 2.0 * a * d);
            if let Some(b) = &mut self.blocks[i] {
                b.entry_speed_mms = b.entry_speed_mms.min(v_max_entry);
            }

            if i > 0 {
                let current_entry = self.blocks[i].as_ref().unwrap().entry_speed_mms;
                if let Some(prev) = &mut self.blocks[i - 1] {
                    prev.exit_speed_mms = prev.exit_speed_mms.min(current_entry);
                }
            }
        }

        // 3. Forward Pass
        for i in 0..n {
            if i > 0 {
                let prev_exit = self.blocks[i - 1].as_ref().unwrap().exit_speed_mms;
                if let Some(b) = &mut self.blocks[i] {
                    b.entry_speed_mms = b.entry_speed_mms.min(prev_exit);
                }
            }

            let (v_entry, a, d) = if let Some(b) = &self.blocks[i] {
                (b.entry_speed_mms, b.max_acceleration_mms2, b.distance_mm)
            } else {
                continue;
            };

            let v_max_exit = sqrt_f32(v_entry * v_entry + 2.0 * a * d);
            if let Some(b) = &mut self.blocks[i] {
                b.exit_speed_mms = b.exit_speed_mms.min(v_max_exit);
            }
        }
    }

    /// Compiles a planned `PlannerBlock` into a 3-phase sequence of acceleration, cruise,
    /// and deceleration `VectraIrQuinticSplinePacket`s with continuous boundary conditions
    /// and sealed CRC-32C integrity checksums.
    pub fn compile_block_to_quintic_packets(
        &self,
        block: &PlannerBlock,
        start_e_mm: f32,
        next_id: &mut u32,
    ) -> [VectraIrQuinticSplinePacket; 3] {
        let v0 = block.entry_speed_mms;
        let v1 = block.exit_speed_mms;
        let v_nom = block.nominal_feedrate_mms;
        let a = block.max_acceleration_mms2;
        let dist = block.distance_mm;

        if dist <= 1e-6 {
            // Null displacement block
            let mut p = VectraIrQuinticSplinePacket {
                poly_x: [block.start_pos[0], 0.0, 0.0, 0.0, 0.0, 0.0],
                poly_y: [block.start_pos[1], 0.0, 0.0, 0.0, 0.0, 0.0],
                poly_z: [block.start_pos[2], 0.0, 0.0, 0.0, 0.0, 0.0],
                area_poly: [0.08, 0.0, 0.0, 0.0],
                duration_ticks: 1,
                target_extruder_mm: start_e_mm + block.delta_e,
                target_hotend_temp_c: block.target_hotend_temp_c,
                part_fan_pwm: block.part_fan_pwm,
                reserved_pad: 0,
                feedforward_flags: block.feedforward_flags,
                crc32c: 0,
            };
            p.seal();
            *next_id += 1;
            return [p, p, p];
        }

        // Solve trapezoidal / triangular profile
        let l_acc_req = if v_nom > v0 {
            (v_nom * v_nom - v0 * v0) / (2.0 * a)
        } else {
            0.0
        };
        let l_dec_req = if v_nom > v1 {
            (v_nom * v_nom - v1 * v1) / (2.0 * a)
        } else {
            0.0
        };

        let (v_cruise, l_acc, l_cruise, l_dec) = if l_acc_req + l_dec_req > dist {
            // Triangular profile
            let v_peak = sqrt_f32(((2.0 * a * dist + v0 * v0 + v1 * v1) * 0.5).max(0.0));
            let la = if v_peak > v0 { (v_peak * v_peak - v0 * v0) / (2.0 * a) } else { 0.0 };
            let ld = if v_peak > v1 { (v_peak * v_peak - v1 * v1) / (2.0 * a) } else { 0.0 };
            let lc = (dist - la - ld).max(0.0);
            (v_peak, la, lc, ld)
        } else {
            // Full trapezoidal profile
            let lc = (dist - l_acc_req - l_dec_req).max(0.0);
            (v_nom, l_acc_req, lc, l_dec_req)
        };

        // Durations at 4000 Hz
        let t_acc = if l_acc > 1e-6 && (v0 + v_cruise) > 1e-6 {
            2.0 * l_acc / (v0 + v_cruise)
        } else {
            0.00025
        };
        let n_acc = round_f32(t_acc * 4000.0).max(1.0) as u32;

        let t_cruise = if l_cruise > 1e-6 && v_cruise > 1e-6 {
            l_cruise / v_cruise
        } else {
            0.00025
        };
        let n_cruise = round_f32(t_cruise * 4000.0).max(1.0) as u32;

        let t_dec = if l_dec > 1e-6 && (v_cruise + v1) > 1e-6 {
            2.0 * l_dec / (v_cruise + v1)
        } else {
            0.00025
        };
        let n_dec = round_f32(t_dec * 4000.0).max(1.0) as u32;

        let u_dir = block.unit_direction;

        // Phase 0: Acceleration
        let p0_start = block.start_pos;
        let p0_end = [
            p0_start[0] + l_acc * u_dir[0],
            p0_start[0] + l_acc * u_dir[1],
            p0_start[2] + l_acc * u_dir[2],
        ];
        let e0_end = start_e_mm + block.delta_e * (l_acc / dist);
        let pkt_acc = Self::create_quintic_phase(
            p0_start,
            p0_end,
            v0,
            v_cruise,
            l_acc,
            n_acc,
            e0_end,
            block,
        );
        *next_id += 1;

        // Phase 1: Cruise
        let p1_start = p0_end;
        let p1_end = [
            p1_start[0] + l_cruise * u_dir[0],
            p1_start[1] + l_cruise * u_dir[1],
            p1_start[2] + l_cruise * u_dir[2],
        ];
        let e1_end = e0_end + block.delta_e * (l_cruise / dist);
        let pkt_cruise = Self::create_quintic_phase(
            p1_start,
            p1_end,
            v_cruise,
            v_cruise,
            l_cruise,
            n_cruise,
            e1_end,
            block,
        );
        *next_id += 1;

        // Phase 2: Deceleration
        let p2_start = p1_end;
        let p2_end = block.end_pos;
        let e2_end = start_e_mm + block.delta_e;
        let pkt_dec = Self::create_quintic_phase(
            p2_start,
            p2_end,
            v_cruise,
            v1,
            l_dec,
            n_dec,
            e2_end,
            block,
        );
        *next_id += 1;

        [pkt_acc, pkt_cruise, pkt_dec]
    }

    #[inline]
    fn create_quintic_phase(
        p_start: [f32; 3],
        p_end: [f32; 3],
        v_start: f32,
        v_end: f32,
        l_phase: f32,
        ticks: u32,
        target_e: f32,
        block: &PlannerBlock,
    ) -> VectraIrQuinticSplinePacket {
        let t_sec = ticks as f32 * 0.00025;
        let (c1_norm, c3_norm, c4_norm, c5_norm) = if l_phase > 1e-6 {
            let v0_prime = v_start * t_sec / l_phase;
            let v1_prime = v_end * t_sec / l_phase;
            (
                v0_prime,
                10.0 - 6.0 * v0_prime - 4.0 * v1_prime,
                -15.0 + 8.0 * v0_prime + 7.0 * v1_prime,
                6.0 - 3.0 * v0_prime - 3.0 * v1_prime,
            )
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };

        let dx = p_end[0] - p_start[0];
        let dy = p_end[1] - p_start[1];
        let dz = p_end[2] - p_start[2];

        let poly_x = [
            p_start[0],
            c1_norm * dx,
            0.0,
            c3_norm * dx,
            c4_norm * dx,
            c5_norm * dx,
        ];
        let poly_y = [
            p_start[1],
            c1_norm * dy,
            0.0,
            c3_norm * dy,
            c4_norm * dy,
            c5_norm * dy,
        ];
        let poly_z = [
            p_start[2],
            c1_norm * dz,
            0.0,
            c3_norm * dz,
            c4_norm * dz,
            c5_norm * dz,
        ];

        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x,
            poly_y,
            poly_z,
            area_poly: [0.08, 0.0, 0.0, 0.0],
            duration_ticks: ticks,
            target_extruder_mm: target_e,
            target_hotend_temp_c: block.target_hotend_temp_c,
            part_fan_pwm: block.part_fan_pwm,
            reserved_pad: 0,
            feedforward_flags: block.feedforward_flags,
            crc32c: 0,
        };
        pkt.seal();
        pkt
    }
}

/// Decomposes a clockwise (`G2`) or counter-clockwise (`G3`) XY circular or helical arc
/// into linear `PlannerBlock` segments within chordal tolerance $\delta \le 0.01\text{ mm}$.
pub fn subdivide_helical_arc_g2_g3(
    start_pos: [f32; 3],
    end_pos: [f32; 3],
    offset_ij: [f32; 2],
    clockwise: bool,
    nominal_feedrate_mms: f32,
    max_accel_mms2: f32,
    delta_e: f32,
    chordal_tolerance_mm: f32,
) -> Vec<PlannerBlock> {
    let r = hypot_f32(offset_ij[0], offset_ij[1]);
    if r < 1e-4 {
        // Degenerate arc: fallback to single linear block
        return alloc::vec![PlannerBlock::new(
            start_pos,
            end_pos,
            delta_e,
            nominal_feedrate_mms,
            max_accel_mms2,
        )];
    }

    let center_x = start_pos[0] + offset_ij[0];
    let center_y = start_pos[1] + offset_ij[1];

    use vectra_core::math::atan2_f32;
    let theta_start = atan2_f32(-offset_ij[1], -offset_ij[0]);
    let theta_end = atan2_f32(end_pos[1] - center_y, end_pos[0] - center_x);

    let mut d_theta = theta_end - theta_start;
    if clockwise {
        if d_theta >= 0.0 {
            d_theta -= TAU;
        }
    } else {
        if d_theta <= 0.0 {
            d_theta += TAU;
        }
    }
    let abs_d_theta = abs_f32(d_theta);

    // Chordal step: h = R * (1 - cos(d_phi / 2)) <= tolerance
    let tol = chordal_tolerance_mm.max(1e-4);
    let d_phi_max = if r > tol {
        let cos_half = (1.0 - tol / r).clamp(-1.0, 1.0);
        2.0 * acos_f32(cos_half)
    } else {
        0.1
    };

    let segments_f = ceil_f32(abs_d_theta / d_phi_max.max(1e-3));
    let num_segments = (segments_f as usize).clamp(1, 512);

    let mut blocks = Vec::with_capacity(num_segments);
    let d_e_per_seg = delta_e / (num_segments as f32);

    for k in 0..num_segments {
        let u_a = k as f32 / num_segments as f32;
        let u_b = (k + 1) as f32 / num_segments as f32;

        let th_a = theta_start + u_a * d_theta;
        let th_b = theta_start + u_b * d_theta;

        let p_a = [
            center_x + r * cos_f32(th_a),
            center_y + r * sin_f32(th_a),
            start_pos[2] + u_a * (end_pos[2] - start_pos[2]),
        ];

        let p_b = if k == num_segments - 1 {
            end_pos
        } else {
            [
                center_x + r * cos_f32(th_b),
                center_y + r * sin_f32(th_b),
                start_pos[2] + u_b * (end_pos[2] - start_pos[2]),
            ]
        };

        blocks.push(PlannerBlock::new(
            p_a,
            p_b,
            d_e_per_seg,
            nominal_feedrate_mms,
            max_accel_mms2,
        ));
    }

    blocks
}
