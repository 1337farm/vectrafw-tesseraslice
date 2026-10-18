//! $C^4$-Continuous Quintic B-Spline Evaluator & Sliding Window Generator.
//!
//! Evaluates binary `VectraIrQuinticSplinePacket` polynomials directly on Core 1 at
//! $4.0\text{ kHz}$ ($250\ \mu\text{s}$ ticks) and populates the 129-tick non-causal lookahead
//! sliding window for `ProactiveKinodynamicController`.

use crate::proactive_controller::{TrajectoryTick, Vec2i64, FULL_WINDOW};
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
