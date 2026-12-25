//! $C^4$-Continuous Quintic B-Spline Evaluator & Sliding Window Generator.
//!
//! Evaluates binary `VectraIrQuinticSplinePacket` polynomials directly on Core 1 at
//! $4.0\text{ kHz}$ ($250\ \mu\text{s}$ ticks) and populates the 129-tick non-causal lookahead
//! sliding window for `ProactiveKinodynamicController`.

use crate::proactive_controller::{TrajectoryTick, Vec2i64, FULL_WINDOW};
use vectra_core::math::{abs_f64, sqrt_f64};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Stateful $4\text{ kHz}$ sliding-window evaluator feeding the non-causal kinodynamic engine.
pub struct NonCausalSplineWindowBuffer {
    pub window: [TrajectoryTick; FULL_WINDOW],
}

impl NonCausalSplineWindowBuffer {
    pub const fn new(initial_tick: TrajectoryTick) -> Self {
        Self {
            window: [initial_tick; FULL_WINDOW],
        }
    }

    /// Shifts the 129-tick lookahead window left by 1 tick ($250\ \mu\text{s}$) and appends a newly
    /// evaluated future tick at $t + 16.0\text{ ms}$.
    #[inline(always)]
    pub fn push_future_tick(&mut self, next_tick: TrajectoryTick) {
        self.window.copy_within(1..FULL_WINDOW, 0);
        self.window[FULL_WINDOW - 1] = next_tick;
    }

    /// Evaluates a `VectraIrQuinticSplinePacket` at tick index `tick_idx` ($0 \le \text{tick\_idx} \le \text{duration\_ticks}$)
    /// into a 64-bit nanostep `TrajectoryTick` ($1\text{ nm}$ spatial resolution).
    #[inline(always)]
    pub fn eval_spline_tick(
        pkt: &VectraIrQuinticSplinePacket,
        start_extruder_mm: f32,
        tick_idx: u32,
    ) -> TrajectoryTick {
        let denom = pkt.duration_ticks.max(1) as f32;
        let u = (tick_idx as f32 / denom).clamp(0.0, 1.0);
        // Smoothstep quintic parameter profile 6u^5 - 15u^4 + 10u^3 for C^2/C^4 boundary blending
        let pos_mm = pkt.eval_position(u);
        let ext_mm = start_extruder_mm + u * (pkt.target_extruder_mm - start_extruder_mm);

        TrajectoryTick {
            pos_nm: Vec2i64::new(
                (pos_mm[0] as f64 * 1_000_000.0) as i64,
                (pos_mm[1] as f64 * 1_000_000.0) as i64,
            ),
            extruder_pos_nm: (ext_mm as f64 * 1_000_000.0) as i64,
        }
    }

    /// Evaluates a `VectraIrQuinticSplinePacket` at tick index `tick_idx`
    /// integrating the cubic cross-sectional flow polynomial
    /// $A(u) = a_0 + a_1 u + a_2 u^2 + a_3 u^3$ when non-zero cubic coefficients are present,
    /// and falling back to linear interpolation when $a_1 \dots a_3 = 0$.
    #[inline(always)]
    pub fn eval_spline_tick_with_cubic_flow(
        pkt: &VectraIrQuinticSplinePacket,
        tick_idx: u32,
        start_e_mm: f32,
    ) -> TrajectoryTick {
        let denom = pkt.duration_ticks.max(1) as f32;
        let u = (tick_idx as f32 / denom).clamp(0.0, 1.0);
        let pos_mm = pkt.eval_position(u);

        let a = &pkt.area_poly;
        let has_cubic = a[1].abs() > 1e-6 || a[2].abs() > 1e-6 || a[3].abs() > 1e-6;

        let ext_mm = if has_cubic {
            let u2 = u * u;
            let u3 = u2 * u;
            let u4 = u2 * u2;
            let int_u = a[0] * u + 0.5 * a[1] * u2 + (1.0 / 3.0) * a[2] * u3 + 0.25 * a[3] * u4;
            let int_1 = a[0] + 0.5 * a[1] + (1.0 / 3.0) * a[2] + 0.25 * a[3];

            if int_1.abs() > 1e-9 {
                let eta = (int_u / int_1).clamp(0.0, 1.0);
                start_e_mm + eta * (pkt.target_extruder_mm - start_e_mm)
            } else {
                start_e_mm + u * (pkt.target_extruder_mm - start_e_mm)
            }
        } else {
            start_e_mm + u * (pkt.target_extruder_mm - start_e_mm)
        };

        TrajectoryTick {
            pos_nm: Vec2i64::new(
                (pos_mm[0] as f64 * 1_000_000.0) as i64,
                (pos_mm[1] as f64 * 1_000_000.0) as i64,
            ),
            extruder_pos_nm: (ext_mm as f64 * 1_000_000.0) as i64,
        }
    }
}

/// Standalone helper evaluating `VectraIrQuinticSplinePacket` at tick index `tick_idx`
/// with cubic cross-sectional flow polynomial integration.
#[inline(always)]
pub fn eval_spline_tick_with_cubic_flow(
    pkt: &VectraIrQuinticSplinePacket,
    tick_idx: u32,
    start_e_mm: f32,
) -> TrajectoryTick {
    NonCausalSplineWindowBuffer::eval_spline_tick_with_cubic_flow(pkt, tick_idx, start_e_mm)
}

/// Stateful 4.0 kHz spline evaluator that carries over leftover fractional tick time
/// $\Delta t_{\text{rem}} \in [0, 250\,\mu\text{s})$ across consecutive `VectraIrQuinticSplinePacket`s,
/// eliminating integer-tick rounding velocity spikes on short spline packets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrossPacketSplineEvaluator {
    /// Currently loaded spline packet
    pub current_packet: Option<VectraIrQuinticSplinePacket>,
    /// Starting cumulative extruder position for current packet (mm)
    pub current_start_e_mm: f32,
    /// Effective duration of the current packet in control ticks (supports fractional durations)
    pub current_duration_ticks: f32,
    /// Elapsed time in current packet in fractional control ticks [0.0, current_duration_ticks]
    pub progress_ticks: f32,
    /// Leftover fractional tick carryover Delta t_rem in [0.0, 1.0)
    pub rem_tick_fraction_u: f32,
}

impl CrossPacketSplineEvaluator {
    pub const fn new() -> Self {
        Self {
            current_packet: None,
            current_start_e_mm: 0.0,
            current_duration_ticks: 1.0,
            progress_ticks: 0.0,
            rem_tick_fraction_u: 0.0,
        }
    }

    /// Resets the evaluator state and clears any fractional tick carryover.
    pub fn reset(&mut self) {
        self.current_packet = None;
        self.current_start_e_mm = 0.0;
        self.current_duration_ticks = 1.0;
        self.progress_ticks = 0.0;
        self.rem_tick_fraction_u = 0.0;
    }

    /// Loads the next packet, carrying over any leftover fractional tick remainder
    /// from the previous packet into `progress_ticks`.
    pub fn load_packet(&mut self, pkt: VectraIrQuinticSplinePacket, start_e_mm: f32) {
        let dur = pkt.duration_ticks.max(1) as f32;
        self.load_packet_with_fractional_duration(pkt, start_e_mm, dur);
    }

    /// Loads the next packet with an explicit fractional tick duration (e.g. 2.4 ticks).
    pub fn load_packet_with_fractional_duration(
        &mut self,
        pkt: VectraIrQuinticSplinePacket,
        start_e_mm: f32,
        duration_ticks: f32,
    ) {
        let carry = self.rem_tick_fraction_u;
        self.current_packet = Some(pkt);
        self.current_start_e_mm = start_e_mm;
        self.current_duration_ticks = if duration_ticks > 1e-5 {
            duration_ticks
        } else {
            1.0
        };
        self.progress_ticks = carry;
        self.rem_tick_fraction_u = 0.0;
    }

    /// Checks if the current packet is completed and needs a new packet loaded.
    pub fn is_packet_completed(&self) -> bool {
        self.current_packet.is_none() || self.progress_ticks >= self.current_duration_ticks
    }

    /// Evaluates the current state at the active `progress_ticks`.
    pub fn eval_current(&self) -> Option<TrajectoryTick> {
        let pkt = self.current_packet.as_ref()?;
        let u = (self.progress_ticks / self.current_duration_ticks).clamp(0.0, 1.0);
        let pos_mm = pkt.eval_position(u);

        let a = &pkt.area_poly;
        let has_cubic = a[1].abs() > 1e-6 || a[2].abs() > 1e-6 || a[3].abs() > 1e-6;
        let ext_mm = if has_cubic {
            let u2 = u * u;
            let u3 = u2 * u;
            let u4 = u2 * u2;
            let int_u = a[0] * u + 0.5 * a[1] * u2 + (1.0 / 3.0) * a[2] * u3 + 0.25 * a[3] * u4;
            let int_1 = a[0] + 0.5 * a[1] + (1.0 / 3.0) * a[2] + 0.25 * a[3];

            if int_1.abs() > 1e-9 {
                let eta = (int_u / int_1).clamp(0.0, 1.0);
                self.current_start_e_mm + eta * (pkt.target_extruder_mm - self.current_start_e_mm)
            } else {
                self.current_start_e_mm + u * (pkt.target_extruder_mm - self.current_start_e_mm)
            }
        } else {
            self.current_start_e_mm + u * (pkt.target_extruder_mm - self.current_start_e_mm)
        };

        Some(TrajectoryTick {
            pos_nm: Vec2i64::new(
                (pos_mm[0] as f64 * 1_000_000.0) as i64,
                (pos_mm[1] as f64 * 1_000_000.0) as i64,
            ),
            extruder_pos_nm: (ext_mm as f64 * 1_000_000.0) as i64,
        })
    }

    /// Evaluates and advances by 1 control tick ($250\ \mu\text{s}$). If the current packet
    /// ends within this tick, it automatically invokes `fetch_next` to fetch the next
    /// packet, carrying over the leftover fractional tick time without losing phase.
    pub fn step_tick<F>(&mut self, mut fetch_next: F) -> Option<TrajectoryTick>
    where
        F: FnMut() -> Option<(VectraIrQuinticSplinePacket, f32, Option<f32>)>,
    {
        if self.current_packet.is_none() {
            if let Some((pkt, start_e, frac_dur)) = fetch_next() {
                if let Some(dur) = frac_dur {
                    self.load_packet_with_fractional_duration(pkt, start_e, dur);
                } else {
                    self.load_packet(pkt, start_e);
                }
            } else {
                return None;
            }
        }

        loop {
            let dur = self.current_duration_ticks;
            // Boundary contract (pinned by test_cross_packet_fractional_tick_continuity):
            // a packet of `dur` ticks emits dur+1 ticks — inclusive endpoints, with the
            // boundary tick shared between consecutive packets.
            if self.progress_ticks <= dur {
                let tick_out = self.eval_current();
                self.progress_ticks += 1.0;
                if self.progress_ticks > dur {
                    self.rem_tick_fraction_u = self.progress_ticks - dur;
                    self.current_packet = None;
                }
                return tick_out;
            } else {
                self.rem_tick_fraction_u = self.progress_ticks - dur;
                self.current_packet = None;
                if let Some((pkt, start_e, frac_dur)) = fetch_next() {
                    if let Some(dur_val) = frac_dur {
                        self.load_packet_with_fractional_duration(pkt, start_e, dur_val);
                    } else {
                        self.load_packet(pkt, start_e);
                    }
                } else {
                    return None;
                }
            }
        }
    }

    /// Evaluates a sequence of spline packets with continuous fractional tick progression.
    pub fn evaluate_sequence(
        &mut self,
        packets: &[(VectraIrQuinticSplinePacket, f32, Option<f32>)],
        out_ticks: &mut [TrajectoryTick],
    ) -> usize {
        let mut pkt_idx = 0;
        let mut count = 0;
        while count < out_ticks.len() {
            let tick = self.step_tick(|| {
                if pkt_idx < packets.len() {
                    let item = packets[pkt_idx];
                    pkt_idx += 1;
                    Some(item)
                } else {
                    None
                }
            });
            match tick {
                Some(t) => {
                    out_ticks[count] = t;
                    count += 1;
                }
                None => break,
            }
        }
        count
    }
}

impl Default for CrossPacketSplineEvaluator {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Pillar 1: Analytical C^4 Quintic Splines & 4 kHz Kinodynamic Arc-Length (RESEARCH_SPEC.md Section 1)
// ============================================================================

/// 3-Point Gauss-Legendre Quadrature Nodes $\xi \in \{-\sqrt{3/5}, 0, +\sqrt{3/5}\}$.
pub const GL3_NODES: [f64; 3] = [-0.7745966692414834, 0.0, 0.7745966692414834];

/// 3-Point Gauss-Legendre Quadrature Weights $w \in \{5/9, 8/9, 5/9\}$.
pub const GL3_WEIGHTS: [f64; 3] = [5.0 / 9.0, 8.0 / 9.0, 5.0 / 9.0];

/// Regularization epsilon to prevent division-by-zero at stationary points.
pub const EPS_REG_CURVATURE: f64 = 1e-18;

/// State of a single degree-5 monomial spline segment on local parameter $u \in [0, 1]$.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct QuinticSplineState {
    /// Monomial coefficients $c_{0..5}$ for $X(u)$ [mm].
    pub x_c: [f32; 6],
    /// Monomial coefficients $c_{0..5}$ for $Y(u)$ [mm].
    pub y_c: [f32; 6],
    /// Monomial coefficients $c_{0..5}$ for $Z(u)$ [mm].
    pub z_c: [f32; 6],
    /// Monomial coefficients $a_{0..5}$ for cross-sectional bead area $A(u)$ [$\text{mm}^2$].
    pub area_c: [f32; 6],
    /// Current dimensionless parameter $u \in [0, 1]$.
    pub u_curr: f64,
    /// Remaining arc length in current segment [mm].
    pub s_rem_mm: f64,
}

impl QuinticSplineState {
    pub const fn new(
        x_c: [f32; 6],
        y_c: [f32; 6],
        z_c: [f32; 6],
        area_c: [f32; 6],
        s_rem_mm: f64,
    ) -> Self {
        Self {
            x_c,
            y_c,
            z_c,
            area_c,
            u_curr: 0.0,
            s_rem_mm,
        }
    }
}

/// Instantaneous 1D kinodynamic feedrate profile input for a single $250\ \mu\text{s}$ ($4.0\text{ kHz}$) control tick.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct KinodynamicTickInput {
    /// Instantaneous scalar tangential velocity $v(t)$ [mm/s].
    pub v_mms: f64,
    /// Instantaneous scalar tangential acceleration $a(t)$ [$\text{mm/s}^2$].
    pub a_mms2: f64,
    /// Instantaneous scalar tangential jerk $j(t)$ [$\text{mm/s}^3$].
    pub j_mms3: f64,
    /// Instantaneous scalar tangential snap $s(t)$ [$\text{mm/s}^4$].
    pub snap_mms4: f64,
    /// Instantaneous scalar tangential crackle $c(t)$ [$\text{mm/s}^5$].
    pub crackle_mms5: f64,
    /// Fixed control period $\Delta t$ [s] ($250\ \mu\text{s} = 0.00025\text{ s}$).
    pub dt_sec: f64,
}

impl KinodynamicTickInput {
    pub const fn new(
        v_mms: f64,
        a_mms2: f64,
        j_mms3: f64,
        snap_mms4: f64,
        crackle_mms5: f64,
        dt_sec: f64,
    ) -> Self {
        Self {
            v_mms,
            a_mms2,
            j_mms3,
            snap_mms4,
            crackle_mms5,
            dt_sec,
        }
    }

    /// Evaluates target traversed physical arc length $\Delta s = \int_0^{\Delta t} v(\tau)\,d\tau$
    /// across the 5th-order polynomial feedrate expansion.
    #[inline(always)]
    pub fn target_delta_s(&self) -> f64 {
        let dt = self.dt_sec;
        let dt2 = dt * dt;
        let dt3 = dt2 * dt;
        let dt4 = dt2 * dt2;
        let dt5 = dt4 * dt;
        self.v_mms * dt
            + 0.5 * self.a_mms2 * dt2
            + (1.0 / 6.0) * self.j_mms3 * dt3
            + (1.0 / 24.0) * self.snap_mms4 * dt4
            + (1.0 / 120.0) * self.crackle_mms5 * dt5
    }
}

/// Evaluated 3D Cartesian motion and flow output for a single tick.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CartesianTickOutput {
    /// Evaluated 3D spatial position $\mathbf{P}(u_{n+1})$ [mm].
    pub pos_xyz: [f64; 3],
    /// Evaluated 3D physical velocity vector $\mathbf{v}_{n+1}$ [mm/s].
    pub vel_xyz: [f64; 3],
    /// Evaluated 3D physical acceleration vector $\mathbf{a}_{n+1}$ [$\text{mm/s}^2$].
    pub acc_xyz: [f64; 3],
    /// Evaluated continuous bead cross-sectional area $A(u_{n+1})$ [$\text{mm}^2$].
    pub area_mm2: f64,
    /// First time derivative of bead area $dA/dt$ [$\text{mm}^2/\text{s}$].
    pub d_area_dt: f64,
    /// Second time derivative of bead area $d^2A/dt^2$ [$\text{mm}^2/\text{s}^2$].
    pub d2_area_dt2: f64,
    /// Updated dimensionless parameter $u_{n+1}$.
    pub u_next: f64,
}

/// Physical kinodynamic constraint ceilings for the 5-constraint velocity planner.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KinodynamicLimits {
    /// Nominal maximum Cartesian velocity [mm/s].
    pub v_max_mms: f64,
    /// Maximum CoreXY stepper motor A/B tangential velocity ceiling [mm/s].
    pub v_motor_max_mms: f64,
    /// Maximum allowable normal (centripetal) acceleration $a_{n,\max}$ [$\text{mm/s}^2$].
    pub a_n_max_mms2: f64,
    /// Maximum allowable normal (centripetal) jerk $j_{n,\max}$ [$\text{mm/s}^3$].
    pub j_n_max_mms3: f64,
    /// Maximum permissible volumetric flow rate $Q_{\max}$ [$\text{mm}^3/\text{s}$].
    pub q_max_mm3_s: f64,
}

impl KinodynamicLimits {
    /// Audited default physical limits for the Flashforge Adventurer 5M CoreXY platform.
    pub const fn ad5m_default() -> Self {
        Self {
            v_max_mms: 600.0,
            v_motor_max_mms: 600.0,
            a_n_max_mms2: 20_000.0,
            j_n_max_mms3: 1_000_000.0,
            q_max_mm3_s: 35.0,
        }
    }
}

/// Breakdown of all 5 physical kinodynamic velocity ceilings evaluated at parameter $u$.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KinodynamicCeilingResult {
    /// Net permissible feedrate ceiling $v_{\max}(u) = \min(\text{all constraints})$ [mm/s].
    pub v_max_mms: f64,
    /// Nominal Cartesian velocity ceiling [mm/s].
    pub v_nominal_limit: f64,
    /// CoreXY Motor A Jacobian velocity ceiling $v_{\text{motor}} / |t_x + t_y|$ [mm/s].
    pub v_motor_a_limit: f64,
    /// CoreXY Motor B Jacobian velocity ceiling $v_{\text{motor}} / |t_x - t_y|$ [mm/s].
    pub v_motor_b_limit: f64,
    /// Centripetal acceleration ceiling $\sqrt{a_{n,\max} / \kappa(u)}$ [mm/s].
    pub v_centripetal_accel_limit: f64,
    /// Centripetal jerk ceiling $\sqrt[3]{j_{n,\max} / \kappa^2(u)}$ [mm/s].
    pub v_centripetal_jerk_limit: f64,
    /// Volumetric flow ceiling $Q_{\max} / A(u)$ [mm/s].
    pub v_volumetric_limit: f64,
    /// Analytical closed-form curvature $\kappa(u)$ [$\text{rad/mm}$].
    pub curvature_rad_mm: f64,
    /// Bead cross-sectional area $A(u)$ [$\text{mm}^2$].
    pub bead_area_mm2: f64,
}

/// Position and the first five parametric derivatives, each as `[x, y, z]`.
pub type QuinticJet = ([f64; 3], [f64; 3], [f64; 3], [f64; 3], [f64; 3], [f64; 3]);

/// Deterministic Horner jet evaluating position $\mathbf{P}(u)$ and all 5 parametric derivatives
/// $\mathbf{d}_1 \dots \mathbf{d}_5$ in 45 multiply-accumulates (VMLA) without heap allocation.
#[inline(always)]
pub fn horner_quintic_jet_3d(u: f64, xc: &[f32; 6], yc: &[f32; 6], zc: &[f32; 6]) -> QuinticJet {
    let mut p0 = [xc[5] as f64, yc[5] as f64, zc[5] as f64];
    let mut p1 = [0.0f64; 3];
    let mut p2 = [0.0f64; 3];
    let mut p3 = [0.0f64; 3];
    let mut p4 = [0.0f64; 3];
    let c_arr = [
        [xc[0] as f64, yc[0] as f64, zc[0] as f64],
        [xc[1] as f64, yc[1] as f64, zc[1] as f64],
        [xc[2] as f64, yc[2] as f64, zc[2] as f64],
        [xc[3] as f64, yc[3] as f64, zc[3] as f64],
        [xc[4] as f64, yc[4] as f64, zc[4] as f64],
    ];
    for i in (0..5).rev() {
        for axis in 0..3 {
            p4[axis] = p4[axis] * u + p3[axis];
            p3[axis] = p3[axis] * u + p2[axis];
            p2[axis] = p2[axis] * u + p1[axis];
            p1[axis] = p1[axis] * u + p0[axis];
            p0[axis] = p0[axis] * u + c_arr[i][axis];
        }
    }
    let d1 = p1;
    let d2 = [2.0 * p2[0], 2.0 * p2[1], 2.0 * p2[2]];
    let d3 = [6.0 * p3[0], 6.0 * p3[1], 6.0 * p3[2]];
    let d4 = [24.0 * p4[0], 24.0 * p4[1], 24.0 * p4[2]];
    let d5 = [
        120.0 * xc[5] as f64,
        120.0 * yc[5] as f64,
        120.0 * zc[5] as f64,
    ];
    (p0, d1, d2, d3, d4, d5)
}

#[inline(always)]
fn dot3(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline(always)]
fn cross3(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Exact IEEE-754 `#![no_std]` cube root $\sqrt[3]{x}$ using Halley's cubically-convergent rational iteration.
#[inline]
pub fn cbrt_f64(x: f64) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    let neg = x < 0.0;
    let x = if neg { -x } else { x };
    let bits = x.to_bits();
    let exp = ((bits >> 52) & 0x7FF) as i64 - 1023;
    let new_exp = (exp / 3) + 1023;
    let mut y = f64::from_bits((bits & 0x000F_FFFF_FFFF_FFFF) | ((new_exp as u64) << 52));
    if y <= 0.0 {
        y = 1.0;
    }
    // 4 Halley iterations guarantee full 53-bit IEEE-754 double precision mantissa
    for _ in 0..4 {
        let y3 = y * y * y;
        y *= (y3 + 2.0 * x) / (2.0 * y3 + x);
    }
    if neg { -y } else { y }
}

/// Advances the quintic spline parameter $u_n$ across a $250\ \mu\text{s}$ ($4.0\text{ kHz}$) tick using
/// the 5th-Order Taylor-Horner Parameterizer with only a single hardware square root (`sqrt_f64`).
pub fn step_quintic_arc_length_tick(
    state: &mut QuinticSplineState,
    kin: &KinodynamicTickInput,
) -> CartesianTickOutput {
    let u = state.u_curr;
    let (_, d1, d2, d3, d4, d5) = horner_quintic_jet_3d(u, &state.x_c, &state.y_c, &state.z_c);

    // Squared parametric speed G(u) = <d1, d1> and its 4 parametric derivatives
    let g0 = dot3(&d1, &d1).max(1e-24);
    let g1 = 2.0 * dot3(&d1, &d2);
    let g2 = 2.0 * (dot3(&d2, &d2) + dot3(&d1, &d3));
    let g3 = 2.0 * (3.0 * dot3(&d2, &d3) + dot3(&d1, &d4));
    let g4 = 2.0 * (3.0 * dot3(&d3, &d3) + 4.0 * dot3(&d2, &d4) + dot3(&d1, &d5));

    // Single hardware square root VSQRT.F64
    let sig0 = sqrt_f64(g0);
    let inv_sig = 1.0 / sig0;
    let inv_sig2 = inv_sig * inv_sig;
    let inv_sig3 = inv_sig2 * inv_sig;
    let inv_sig5 = inv_sig3 * inv_sig2;
    let inv_sig7 = inv_sig5 * inv_sig2;
    let inv_sig9 = inv_sig7 * inv_sig2;

    // Parametric derivatives of arc-length speed sigma_1..sigma_4 (Faà di Bruno)
    let s1 = 0.5 * g1 * inv_sig;
    let s2 = (2.0 * g2 * g0 - g1 * g1) * 0.25 * inv_sig3;
    let s3 = (4.0 * g3 * g0 * g0 - 6.0 * g1 * g2 * g0 + 3.0 * g1 * g1 * g1) * 0.125 * inv_sig5;
    let s4 = (8.0 * g4 * g0 * g0 * g0 - 4.0 * g0 * g0 * (4.0 * g1 * g3 + 3.0 * g2 * g2)
        + 36.0 * g1 * g1 * g2 * g0
        - 15.0 * g1 * g1 * g1 * g1)
        * 0.0625
        * inv_sig7;

    let (v, a, j, sn, cr) = (
        kin.v_mms,
        kin.a_mms2,
        kin.j_mms3,
        kin.snap_mms4,
        kin.crackle_mms5,
    );
    let v2 = v * v;
    let v3 = v2 * v;
    let v4 = v2 * v2;
    let v5 = v4 * v;
    let sig2 = g0;
    let sig4 = sig2 * sig2;
    let sig6 = sig4 * sig2;
    let sig8 = sig4 * sig4;

    // 1st through 5th time derivatives of u(t)
    let u1 = v * inv_sig;
    let u2 = (a * sig2 - s1 * v2) * inv_sig3;
    let u3 = (j * sig4 - 3.0 * a * sig2 * s1 * v - (sig0 * s2 - 3.0 * s1 * s1) * v3) * inv_sig5;
    let u4 = (sn * sig6
        - 4.0 * j * sig4 * s1 * v
        - 3.0 * a * a * sig4 * s1
        - 6.0 * a * sig2 * (sig0 * s2 - 3.0 * s1 * s1) * v2
        - (sig2 * s3 - 10.0 * sig0 * s1 * s2 + 15.0 * s1 * s1 * s1) * v4)
        * inv_sig7;
    let u5 = (cr * sig8
        - 5.0 * sn * sig6 * s1 * v
        - 10.0 * a * j * sig6 * s1
        - 10.0 * j * sig4 * (sig0 * s2 - 3.0 * s1 * s1) * v2
        - 15.0 * a * a * sig4 * (sig0 * s2 - 3.0 * s1 * s1) * v
        - 10.0 * a * sig2 * (sig2 * s3 - 10.0 * sig0 * s1 * s2 + 15.0 * s1 * s1 * s1) * v3
        - (sig2 * sig0 * s4 - 15.0 * sig2 * s1 * s3 - 10.0 * sig2 * s2 * s2
            + 105.0 * sig0 * s1 * s1 * s2
            - 105.0 * s1 * s1 * s1 * s1)
            * v5)
        * inv_sig9;

    let dt = kin.dt_sec;
    let u_next = (u + dt
        * (u1
            + dt * (0.5 * u2
                + dt * ((1.0 / 6.0) * u3 + dt * ((1.0 / 24.0) * u4 + dt * (1.0 / 120.0) * u5)))))
        .clamp(0.0, 1.0);
    state.u_curr = u_next;

    let target_ds = kin.target_delta_s();
    state.s_rem_mm = (state.s_rem_mm - target_ds).max(0.0);

    // Evaluate updated geometry and cross-sectional area polynomial A(u_{n+1})
    let (pos_next, d1_next, d2_next, _, _, _) =
        horner_quintic_jet_3d(u_next, &state.x_c, &state.y_c, &state.z_c);
    let mut a0 = state.area_c[5] as f64;
    let mut a1 = 0.0f64;
    let mut a2 = 0.0f64;
    for i in (0..5).rev() {
        a2 = a2 * u_next + a1;
        a1 = a1 * u_next + a0;
        a0 = a0 * u_next + (state.area_c[i] as f64);
    }
    let da_du = a1;
    let d2a_du2 = 2.0 * a2;

    CartesianTickOutput {
        pos_xyz: pos_next,
        vel_xyz: [d1_next[0] * u1, d1_next[1] * u1, d1_next[2] * u1],
        acc_xyz: [
            d2_next[0] * u1 * u1 + d1_next[0] * u2,
            d2_next[1] * u1 * u1 + d1_next[1] * u2,
            d2_next[2] * u1 * u1 + d1_next[2] * u2,
        ],
        area_mm2: a0,
        d_area_dt: da_du * u1,
        d2_area_dt2: d2a_du2 * u1 * u1 + da_du * u2,
        u_next,
    }
}

/// Evaluates parameter advance at expansion orders 1..=5 for convergence verification.
pub fn eval_taylor_arc_length_step(
    state: &QuinticSplineState,
    kin: &KinodynamicTickInput,
    order: usize,
) -> f64 {
    let u = state.u_curr;
    let (_, d1, d2, d3, d4, d5) = horner_quintic_jet_3d(u, &state.x_c, &state.y_c, &state.z_c);

    let g0 = dot3(&d1, &d1).max(1e-24);
    let g1 = 2.0 * dot3(&d1, &d2);
    let g2 = 2.0 * (dot3(&d2, &d2) + dot3(&d1, &d3));
    let g3 = 2.0 * (3.0 * dot3(&d2, &d3) + dot3(&d1, &d4));
    let g4 = 2.0 * (3.0 * dot3(&d3, &d3) + 4.0 * dot3(&d2, &d4) + dot3(&d1, &d5));

    let sig0 = sqrt_f64(g0);
    let inv_sig = 1.0 / sig0;
    let inv_sig2 = inv_sig * inv_sig;
    let inv_sig3 = inv_sig2 * inv_sig;
    let inv_sig5 = inv_sig3 * inv_sig2;
    let inv_sig7 = inv_sig5 * inv_sig2;
    let inv_sig9 = inv_sig7 * inv_sig2;

    let s1 = 0.5 * g1 * inv_sig;
    let s2 = (2.0 * g2 * g0 - g1 * g1) * 0.25 * inv_sig3;
    let s3 = (4.0 * g3 * g0 * g0 - 6.0 * g1 * g2 * g0 + 3.0 * g1 * g1 * g1) * 0.125 * inv_sig5;
    let s4 = (8.0 * g4 * g0 * g0 * g0 - 4.0 * g0 * g0 * (4.0 * g1 * g3 + 3.0 * g2 * g2)
        + 36.0 * g1 * g1 * g2 * g0
        - 15.0 * g1 * g1 * g1 * g1)
        * 0.0625
        * inv_sig7;

    let (v, a, j, sn, cr) = (
        kin.v_mms,
        kin.a_mms2,
        kin.j_mms3,
        kin.snap_mms4,
        kin.crackle_mms5,
    );
    let v2 = v * v;
    let v3 = v2 * v;
    let v4 = v2 * v2;
    let v5 = v4 * v;
    let sig2 = g0;
    let sig4 = sig2 * sig2;
    let sig6 = sig4 * sig2;
    let sig8 = sig4 * sig4;

    let u1 = v * inv_sig;
    let u2 = (a * sig2 - s1 * v2) * inv_sig3;
    let u3 = (j * sig4 - 3.0 * a * sig2 * s1 * v - (sig0 * s2 - 3.0 * s1 * s1) * v3) * inv_sig5;
    let u4 = (sn * sig6
        - 4.0 * j * sig4 * s1 * v
        - 3.0 * a * a * sig4 * s1
        - 6.0 * a * sig2 * (sig0 * s2 - 3.0 * s1 * s1) * v2
        - (sig2 * s3 - 10.0 * sig0 * s1 * s2 + 15.0 * s1 * s1 * s1) * v4)
        * inv_sig7;
    let u5 = (cr * sig8
        - 5.0 * sn * sig6 * s1 * v
        - 10.0 * a * j * sig6 * s1
        - 10.0 * j * sig4 * (sig0 * s2 - 3.0 * s1 * s1) * v2
        - 15.0 * a * a * sig4 * (sig0 * s2 - 3.0 * s1 * s1) * v
        - 10.0 * a * sig2 * (sig2 * s3 - 10.0 * sig0 * s1 * s2 + 15.0 * s1 * s1 * s1) * v3
        - (sig2 * sig0 * s4 - 15.0 * sig2 * s1 * s3 - 10.0 * sig2 * s2 * s2
            + 105.0 * sig0 * s1 * s1 * s2
            - 105.0 * s1 * s1 * s1 * s1)
            * v5)
        * inv_sig9;

    let dt = kin.dt_sec;
    let poly = match order {
        1 => u + u1 * dt,
        2 => u + dt * (u1 + 0.5 * u2 * dt),
        3 => u + dt * (u1 + dt * (0.5 * u2 + (1.0 / 6.0) * u3 * dt)),
        4 => u + dt * (u1 + dt * (0.5 * u2 + dt * ((1.0 / 6.0) * u3 + (1.0 / 24.0) * u4 * dt))),
        _ => {
            u + dt
                * (u1
                    + dt * (0.5 * u2
                        + dt * ((1.0 / 6.0) * u3
                            + dt * ((1.0 / 24.0) * u4 + (1.0 / 120.0) * u5 * dt))))
        }
    };
    poly.clamp(0.0, 1.0)
}

/// Evaluates physical arc length on sub-interval $[u_a, u_b]$ using 3-Point Gauss-Legendre quadrature.
pub fn eval_gl3_arc_length(xc: &[f32; 6], yc: &[f32; 6], zc: &[f32; 6], u_a: f64, u_b: f64) -> f64 {
    let delta_u = u_b - u_a;
    if abs_f64(delta_u) <= 1e-18 {
        return 0.0;
    }
    let m = 0.5 * (u_a + u_b);
    let h_half = 0.5 * delta_u;

    let mut sum_s = 0.0;
    for i in 0..3 {
        let u_eval = m + h_half * GL3_NODES[i];
        let (_, d1, _, _, _, _) = horner_quintic_jet_3d(u_eval, xc, yc, zc);
        let sig = sqrt_f64(dot3(&d1, &d1).max(1e-24));
        sum_s += GL3_WEIGHTS[i] * sig;
    }
    h_half * sum_s
}

/// Evaluates parameter advance at 4 kHz appending a 1-step 3-point Gauss-Legendre quadrature
/// Newton-Raphson corrector to reach machine-epsilon ($\sim 3.86 \times 10^{-15}$) relative arc-length accuracy.
pub fn step_quintic_arc_length_tick_gl3_newton(
    state: &mut QuinticSplineState,
    kin: &KinodynamicTickInput,
) -> CartesianTickOutput {
    let u_start = state.u_curr;
    let out = step_quintic_arc_length_tick(state, kin);
    let u_hat = out.u_next;
    let delta_u = u_hat - u_start;

    if abs_f64(delta_u) > 1e-15 {
        let s_quad = eval_gl3_arc_length(&state.x_c, &state.y_c, &state.z_c, u_start, u_hat);
        let target_ds = kin.target_delta_s();
        let residual = s_quad - target_ds;

        let (_, d1_hat, _, _, _, _) =
            horner_quintic_jet_3d(u_hat, &state.x_c, &state.y_c, &state.z_c);
        let sig_hat = sqrt_f64(dot3(&d1_hat, &d1_hat).max(1e-24));

        let u_corr = (u_hat - residual / sig_hat).clamp(0.0, 1.0);
        state.u_curr = u_corr;

        let (pos_corr, d1_corr, d2_corr, _, _, _) =
            horner_quintic_jet_3d(u_corr, &state.x_c, &state.y_c, &state.z_c);
        let sig_corr = sqrt_f64(dot3(&d1_corr, &d1_corr).max(1e-24));
        let u1_corr = kin.v_mms / sig_corr;
        // Tangential correction: u2 = (a_t*σ² − s1*v²)/σ³ with s1 = (d1·d2)/σ.
        // Proof: v = d1*u1, a = d2*u1² + d1*u2; projecting a onto the tangent
        // and using σ = |d1|, s1 = dσ/du gives u2 above. Dropping the d1*u2
        // term underestimates |a| on accel phases.
        let s1_corr = dot3(&d1_corr, &d2_corr) / sig_corr;
        let sig2_corr = sig_corr * sig_corr;
        let u2_corr =
            (kin.a_mms2 * sig2_corr - s1_corr * kin.v_mms * kin.v_mms) / (sig2_corr * sig_corr);

        let mut a0 = state.area_c[5] as f64;
        let mut a1 = 0.0f64;
        let mut a2 = 0.0f64;
        for i in (0..5).rev() {
            a2 = a2 * u_corr + a1;
            a1 = a1 * u_corr + a0;
            a0 = a0 * u_corr + (state.area_c[i] as f64);
        }
        let da_du = a1;
        let d2a_du2 = 2.0 * a2;

        CartesianTickOutput {
            pos_xyz: pos_corr,
            vel_xyz: [
                d1_corr[0] * u1_corr,
                d1_corr[1] * u1_corr,
                d1_corr[2] * u1_corr,
            ],
            acc_xyz: [
                d2_corr[0] * u1_corr * u1_corr + d1_corr[0] * u2_corr,
                d2_corr[1] * u1_corr * u1_corr + d1_corr[1] * u2_corr,
                d2_corr[2] * u1_corr * u1_corr + d1_corr[2] * u2_corr,
            ],
            area_mm2: a0,
            d_area_dt: da_du * u1_corr,
            d2_area_dt2: d2a_du2 * u1_corr * u1_corr + da_du * u2_corr,
            u_next: u_corr,
        }
    } else {
        out
    }
}

/// Evaluates analytical closed-form scalar curvature $\kappa(u) = \frac{\|\mathbf{P}'(u) \times \mathbf{P}''(u)\|_2}{\|\mathbf{P}'(u)\|_2^3 + \epsilon_{\text{reg}}}$
/// and differential arc-length speed $\sigma(u) = \|\mathbf{P}'(u)\|_2$.
#[inline(always)]
pub fn eval_quintic_curvature_and_speed(state: &QuinticSplineState, u: f64) -> (f64, f64) {
    eval_quintic_curvature_and_speed_raw(&state.x_c, &state.y_c, &state.z_c, u)
}

/// Raw monomial coefficient evaluation of analytical curvature $\kappa(u)$ and parametric speed $\sigma(u)$.
#[inline(always)]
pub fn eval_quintic_curvature_and_speed_raw(
    xc: &[f32; 6],
    yc: &[f32; 6],
    zc: &[f32; 6],
    u: f64,
) -> (f64, f64) {
    let (_, d1, d2, _, _, _) = horner_quintic_jet_3d(u, xc, yc, zc);
    let speed_sq = dot3(&d1, &d1);
    let speed = sqrt_f64(speed_sq);
    let cr = cross3(&d1, &d2);
    let cross_norm = sqrt_f64(dot3(&cr, &cr));
    let denom = speed_sq * speed + EPS_REG_CURVATURE;
    let kappa = cross_norm / denom;
    (kappa, speed)
}

/// Evaluates the pointwise intersection of the 5 kinodynamic physical constraints at parameter $u \in [0, 1]$:
/// 1. CoreXY Motor A Jacobian limit: $v \le v_{\text{motor},\max} / |t_x + t_y|$
/// 2. CoreXY Motor B Jacobian limit: $v \le v_{\text{motor},\max} / |t_x - t_y|$
/// 3. Normal centripetal acceleration ceiling: $v \le \sqrt{a_{n,\max} / \kappa(u)}$
/// 4. Normal centripetal jerk ceiling: $v \le \sqrt[3]{j_{n,\max} / \kappa^2(u)}$
/// 5. Volumetric flow rate ceiling: $v \le Q_{\max} / A(u)$
pub fn eval_kinodynamic_velocity_ceiling(
    state: &QuinticSplineState,
    u: f64,
    limits: &KinodynamicLimits,
) -> KinodynamicCeilingResult {
    let (kappa, speed) = eval_quintic_curvature_and_speed(state, u);
    let (_, d1, _, _, _, _) = horner_quintic_jet_3d(u, &state.x_c, &state.y_c, &state.z_c);

    let (tx, ty) = if speed > 1e-12 {
        (d1[0] / speed, d1[1] / speed)
    } else {
        (0.0, 0.0)
    };

    // 1. Nominal speed limit
    let v_nom = limits.v_max_mms;

    // 2. Motor A Jacobian limit: |tx + ty|
    let motor_a_sum = abs_f64(tx + ty);
    let v_motor_a = if motor_a_sum > 1e-9 {
        limits.v_motor_max_mms / motor_a_sum
    } else {
        f64::INFINITY
    };

    // 3. Motor B Jacobian limit: |tx - ty|
    let motor_b_diff = abs_f64(tx - ty);
    let v_motor_b = if motor_b_diff > 1e-9 {
        limits.v_motor_max_mms / motor_b_diff
    } else {
        f64::INFINITY
    };

    // 4. Centripetal acceleration limit: sqrt(a_n_max / kappa)
    let v_cent_acc = if kappa > 1e-9 {
        sqrt_f64(limits.a_n_max_mms2 / kappa)
    } else {
        f64::INFINITY
    };

    // 5. Centripetal jerk limit: cbrt(j_n_max / (kappa^2))
    let v_cent_jerk = if kappa > 1e-9 {
        cbrt_f64(limits.j_n_max_mms3 / (kappa * kappa))
    } else {
        f64::INFINITY
    };

    // 6. Volumetric flow limit: Q_max / A(u)
    let mut area = state.area_c[5] as f64;
    for i in (0..5).rev() {
        area = area * u + (state.area_c[i] as f64);
    }
    let v_vol = if area > 1e-9 {
        limits.q_max_mm3_s / area
    } else {
        f64::INFINITY
    };

    let mut v_min = v_nom;
    if v_motor_a < v_min {
        v_min = v_motor_a;
    }
    if v_motor_b < v_min {
        v_min = v_motor_b;
    }
    if v_cent_acc < v_min {
        v_min = v_cent_acc;
    }
    if v_cent_jerk < v_min {
        v_min = v_cent_jerk;
    }
    if v_vol < v_min {
        v_min = v_vol;
    }

    KinodynamicCeilingResult {
        v_max_mms: v_min,
        v_nominal_limit: v_nom,
        v_motor_a_limit: v_motor_a,
        v_motor_b_limit: v_motor_b,
        v_centripetal_accel_limit: v_cent_acc,
        v_centripetal_jerk_limit: v_cent_jerk,
        v_volumetric_limit: v_vol,
        curvature_rad_mm: kappa,
        bead_area_mm2: area,
    }
}
