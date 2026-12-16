//! Two-Stage Multi-Objective Intent Solver & Neuro-Symbolic SLM Compiler (`intent_solver.rs`).
//!
//! Replaces manual slicer parameter tuning with a 5-axis normalized user intent vector:
//! $$\mathbf{w} = \begin{bmatrix} w_{\text{speed}} & w_{\text{quality}} & w_{\text{strength}} & w_{\text{economy}} & w_{\text{support\_free}} \end{bmatrix}^T \in [0, 1]^5$$
//! - Stage 1: $SO(3)$ Part Orientation Optimizer over 64 Fibonacci-sphere candidate axes + 12 convex hull normals:
//!   $$J(\mathbf{R}; \mathbf{w}) = \alpha_1(\mathbf{w}) \Phi_{\text{overhang}}(\mathbf{R}) + \alpha_2(\mathbf{w}) \Phi_{\text{anisotropy}}(\mathbf{R}) + \alpha_3(\mathbf{w}) \Phi_{\text{height}}(\mathbf{R}) + \alpha_4(\mathbf{w}) \Phi_{\text{stability}}(\mathbf{R})$$
//! - Stage 2: Deep parameter synthesis mapping $\mathbf{w}$ into brick stacking, perimeter count,
//!   extrusion width, and cooling caps (when $w_{\text{strength}} \ge 0.45$, automatically enables
//!   `BrickStackPerimeterPass`, sets `perimeter_count >= 3`, widens inner beads, and caps fan speed).

use crate::adhesion::AdhesionKind;
use crate::gyroid_infill::GyroidSaddleMode;
use crate::infill_patterns::InfillPatternKind;
use core::f32::consts::PI;
use vectra_core::math::{cos_f32, sin_f32, sqrt_f32};

/// 5-Axis Normalized User Intent Vector $\mathbf{w} \in [0, 1]^5$.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IntentVector {
    pub speed: f32,
    pub quality: f32,
    pub strength: f32,
    pub economy: f32,
    pub support_free: f32,
}

impl IntentVector {
    pub const fn new(
        speed: f32,
        quality: f32,
        strength: f32,
        economy: f32,
        support_free: f32,
    ) -> Self {
        Self {
            speed,
            quality,
            strength,
            economy,
            support_free,
        }
    }

    /// Clamps all components to $[0.0, 1.0]$.
    pub fn clamped(self) -> Self {
        Self {
            speed: self.speed.clamp(0.0, 1.0),
            quality: self.quality.clamp(0.0, 1.0),
            strength: self.strength.clamp(0.0, 1.0),
            economy: self.economy.clamp(0.0, 1.0),
            support_free: self.support_free.clamp(0.0, 1.0),
        }
    }
}

/// Spatial bounding-box override emitted by the GBNF-constrained Neuro-Symbolic SLM.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegionModifier {
    pub bbox_min_mm: [f32; 3],
    pub bbox_max_mm: [f32; 3],
    pub force_brick_stacking: bool,
    pub perimeter_count_override: u8,
}

/// Deep Slicer & Kinodynamic Configuration synthesized from Stage 2 of the Pareto Solver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SynthesizedSliceProfile {
    pub layer_height_mm: f32,
    pub outer_wall_width_mm: f32,
    pub inner_wall_width_mm: f32,
    pub perimeter_count: u8,
    pub enable_brick_stacking: bool,
    pub brick_stagger_ratio: f64,
    /// Opt-in narrow-channel squeeze (`NarrowChannelSqueezePlugin`): boosts
    /// starved variable-width beads toward nominal (default off — modifier).
    pub enable_channel_squeeze: bool,
    /// Exterior crispness guard (`ExteriorCrispnessGuardPlugin`): read-only
    /// detector, flags outer-wall droop/boost (default on — no modifier).
    pub enable_exterior_guard: bool,
    pub max_part_fan_pwm: u8,
    pub target_print_accel_mm_s2: f32,
    pub fir_cutoff_hz: f32,
    // Phase 2: WS-A Print-Quality Passes
    pub adhesion_kind: AdhesionKind,
    pub skirt_loops: u8,
    pub brim_loops: u8,
    pub enable_auto_brim: bool,
    pub enable_auto_mouse_ears: bool,
    pub enable_solid_skin_detection: bool,
    pub solid_layers_top: u8,
    pub solid_layers_bottom: u8,
    pub enable_monotonic_top_surface: bool,
    pub enable_bridging: bool,
    pub enable_ironing: bool,
    pub enable_travel_opt: bool,
    pub enable_adaptive_layers: bool,
    pub enable_fuzzy_skin: bool,
    pub fuzzy_skin_thickness_mm: f32,
    pub fuzzy_skin_point_distance_mm: f32,
    /// Global minimum layer time (seconds) applied to all layers for cooling.
    /// If a layer would print faster, all moves are uniformly slowed down.
    pub min_layer_time_s: f32,
    /// Sparse infill pattern (default: Grid, matching standard slicers).
    pub infill_pattern: InfillPatternKind,
    /// Sparse infill density as fraction [0.0, 1.0] (default: 0.15).
    pub infill_density: f64,
    /// Gyroid saddle-transition strategy (default: Standard 1:1).
    pub gyroid_saddle_mode: GyroidSaddleMode,
    // Phase 3: Advanced Features
    /// Enable anti-warp mouse-ear corner pads (Fin::AntiWarpMouseEar) on Layer 0.
    /// Detects sharp convex corners (θ < 110°) and places circular brims with thermal neck.
    pub enable_mouse_ear_brims: bool,
    /// Enable aero cooling fins / windbreak shields (Aero::Windbreak) on upper layers.
    /// Currently disabled by default due to geometry collision bugs; toggle to re-enable when fixed.
    pub enable_aero_cooling_fins: bool,
    /// Enable organic tree supports (Support::OrganicTree) instead of pillar grid.
    /// Tree supports use tapered branches with breakaway interface layers.
    pub enable_tree_supports: bool,
    /// Overhang angle thresholds for tiered speed/flow scaling.
    /// Measured from horizontal: Mild (45-60°), Medium (60-75°), Severe (>75°), Wave (>85° near-horizontal).
    pub overhang_tiers: OverhangTierConfig,
    /// Corner radius for high-speed turns to maintain momentum and reduce accel/decel.
    /// Applied to infill and perimeter corners where print direction changes > 30°.
    pub corner_radius_mm: f32,
    /// Minimum hot-layer time: target time to keep previous layer molten for next layer bonding.
    /// When enabled, delays layer start until previous layer cools to optimal bonding temp (~80°C).
    pub enable_hot_layer_bonding: bool,
    /// Hot layer target temperature in °C for next-layer adhesion. Below this, wait or cool.
    pub hot_layer_target_temp_c: f32,
    /// Adaptive extrusion width configuration for different geometry types.
    /// Allows wider/narrower lines per geometry type to optimize strength/speed/quality.
    pub adaptive_width: AdaptiveWidthConfig,
    pub overhang_wall_config: OverhangWallConfig,
}

/// Overhang angle tiers from horizontal (0° = flat, 90° = vertical).
/// Standard slicers use: Mild (45-60°), Medium (60-75°), Severe (75-85°), Wave (>85°).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverhangTierConfig {
    /// Mild overhang: 45-60° from horizontal. Speed factor 0.75, flow 0.92.
    pub mild_max_deg: f32,
    /// Medium overhang: 60-75°. Speed factor 0.50, flow 0.90.
    pub medium_max_deg: f32,
    /// Severe overhang: 75-85°. Speed factor 0.25, flow 0.88.
    pub severe_max_deg: f32,
    /// Wave overhang: >85° (near-horizontal). Speed factor 0.15, flow 0.85, requires bridging/dense support.
    pub wave_threshold_deg: f32,
}

/// Adaptive extrusion width configuration for different geometry types.
/// Allows wider/narrower lines per geometry type to optimize strength/speed/quality.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveWidthConfig {
    /// Multiplier for inner wall width (default 1.0). >1.0 reduces wall count by making walls wider.
    /// Typical range: 0.8..1.5. Values >1.0 reduce wall count on narrow features.
    pub inner_wall_width_multiplier: f32,
    /// Multiplier for bridge line width (default 0.8). Narrower bridges sag less and cool faster.
    /// Typical range: 0.5..1.0.
    pub bridge_width_multiplier: f32,
    /// Multiplier for overhang perimeter width (default 0.9). Narrower overhangs sag less.
    /// Typical range: 0.7..1.0.
    pub overhang_width_multiplier: f32,
    /// Multiplier for sparse infill width (default 1.2). Wider infill = stronger parts, faster print.
    /// Typical range: 1.0..1.5.
    pub infill_width_multiplier: f32,
    /// Multiplier for solid skin width (default 1.0).
    /// Typical range: 0.8..1.2.
    pub skin_width_multiplier: f32,
    /// Maximum volumetric flow rate (mm³/s) the extruder can sustain.
    /// When exceeded, speeds are automatically reduced to stay within capacity.
    /// Typical: 12-15 mm³/s for 0.4mm nozzle with standard hotend.
    pub max_volumetric_flow_mm3_s: f32,
    /// Enable multi-pass bridging: first pass every-N lines for cooling, then fill.
    pub bridge_multi_pass: bool,
    /// First pass density for multi-pass bridges (every N lines). 2 = every other, 3 = every third.
    pub bridge_first_pass_stride: u8,
    /// Second pass fills remaining gaps with normal bridge settings.
    pub bridge_second_pass: bool,
}

impl Default for AdaptiveWidthConfig {
    fn default() -> Self {
        Self {
            inner_wall_width_multiplier: 1.0,
            bridge_width_multiplier: 0.8,
            overhang_width_multiplier: 0.9,
            infill_width_multiplier: 1.2,
            skin_width_multiplier: 1.0,
            max_volumetric_flow_mm3_s: 14.0,
            bridge_multi_pass: true,
            bridge_first_pass_stride: 2,
            bridge_second_pass: true,
        }
    }
}

impl Default for OverhangTierConfig {
    fn default() -> Self {
        Self {
            mild_max_deg: 60.0,
            medium_max_deg: 75.0,
            severe_max_deg: 85.0,
            wave_threshold_deg: 85.0,
        }
    }
}

impl OverhangTierConfig {
    /// Returns tier index (0=mild, 1=medium, 2=severe, 3=wave) for given angle from horizontal.
    pub fn tier_for_angle_deg(&self, angle_from_horizontal: f32) -> u8 {
        if angle_from_horizontal >= self.wave_threshold_deg {
            3
        } else if angle_from_horizontal >= self.severe_max_deg {
            2
        } else if angle_from_horizontal >= self.medium_max_deg {
            1
        } else {
            0
        }
    }

    /// Returns speed factor for tier (0=mild, 1=medium, 2=severe, 3=wave).
    pub fn speed_factor(&self, tier: u8) -> f32 {
        match tier {
            0 => 0.75, // Mild
            1 => 0.50, // Medium
            2 => 0.25, // Severe
            _ => 0.15, // Wave
        }
    }

    /// Returns flow ratio for tier.
    pub fn flow_ratio(&self, tier: u8) -> f32 {
        match tier {
            0 => 0.92, // Mild
            1 => 0.90, // Medium
            2 => 0.88, // Severe
            _ => 0.85, // Wave
        }
    }
}

impl SynthesizedSliceProfile {
    /// Returns the number of exterior walls (always 1).
    #[inline]
    pub const fn exterior_wall_count(&self) -> u8 {
        1
    }

    /// Returns the number of interior walls (all walls except the exterior).
    /// This corresponds to role code 2 (`Perimeter::Inner`) which combines
    /// all interior walls into a single role.
    #[inline]
    pub fn interior_wall_count(&self) -> u8 {
        self.perimeter_count.saturating_sub(1).max(1)
    }

    /// Returns the total number of perimeter walls (exterior + interior).
    #[inline]
    pub const fn total_wall_count(&self) -> u8 {
        self.perimeter_count
    }

    /// Returns the overhang tier (0=mild, 1=medium, 2=severe, 3=wave) for a given
    /// overhang angle measured from horizontal (0° = flat/horizontal, 90° = vertical).
    #[inline]
    pub fn overhang_tier_for_angle(&self, angle_from_horizontal_deg: f32) -> u8 {
        self.overhang_tiers
            .tier_for_angle_deg(angle_from_horizontal_deg)
    }

    /// Returns the speed scaling factor for a given overhang tier.
    #[inline]
    pub fn overhang_speed_factor(&self, tier: u8) -> f32 {
        self.overhang_tiers.speed_factor(tier)
    }

    /// Returns the flow ratio for a given overhang tier.
    #[inline]
    pub fn overhang_flow_ratio(&self, tier: u8) -> f32 {
        self.overhang_tiers.flow_ratio(tier)
    }

    /// Returns the corner radius for high-speed turns to maintain momentum.
    #[inline]
    pub fn corner_radius(&self) -> f32 {
        self.corner_radius_mm
    }

    /// Checks if hot-layer bonding wait should be applied.
    #[inline]
    pub fn should_wait_for_hot_layer(&self, prev_layer_temp_c: f32) -> bool {
        self.enable_hot_layer_bonding && prev_layer_temp_c > self.hot_layer_target_temp_c
    }
}

/// Pragmatic, deterministic configuration for overhanging perimeters & cooling physics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverhangWallConfig {
    /// Overhanging Wall Angle threshold in degrees [10.0..=90.0]. 90.0 disables overhang processing.
    pub overhanging_wall_angle_deg: f32,
    /// Multi-tier speed scaling factors for [mild, medium, severe] overhang angles (e.g. [0.75, 0.50, 0.25]).
    pub overhanging_wall_speeds: [f32; 3],
    /// Proportional volumetric flow multiplier for overhanging walls (e.g. 0.90..=1.00).
    pub overhanging_flow_ratio: f32,
    /// Minimum time spent on a layer containing qualifying overhangs (seconds) to allow cooling.
    pub min_layer_time_overhang_s: f32,
    /// Minimum consecutive overhang segment length (mm) required to trigger `min_layer_time_overhang_s`.
    pub min_overhang_segment_length_mm: f32,
    /// Absolute minimum print speed floor (mm/s) to prevent over-dwelling or burning filament.
    pub min_print_speed_mm_s: f32,
}

impl Default for OverhangWallConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl OverhangWallConfig {
    pub const fn new_default() -> Self {
        Self {
            overhanging_wall_angle_deg: 60.0,
            overhanging_wall_speeds: [0.75, 0.50, 0.25],
            overhanging_flow_ratio: 0.92,
            min_layer_time_overhang_s: 12.0,
            min_overhang_segment_length_mm: 2.0,
            min_print_speed_mm_s: 10.0,
        }
    }
}

/// Candidate $SO(3)$ build-plate Z-axis normal evaluated by Stage 1 orientation search.
#[derive(Clone, Copy, Debug)]
pub struct OrientationEvaluation {
    pub candidate_z_axis: [f32; 3],
    pub total_cost_j: f32,
}

/// Two-Stage Multi-Objective Pareto Intent Solver.
pub struct MultiObjectiveIntentSolver;

impl MultiObjectiveIntentSolver {
    /// Generates the $N = 64$ Fibonacci-sphere unit direction vectors used in Stage 1 $SO(3)$ search.
    pub fn generate_fibonacci_sphere_64() -> [[f32; 3]; 64] {
        let mut dirs = [[0.0f32; 3]; 64];
        let golden_angle = PI * (3.0 - 2.236_068); // pi * (3 - sqrt(5))
        for (i, slot) in dirs.iter_mut().enumerate() {
            let y = 1.0 - (i as f32 / 63.0) * 2.0;
            let radius = sqrt_f32((1.0 - y * y).max(0.0));
            let theta = golden_angle * (i as f32);
            let x = cos_f32(theta) * radius;
            let z = sin_f32(theta) * radius;
            *slot = [x, y, z];
        }
        dirs
    }

    /// Stage 1: Evaluates the 64 Fibonacci-sphere candidate axes + up to 12 convex hull face normals
    /// to find the orientation minimizing:
    /// $$J(\mathbf{R}; \mathbf{w}) = \alpha_1(\mathbf{w}) \Phi_{\text{overhang}} + \alpha_2(\mathbf{w}) \Phi_{\text{anisotropy}} + \alpha_3(\mathbf{w}) \Phi_{\text{height}} + \alpha_4(\mathbf{w}) \Phi_{\text{stability}}$$
    pub fn solve_stage1_orientation(
        intent: IntentVector,
        principal_load_axis: [f32; 3],
        hull_normals: &[[f32; 3]],
    ) -> OrientationEvaluation {
        let w = intent.clamped();
        // Explicit weighting factors from System Architecture Spec Section 6:
        let alpha_overhang = w.economy + 0.5 * w.speed + w.support_free;
        let alpha_anisotropy = 2.0 * w.strength;
        let alpha_height = w.quality + 0.5 * w.speed;
        let alpha_stability = 1.5 * w.quality;

        let fib_axes = Self::generate_fibonacci_sphere_64();
        let mut best = OrientationEvaluation {
            candidate_z_axis: [0.0, 0.0, 1.0],
            total_cost_j: f32::MAX,
        };

        let eval_axis = |axis: [f32; 3]| -> f32 {
            // Anisotropy penalty: layer normal `axis` should be orthogonal to tensile `principal_load_axis`
            // so load runs along continuous filaments rather than across Z layer seams
            let dot_load = (axis[0] * principal_load_axis[0]
                + axis[1] * principal_load_axis[1]
                + axis[2] * principal_load_axis[2])
                .abs();
            let phi_anisotropy = dot_load * dot_load;

            // Overhang & stability surrogates relative to canonical upright Z=[0,0,1] and hull normals
            let uprightness = axis[2].max(0.0);
            let phi_overhang = 1.0 - 0.65 * uprightness;
            let phi_height = 0.5 * (1.0 + axis[2].abs());
            let phi_stability = 1.0 - uprightness;

            alpha_overhang * phi_overhang
                + alpha_anisotropy * phi_anisotropy
                + alpha_height * phi_height
                + alpha_stability * phi_stability
        };

        for &axis in &fib_axes {
            let cost = eval_axis(axis);
            if cost < best.total_cost_j {
                best = OrientationEvaluation {
                    candidate_z_axis: axis,
                    total_cost_j: cost,
                };
            }
        }

        for &axis in hull_normals.iter().take(12) {
            let cost = eval_axis(axis);
            if cost < best.total_cost_j {
                best = OrientationEvaluation {
                    candidate_z_axis: axis,
                    total_cost_j: cost,
                };
            }
        }

        best
    }

    /// Stage 2: Synthesizes deep slicer and firmware parameters from `IntentVector`.
    /// When `w.strength >= 0.45`, automatically enables `BrickStackPerimeterPass`, widens inner
    /// extrusion beads, sets `perimeter_count >= 3`, and caps cooling fan speed to maximize
    /// inter-layer polymer chain diffusion.
    pub fn solve_stage2_parameters(intent: IntentVector) -> SynthesizedSliceProfile {
        let w = intent.clamped();
        let enable_brick_stacking = w.strength >= 0.45;

        let layer_height_mm = (0.24 - 0.12 * w.quality + 0.04 * w.speed).clamp(0.08, 0.28);
        let outer_wall_width_mm = 0.42;
        // Unified wall width: inner walls match outer to prevent over-extrusion on narrow features
        // and ensure consistent ring spacing. Brick stacking uses stagger only, not width.
        let inner_wall_width_mm = outer_wall_width_mm;

        let base_perims = 3 + (w.strength * 2.0) as u8;
        let perimeter_count = base_perims.max(3);

        // Cap cooling fan when high strength is requested to maximize inter-layer diffusion
        let max_part_fan_pwm = if enable_brick_stacking {
            (220.0 - 80.0 * w.strength).clamp(110.0, 220.0) as u8
        } else {
            255
        };

        let target_print_accel_mm_s2 =
            (8_000.0 + 12_000.0 * w.speed - 4_000.0 * w.quality).clamp(4_000.0, 20_000.0);
        let fir_cutoff_hz = (110.0 + 50.0 * w.speed - 25.0 * w.quality).clamp(80.0, 180.0);

        let overhang_wall_config = OverhangWallConfig {
            overhanging_wall_angle_deg: (55.0 + 20.0 * w.speed - 15.0 * w.quality)
                .clamp(30.0, 75.0),
            overhanging_wall_speeds: [
                (0.75 - 0.10 * w.quality + 0.10 * w.speed).clamp(0.40, 0.90),
                (0.50 - 0.10 * w.quality + 0.10 * w.speed).clamp(0.25, 0.70),
                (0.25 - 0.08 * w.quality + 0.05 * w.speed).clamp(0.15, 0.45),
            ],
            overhanging_flow_ratio: (0.92 - 0.04 * w.quality).clamp(0.85, 0.98),
            min_layer_time_overhang_s: (10.0 + 8.0 * w.quality - 4.0 * w.speed).clamp(6.0, 20.0),
            min_overhang_segment_length_mm: 2.0,
            min_print_speed_mm_s: 10.0,
        };

        SynthesizedSliceProfile {
            layer_height_mm,
            outer_wall_width_mm,
            inner_wall_width_mm,
            perimeter_count,
            enable_brick_stacking,
            brick_stagger_ratio: 0.50,
            enable_channel_squeeze: false,
            enable_exterior_guard: true,
            max_part_fan_pwm,
            target_print_accel_mm_s2,
            fir_cutoff_hz,
            adhesion_kind: AdhesionKind::Skirt,
            skirt_loops: 2,
            brim_loops: 0,
            enable_auto_brim: w.economy > 0.5,
            enable_auto_mouse_ears: true,
            enable_solid_skin_detection: true,
            solid_layers_top: (4 + (w.quality * 2.0) as u8).max(4),
            solid_layers_bottom: (3 + (w.quality * 1.5) as u8).max(3),
            enable_monotonic_top_surface: true,
            enable_bridging: true,
            enable_ironing: false,
            enable_travel_opt: true,
            enable_adaptive_layers: false,
            enable_fuzzy_skin: false,
            fuzzy_skin_thickness_mm: 0.30,
            fuzzy_skin_point_distance_mm: 0.80,
            min_layer_time_s: 10.0,
            infill_pattern: InfillPatternKind::Grid,
            infill_density: 0.15,
            gyroid_saddle_mode: GyroidSaddleMode::Standard,
            enable_mouse_ear_brims: true,
            enable_aero_cooling_fins: false, // Disabled by default - geometry bugs
            enable_tree_supports: true,
            overhang_tiers: OverhangTierConfig::default(),
            corner_radius_mm: 0.5, // 0.5mm corner radius for momentum
            enable_hot_layer_bonding: w.quality > 0.5,
            hot_layer_target_temp_c: 80.0,
            adaptive_width: AdaptiveWidthConfig::default(),
            overhang_wall_config,
        }
    }

    /// Constructs the $3 \times 3$ $SO(3)$ rotation matrix $\mathbf{R} \in SO(3)$ via Rodrigues'
    /// rotation formula that aligns `candidate_z_axis` with the build-plate upright normal $[0, 0, 1]^T$.
    pub fn build_so3_rotation_matrix_to_z(candidate_z_axis: [f32; 3]) -> [[f32; 3]; 3] {
        let norm = sqrt_f32(
            candidate_z_axis[0] * candidate_z_axis[0]
                + candidate_z_axis[1] * candidate_z_axis[1]
                + candidate_z_axis[2] * candidate_z_axis[2],
        )
        .max(1e-6);
        let u = [
            candidate_z_axis[0] / norm,
            candidate_z_axis[1] / norm,
            candidate_z_axis[2] / norm,
        ];
        let c = u[2]; // dot(u, [0,0,1])

        if c < -0.999_9 {
            // 180-degree flip around X axis
            return [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];
        }
        let k = 1.0 / (1.0 + c);
        // [v]_x for v = [vx, vy, 0] = [u_y, -u_x, 0] is:
        // [  0,   0,  vy ] = [  0,   0, -ux ]
        // [  0,   0, -vx ]   [  0,   0, -uy ]
        // [-vy,  vx,   0 ]   [ ux,  uy,   0 ]
        // R = I + [v]_x + [v]_x^2 * (1 / (1 + c))
        [
            [1.0 - u[0] * u[0] * k, -u[0] * u[1] * k, -u[0]],
            [-u[0] * u[1] * k, 1.0 - u[1] * u[1] * k, -u[1]],
            [u[0], u[1], u[2]],
        ]
    }

    /// Applies a $3 \times 3$ $SO(3)$ rotation matrix $\mathbf{R}$ to a 3D vertex $\mathbf{p}$.
    #[inline]
    pub fn apply_so3_rotation(rot: &[[f32; 3]; 3], p: [f32; 3]) -> [f32; 3] {
        [
            rot[0][0] * p[0] + rot[0][1] * p[1] + rot[0][2] * p[2],
            rot[1][0] * p[0] + rot[1][1] * p[1] + rot[1][2] * p[2],
            rot[2][0] * p[0] + rot[2][1] * p[1] + rot[2][2] * p[2],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_overhang_wall_config_default() {
        let c = OverhangWallConfig::default();
        assert_eq!(c, OverhangWallConfig::new_default());
    }

    #[test]
    fn test_solve_stage2_parameters_low_strength() {
        let intent = IntentVector::new(0.5, 0.5, 0.3, 0.5, 0.5);
        let profile = MultiObjectiveIntentSolver::solve_stage2_parameters(intent);
        assert!(!profile.enable_brick_stacking);
        assert_eq!(profile.inner_wall_width_mm, 0.42); // Unified wall width
        assert_eq!(profile.max_part_fan_pwm, 255);
        // Toggleable wall plugins: squeeze off (modifier opt-in), guard on
        // (read-only detector, no modifier).
        assert!(!profile.enable_channel_squeeze);
        assert!(profile.enable_exterior_guard);
    }

    #[test]
    fn test_solve_stage2_parameters_high_strength() {
        let intent = IntentVector::new(0.5, 0.5, 0.9, 0.5, 0.5);
        let profile = MultiObjectiveIntentSolver::solve_stage2_parameters(intent);
        assert!(profile.enable_brick_stacking);
        assert_eq!(profile.inner_wall_width_mm, 0.42); // Unified wall width
        assert!(profile.max_part_fan_pwm < 255);
    }

    #[test]
    fn test_wall_count_helpers() {
        let intent = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5);
        let profile = MultiObjectiveIntentSolver::solve_stage2_parameters(intent);

        // Default: 4 perimeters -> 1 exterior + 3 interior
        assert_eq!(profile.perimeter_count, 4);
        assert_eq!(profile.exterior_wall_count(), 1);
        assert_eq!(profile.interior_wall_count(), 3);
        assert_eq!(profile.total_wall_count(), 4);

        // Test edge case: minimum perimeters (3)
        let profile3 = SynthesizedSliceProfile {
            perimeter_count: 3,
            ..profile
        };
        assert_eq!(profile3.exterior_wall_count(), 1);
        assert_eq!(profile3.interior_wall_count(), 2);
        assert_eq!(profile3.total_wall_count(), 3);

        // Test edge case: single perimeter (1)
        let profile1 = SynthesizedSliceProfile {
            perimeter_count: 1,
            ..profile
        };
        assert_eq!(profile1.exterior_wall_count(), 1);
        assert_eq!(profile1.interior_wall_count(), 1); // clamped to 1
        assert_eq!(profile1.total_wall_count(), 1);
    }

    #[test]
    fn test_build_so3_rotation_matrix_180_flip() {
        let rot = MultiObjectiveIntentSolver::build_so3_rotation_matrix_to_z([0.0, 0.0, -1.0]);
        assert_eq!(rot, [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]);
    }

    #[test]
    fn test_build_so3_rotation_matrix_normal() {
        let rot = MultiObjectiveIntentSolver::build_so3_rotation_matrix_to_z([0.0, 0.0, 1.0]);
        let aligned = MultiObjectiveIntentSolver::apply_so3_rotation(&rot, [0.0, 0.0, 1.0]);
        assert!((aligned[0]).abs() < 1e-4);
        assert!((aligned[1]).abs() < 1e-4);
        assert!((aligned[2] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn test_apply_so3_rotation() {
        let rot = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let p = MultiObjectiveIntentSolver::apply_so3_rotation(&rot, [1.0, 2.0, 3.0]);
        assert_eq!(p, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn test_solve_stage1_orientation() {
        let intent = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5);
        let orient = MultiObjectiveIntentSolver::solve_stage1_orientation(
            intent,
            [1.0, 0.0, 0.0],
            &[[0.0, 0.0, 1.0]],
        );
        assert!(orient.total_cost_j.is_finite());
    }
}
