//! Multi-Block Lookahead Motion Planner & Helical Arc Subdivider.
//!
//! Replaces simple stop-at-corner moves with continuous centripetal virtual-fillet
//! junction transitions and bidirectional trapezoidal velocity profile smoothing,
//! synthesizing $C^4$-continuous `VectraIrQuinticSplinePacket`s directly for Core 1.

extern crate alloc;

use crate::spline_evaluator::QuinticSplineState;
use alloc::vec::Vec;
use vectra_core::math::{
    abs_f32, abs_f64, acos_f32, ceil_f32, cos_f32, hypot_f32, round_f32, sin_f32, sqrt_f32, TAU,
};
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

/// Failure mode when a block cannot be admitted to the lookahead queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlannerError {
    /// The lookahead ring buffer is full; the caller must pop a block first.
    QueueFull,
}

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
    pub fn push_block(&mut self, mut block: PlannerBlock) -> Result<(), PlannerError> {
        if self.is_full() {
            return Err(PlannerError::QueueFull);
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
                if let Some(current_entry) = self.blocks[i].as_ref().map(|b| b.entry_speed_mms) {
                    if let Some(prev) = &mut self.blocks[i - 1] {
                        prev.exit_speed_mms = prev.exit_speed_mms.min(current_entry);
                    }
                }
            }
        }

        // 3. Forward Pass
        for i in 0..n {
            if i > 0 {
                if let Some(prev_exit) = self.blocks[i - 1].as_ref().map(|p| p.exit_speed_mms) {
                    if let Some(b) = &mut self.blocks[i] {
                        b.entry_speed_mms = b.entry_speed_mms.min(prev_exit);
                    }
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
        let a = block.max_acceleration_mms2.max(1e-6);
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
            let la = if v_peak > v0 {
                (v_peak * v_peak - v0 * v0) / (2.0 * a)
            } else {
                0.0
            };
            let ld = if v_peak > v1 {
                (v_peak * v_peak - v1 * v1) / (2.0 * a)
            } else {
                0.0
            };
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
            p0_start[1] + l_acc * u_dir[1],
            p0_start[2] + l_acc * u_dir[2],
        ];
        let e0_end = start_e_mm + block.delta_e * (l_acc / dist);
        let pkt_acc = Self::create_quintic_phase(
            QuinticPhaseSpec {
                p_start: p0_start,
                p_end: p0_end,
                v_start: v0,
                v_end: v_cruise,
                l_phase: l_acc,
                ticks: n_acc,
                target_e: e0_end,
            },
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
            QuinticPhaseSpec {
                p_start: p1_start,
                p_end: p1_end,
                v_start: v_cruise,
                v_end: v_cruise,
                l_phase: l_cruise,
                ticks: n_cruise,
                target_e: e1_end,
            },
            block,
        );
        *next_id += 1;

        // Phase 2: Deceleration
        let p2_start = p1_end;
        let p2_end = block.end_pos;
        let e2_end = start_e_mm + block.delta_e;
        let pkt_dec = Self::create_quintic_phase(
            QuinticPhaseSpec {
                p_start: p2_start,
                p_end: p2_end,
                v_start: v_cruise,
                v_end: v1,
                l_phase: l_dec,
                ticks: n_dec,
                target_e: e2_end,
            },
            block,
        );
        *next_id += 1;

        [pkt_acc, pkt_cruise, pkt_dec]
    }

    #[inline]
    fn create_quintic_phase(
        phase: QuinticPhaseSpec,
        block: &PlannerBlock,
    ) -> VectraIrQuinticSplinePacket {
        let QuinticPhaseSpec {
            p_start,
            p_end,
            v_start,
            v_end,
            l_phase,
            ticks,
            target_e,
        } = phase;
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

/// Geometry of one constant-velocity phase (accel, cruise or decel) of a block.
#[derive(Clone, Copy, Debug)]
pub struct QuinticPhaseSpec {
    pub p_start: [f32; 3],
    pub p_end: [f32; 3],
    pub v_start: f32,
    pub v_end: f32,
    pub l_phase: f32,
    pub ticks: u32,
    pub target_e: f32,
}

/// Configuration of one G2/G3 helical arc to subdivide into linear blocks.
#[derive(Clone, Copy, Debug)]
pub struct ArcSpec {
    pub start_pos: [f32; 3],
    pub end_pos: [f32; 3],
    pub offset_ij: [f32; 2],
    pub clockwise: bool,
    pub nominal_feedrate_mms: f32,
    pub max_accel_mms2: f32,
    pub delta_e: f32,
    pub chordal_tolerance_mm: f32,
}

/// Decomposes a clockwise (`G2`) or counter-clockwise (`G3`) XY circular or helical arc
/// into linear `PlannerBlock` segments within chordal tolerance $\delta \le 0.01\text{ mm}$.
pub fn subdivide_helical_arc_g2_g3(arc: ArcSpec) -> Vec<PlannerBlock> {
    let ArcSpec {
        start_pos,
        end_pos,
        offset_ij,
        clockwise,
        nominal_feedrate_mms,
        max_accel_mms2,
        delta_e,
        chordal_tolerance_mm,
    } = arc;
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

// ============================================================================
// Pillar 1: Pentadiagonal C^4-Continuous Quintic B-Spline Waypoint Interpolator
// (RESEARCH_SPEC.md Section 1.1)
// ============================================================================

/// Monomial coefficient representation of a 3D quintic spline segment $\mathbf{P}(u) = \sum_{i=0}^5 \mathbf{c}_i u^i$ on $u \in [0, 1]$.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuinticSplineSegment {
    pub x_c: [f32; 6],
    pub y_c: [f32; 6],
    pub z_c: [f32; 6],
}

impl QuinticSplineSegment {
    pub const fn new(x_c: [f32; 6], y_c: [f32; 6], z_c: [f32; 6]) -> Self {
        Self { x_c, y_c, z_c }
    }

    #[inline(always)]
    pub fn c_x(&self) -> &[f32; 6] {
        &self.x_c
    }

    #[inline(always)]
    pub fn c_y(&self) -> &[f32; 6] {
        &self.y_c
    }

    #[inline(always)]
    pub fn c_z(&self) -> &[f32; 6] {
        &self.z_c
    }

    /// Evaluates 3D spatial position $\mathbf{P}(u) = \sum_{i=0}^5 \mathbf{c}_i u^i$ at local parameter $u \in [0, 1]$.
    #[inline(always)]
    pub fn eval_pos(&self, u: f32) -> [f32; 3] {
        let mut p = [self.x_c[5], self.y_c[5], self.z_c[5]];
        for i in (0..5).rev() {
            p[0] = p[0] * u + self.x_c[i];
            p[1] = p[1] * u + self.y_c[i];
            p[2] = p[2] * u + self.z_c[i];
        }
        p
    }

    /// Evaluates 1st parametric derivative $\mathbf{P}'(u) = \sum_{i=1}^5 i \mathbf{c}_i u^{i-1}$.
    #[inline(always)]
    pub fn eval_vel(&self, u: f32) -> [f32; 3] {
        let mut v = [5.0 * self.x_c[5], 5.0 * self.y_c[5], 5.0 * self.z_c[5]];
        for i in (1..5).rev() {
            let factor = i as f32;
            v[0] = v[0] * u + factor * self.x_c[i];
            v[1] = v[1] * u + factor * self.y_c[i];
            v[2] = v[2] * u + factor * self.z_c[i];
        }
        v
    }

    /// Evaluates 2nd parametric derivative $\mathbf{P}''(u) = \sum_{i=2}^5 i(i-1) \mathbf{c}_i u^{i-2}$.
    #[inline(always)]
    pub fn eval_acc(&self, u: f32) -> [f32; 3] {
        let mut a = [20.0 * self.x_c[5], 20.0 * self.y_c[5], 20.0 * self.z_c[5]];
        for i in (2..5).rev() {
            let factor = (i * (i - 1)) as f32;
            a[0] = a[0] * u + factor * self.x_c[i];
            a[1] = a[1] * u + factor * self.y_c[i];
            a[2] = a[2] * u + factor * self.z_c[i];
        }
        a
    }

    /// Evaluates 3rd parametric derivative $\mathbf{P}'''(u) = \sum_{i=3}^5 i(i-1)(i-2) \mathbf{c}_i u^{i-3}$.
    #[inline(always)]
    pub fn eval_jerk(&self, u: f32) -> [f32; 3] {
        let mut j = [60.0 * self.x_c[5], 60.0 * self.y_c[5], 60.0 * self.z_c[5]];
        for i in (3..5).rev() {
            let factor = (i * (i - 1) * (i - 2)) as f32;
            j[0] = j[0] * u + factor * self.x_c[i];
            j[1] = j[1] * u + factor * self.y_c[i];
            j[2] = j[2] * u + factor * self.z_c[i];
        }
        j
    }

    /// Evaluates 4th parametric derivative $\mathbf{P}^{(4)}(u) = \sum_{i=4}^5 i(i-1)(i-2)(i-3) \mathbf{c}_i u^{i-4}$.
    #[inline(always)]
    pub fn eval_snap(&self, u: f32) -> [f32; 3] {
        [
            24.0 * self.x_c[4] + 120.0 * self.x_c[5] * u,
            24.0 * self.y_c[4] + 120.0 * self.y_c[5] * u,
            24.0 * self.z_c[4] + 120.0 * self.z_c[5] * u,
        ]
    }

    /// Converts this segment to a `QuinticSplineState` with area polynomial and remaining distance.
    pub fn to_state(&self, area_c: [f32; 6], s_rem_mm: f64) -> QuinticSplineState {
        QuinticSplineState {
            x_c: self.x_c,
            y_c: self.y_c,
            z_c: self.z_c,
            area_c,
            u_curr: 0.0,
            s_rem_mm,
        }
    }

    /// Emits a sealed binary `VectraIrQuinticSplinePacket` for transmission or journaling.
    pub fn to_packet(
        &self,
        duration_ticks: u32,
        target_extruder_mm: f32,
        target_hotend_temp_c: f32,
        part_fan_pwm: u8,
        feedforward_flags: FeedforwardEventFlags,
    ) -> VectraIrQuinticSplinePacket {
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: self.x_c,
            poly_y: self.y_c,
            poly_z: self.z_c,
            area_poly: [0.08, 0.0, 0.0, 0.0],
            duration_ticks,
            target_extruder_mm,
            target_hotend_temp_c,
            part_fan_pwm,
            reserved_pad: 0,
            feedforward_flags,
            crc32c: 0,
        };
        pkt.seal();
        pkt
    }
}

impl From<QuinticSplineSegment> for QuinticSplineState {
    fn from(seg: QuinticSplineSegment) -> Self {
        Self {
            x_c: seg.x_c,
            y_c: seg.y_c,
            z_c: seg.z_c,
            area_c: [0.08, 0.0, 0.0, 0.0, 0.0, 0.0],
            u_curr: 0.0,
            s_rem_mm: 0.0,
        }
    }
}

/// Uniform degree-5 B-Spline Basis Transfer Matrix $\mathbf{M}_5$ divided by $120$ ($5!$):
/// Converts 6 local control points $\mathbf{Q}_{k-2..k+3}$ into monomial coefficients $\mathbf{c}_{k, 0..5} = \mathbf{M}_5 \mathbf{Q}_{k-2..k+3}$.
pub const M5_BSPLINE_BASIS_DIV120: [[f32; 6]; 6] = [
    [
        1.0 / 120.0,
        26.0 / 120.0,
        66.0 / 120.0,
        26.0 / 120.0,
        1.0 / 120.0,
        0.0,
    ],
    [
        -5.0 / 120.0,
        -50.0 / 120.0,
        0.0,
        50.0 / 120.0,
        5.0 / 120.0,
        0.0,
    ],
    [
        10.0 / 120.0,
        20.0 / 120.0,
        -60.0 / 120.0,
        20.0 / 120.0,
        10.0 / 120.0,
        0.0,
    ],
    [
        -10.0 / 120.0,
        20.0 / 120.0,
        0.0,
        -20.0 / 120.0,
        10.0 / 120.0,
        0.0,
    ],
    [
        5.0 / 120.0,
        -20.0 / 120.0,
        30.0 / 120.0,
        -20.0 / 120.0,
        5.0 / 120.0,
        0.0,
    ],
    [
        -1.0 / 120.0,
        5.0 / 120.0,
        -10.0 / 120.0,
        10.0 / 120.0,
        -5.0 / 120.0,
        1.0 / 120.0,
    ],
];

/// Integer numerators of $\mathbf{M}_5$ ($120 \times \mathbf{M}_5$).
pub const M5_BSPLINE_BASIS_INT: [[f64; 6]; 6] = [
    [1.0, 26.0, 66.0, 26.0, 1.0, 0.0],
    [-5.0, -50.0, 0.0, 50.0, 5.0, 0.0],
    [10.0, 20.0, -60.0, 20.0, 10.0, 0.0],
    [-10.0, 20.0, 0.0, -20.0, 10.0, 0.0],
    [5.0, -20.0, 30.0, -20.0, 5.0, 0.0],
    [-1.0, 5.0, -10.0, 10.0, -5.0, 1.0],
];

/// Solves the strictly diagonally-dominant pentadiagonal linear system for $N+5$ B-spline control points
/// given $N+1$ spatial waypoints $\mathbf{W}_0 \dots \mathbf{W}_N$ alongside start/end boundary velocities and accelerations,
/// and converts each sliding window of 6 control points into $C^4$-continuous monomial spline segments.
pub fn solve_pentadiagonal_c4_bspline_segments_with_bc(
    waypoints: &[[f32; 3]],
    v0: [f32; 3],
    a0: [f32; 3],
    vn: [f32; 3],
    an: [f32; 3],
) -> Vec<QuinticSplineSegment> {
    let n_pts = waypoints.len();
    if n_pts == 0 {
        return Vec::new();
    }
    if n_pts == 1 {
        return alloc::vec![QuinticSplineSegment {
            x_c: [waypoints[0][0], 0.0, 0.0, 0.0, 0.0, 0.0],
            y_c: [waypoints[0][1], 0.0, 0.0, 0.0, 0.0, 0.0],
            z_c: [waypoints[0][2], 0.0, 0.0, 0.0, 0.0, 0.0],
        }];
    }

    let n_segs = n_pts - 1;
    let m = n_segs + 5; // Number of control points Q

    // LEAN (FW-10): banded storage instead of a dense MxM matrix. The system is
    // pentadiagonal with fill-in bounded by the elimination scans below
    // (rows i+1..i+4, cols i..i+6), so |r - c| <= 6: 13 diagonals = 13*m f64
    // instead of m*m (m = 10k: 130 KB vs 800 MB on the 512 KB-heap host).
    // Arithmetic below is identical to the old dense code, same order.
    const BW: usize = 13;
    const OFF: usize = 6;
    let mut mat = alloc::vec![0.0f64; m * BW];
    #[inline(always)]
    fn bg(mat: &[f64], r: usize, c: usize) -> f64 {
        if c >= r && c - r <= 6 {
            mat[r * BW + (c - r)]
        } else if r > c && r - c <= 6 {
            mat[r * BW + OFF + (r - c)]
        } else {
            0.0
        }
    }
    #[inline(always)]
    fn sg(mat: &mut [f64], r: usize, c: usize, v: f64) {
        if c >= r && c - r <= 6 {
            mat[r * BW + (c - r)] = v;
        } else if r > c && r - c <= 6 {
            mat[r * BW + OFF + (r - c)] = v;
        }
    }
    let mut rhs = alloc::vec![[0.0f64; 3]; m];

    // Row 0: Start Acceleration A_0 = (1/6) (Q_0 + 2 Q_1 - 6 Q_2 + 2 Q_3 + Q_4)
    sg(&mut mat, 0, 0, 1.0);
    sg(&mut mat, 0, 1, 2.0);
    sg(&mut mat, 0, 2, -6.0);
    sg(&mut mat, 0, 3, 2.0);
    sg(&mut mat, 0, 4, 1.0);
    rhs[0] = [6.0 * a0[0] as f64, 6.0 * a0[1] as f64, 6.0 * a0[2] as f64];

    // Row 1: Start Velocity V_0 = (1/24) (-Q_0 - 10 Q_1 + 10 Q_3 + Q_4)
    sg(&mut mat, 1, 0, -1.0);
    sg(&mut mat, 1, 1, -10.0);
    sg(&mut mat, 1, 2, 0.0);
    sg(&mut mat, 1, 3, 10.0);
    sg(&mut mat, 1, 4, 1.0);
    rhs[1] = [
        24.0 * v0[0] as f64,
        24.0 * v0[1] as f64,
        24.0 * v0[2] as f64,
    ];

    // Rows 2 ..= N+2: Waypoint Knot Interpolation W_k
    for (k, wp) in waypoints.iter().enumerate().take(n_segs + 1) {
        let r = k + 2;
        sg(&mut mat, r, k, 1.0);
        sg(&mut mat, r, k + 1, 26.0);
        sg(&mut mat, r, k + 2, 66.0);
        sg(&mut mat, r, k + 3, 26.0);
        sg(&mut mat, r, k + 4, 1.0);
        rhs[r] = [
            120.0 * wp[0] as f64,
            120.0 * wp[1] as f64,
            120.0 * wp[2] as f64,
        ];
    }

    // Row N+3: End Velocity V_N = (1/24) (-Q_N - 10 Q_{N+1} + 10 Q_{N+3} + Q_{N+4})
    let r_vn = n_segs + 3;
    sg(&mut mat, r_vn, n_segs, -1.0);
    sg(&mut mat, r_vn, n_segs + 1, -10.0);
    sg(&mut mat, r_vn, n_segs + 2, 0.0);
    sg(&mut mat, r_vn, n_segs + 3, 10.0);
    sg(&mut mat, r_vn, n_segs + 4, 1.0);
    rhs[r_vn] = [
        24.0 * vn[0] as f64,
        24.0 * vn[1] as f64,
        24.0 * vn[2] as f64,
    ];

    // Row N+4: End Acceleration A_N = (1/6) (Q_N + 2 Q_{N+1} - 6 Q_{N+2} + 2 Q_{N+3} + Q_{N+4})
    let r_an = n_segs + 4;
    sg(&mut mat, r_an, n_segs, 1.0);
    sg(&mut mat, r_an, n_segs + 1, 2.0);
    sg(&mut mat, r_an, n_segs + 2, -6.0);
    sg(&mut mat, r_an, n_segs + 3, 2.0);
    sg(&mut mat, r_an, n_segs + 4, 1.0);
    rhs[r_an] = [6.0 * an[0] as f64, 6.0 * an[1] as f64, 6.0 * an[2] as f64];

    // Banded Gaussian elimination with partial pivoting in O(M) operations
    for i in 0..m {
        let mut max_r = i;
        let mut max_val = abs_f64(bg(&mat, i, i));
        let r_max_scan = (i + 5).min(m);
        for r in (i + 1)..r_max_scan {
            let val = abs_f64(bg(&mat, r, i));
            if val > max_val {
                max_val = val;
                max_r = r;
            }
        }

        if max_r != i {
            for c in 0..m {
                {
                    let t = bg(&mat, i, c);
                    let u = bg(&mat, max_r, c);
                    sg(&mut mat, i, c, u);
                    sg(&mut mat, max_r, c, t);
                }
            }
            rhs.swap(i, max_r);
        }

        let pivot = bg(&mat, i, i);
        let inv_pivot = if abs_f64(pivot) > 1e-15 {
            1.0 / pivot
        } else {
            1.0
        };
        let c_end = (i + 7).min(m);
        for c in i..c_end {
            {
                let v = bg(&mat, i, c) * inv_pivot;
                sg(&mut mat, i, c, v);
            }
        }
        for value in rhs[i].iter_mut() {
            *value *= inv_pivot;
        }

        for r in (i + 1)..r_max_scan {
            let factor = bg(&mat, r, i);
            if abs_f64(factor) > 1e-15 {
                for c in i..c_end {
                    let sub = factor * bg(&mat, i, c);
                    {
                        let v = bg(&mat, r, c) - sub;
                        sg(&mut mat, r, c, v);
                    }
                }
                let pivot_row = rhs[i];
                for (target, &source) in rhs[r].iter_mut().zip(pivot_row.iter()) {
                    *target -= factor * source;
                }
            }
        }
    }

    // Back substitution in O(M) operations
    let mut q = alloc::vec![[0.0f64; 3]; m];
    for i in (0..m).rev() {
        q[i] = rhs[i];
        let c_end = (i + 7).min(m);
        for c in (i + 1)..c_end {
            let factor = bg(&mat, i, c);
            let tail_row = q[c];
            for (target, &source) in q[i].iter_mut().zip(tail_row.iter()) {
                *target -= factor * source;
            }
        }
    }

    // Convert each sliding window of 6 control points Q_{k..k+5} into monomial coefficients c_k
    let mut segments = Vec::with_capacity(n_segs);
    for k in 0..n_segs {
        let mut x_c = [0.0f32; 6];
        let mut y_c = [0.0f32; 6];
        let mut z_c = [0.0f32; 6];

        for deg in 0..6 {
            let mut sum_x = 0.0f64;
            let mut sum_y = 0.0f64;
            let mut sum_z = 0.0f64;
            for j in 0..6 {
                let w = M5_BSPLINE_BASIS_DIV120[deg][j] as f64;
                let cp = q[k + j];
                sum_x += w * cp[0];
                sum_y += w * cp[1];
                sum_z += w * cp[2];
            }
            x_c[deg] = sum_x as f32;
            y_c[deg] = sum_y as f32;
            z_c[deg] = sum_z as f32;
        }

        segments.push(QuinticSplineSegment { x_c, y_c, z_c });
    }

    segments
}

/// Convenience waypoint interpolator with rest boundary conditions ($V_0 = 0, A_0 = 0, V_N = 0, A_N = 0$).
pub fn solve_pentadiagonal_c4_bspline_segments(
    waypoints: &[[f32; 3]],
) -> Vec<QuinticSplineSegment> {
    solve_pentadiagonal_c4_bspline_segments_with_bc(
        waypoints, [0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3],
    )
}

#[cfg(test)]
mod band_tests {
    use super::*;
    /// FW-10 pin: banded solver handles a large waypoint set (m = 2005 would be
    /// ~32 MB dense; banded is 13*2005*8 = 209 KB) and returns n-1 segments.
    #[test]
    fn banded_solver_scales_to_2000_waypoints() {
        let wps: Vec<[f32; 3]> = (0..2000)
            .map(|k| [k as f32 * 0.01, (k as f32 * 0.01).sin(), 0.0])
            .collect();
        let segs = solve_pentadiagonal_c4_bspline_segments(&wps);
        assert_eq!(segs.len(), 1999);
        assert!((segs[0].eval_pos(0.0)[0] - wps[0][0]).abs() < 1e-3);
    }
}
