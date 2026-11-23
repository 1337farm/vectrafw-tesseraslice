//! Kinodynamic Print Time, Filament Usage, and Cost Estimator (`estimator.rs`).
//!
//! Evaluates total print duration with trapezoidal acceleration/deceleration profiling
//! and junction approximation, alongside volumetric filament consumption (length, mass, cost).
//! Accepts sliced bead component streams (`ExtrusionBeadComponent` / `LayerBeads`).
//!
//! Pure `#![no_std]` compliant, using `vectra_core::math::*` for all kinematic floating-point calculations.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;
use tessera_slicer::ecs_world::ExtrusionBeadComponent;
use vectra_core::math::{sqrt_f64, PI};

/// Per-layer container of extrusion beads.
#[derive(Clone, Debug)]
pub struct LayerBeads {
    pub layer_index: u32,
    pub z_mm: f64,
    pub beads: Vec<ExtrusionBeadComponent>,
}

/// Physical and kinematic parameters for print time and material estimation.
#[derive(Clone, Debug)]
pub struct PrintEstimatorConfig {
    /// Maximum print acceleration ($a_{\text{max}}$) in $\text{mm/s}^2$.
    pub accel_limit_mms2: f64,
    /// Maximum kinematics feedrate ceiling ($v_{\text{max}}$) in $\text{mm/s}$.
    pub max_feedrate_mms: f64,
    /// Default rapid travel feedrate in $\text{mm/s}$.
    pub default_travel_mms: f64,
    /// Default perimeter extrusion feedrate in $\text{mm/s}$.
    pub default_print_mms: f64,
    /// Raw filament spool diameter in $\text{mm}$ (nominal 1.75 mm).
    pub filament_diameter_mm: f64,
    /// Filament material density in $\text{g/cm}^3$ (e.g. 1.24 for PLA, 1.27 for PETG, 1.04 for ABS).
    pub filament_density_g_cm3: f64,
    /// Filament material purchase cost per kilogram in monetary units.
    pub filament_cost_per_kg: f64,
    /// Corner junction speed deviation tolerance in millimeters.
    pub junction_deviation_mm: f64,
}

impl Default for PrintEstimatorConfig {
    fn default() -> Self {
        Self {
            accel_limit_mms2: 5000.0,
            max_feedrate_mms: 300.0,
            default_travel_mms: 300.0,
            default_print_mms: 150.0,
            filament_diameter_mm: 1.75,
            filament_density_g_cm3: 1.24, // Standard PLA
            filament_cost_per_kg: 20.0,   // $20 / kg
            junction_deviation_mm: 0.05,
        }
    }
}

/// Comprehensive print time, material usage, and financial cost estimate report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintEstimate {
    /// Total print execution duration in seconds.
    pub total_time_s: f64,
    /// Total raw filament length consumed in millimeters.
    pub filament_length_mm: f64,
    /// Total volumetric material consumed in cubic centimeters ($\text{cm}^3$).
    pub filament_volume_cm3: f64,
    /// Total filament mass consumed in grams ($g$).
    pub filament_mass_g: f64,
    /// Total financial cost in monetary units.
    pub filament_cost: f64,
    /// Total number of sliced layers processed.
    pub layer_count: u32,
}

/// Linear motion segment for kinematic trapezoid time estimation.
#[derive(Clone, Copy, Debug)]
struct MoveSegment {
    dx: f64,
    dy: f64,
    dz: f64,
    length_mm: f64,
    feedrate_mms: f64,
    is_extruding: bool,
    extruded_filament_mm: f64,
}

/// Kinodynamic estimator computing accurate trapezoidal move durations and material usage.
pub struct PrintEstimator {
    pub config: PrintEstimatorConfig,
}

impl Default for PrintEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl PrintEstimator {
    /// Constructs a `PrintEstimator` with standard Flashforge AD5M PLA defaults.
    pub fn new() -> Self {
        Self {
            config: PrintEstimatorConfig::default(),
        }
    }

    /// Constructs a `PrintEstimator` with custom kinematics and material properties.
    pub fn with_config(config: PrintEstimatorConfig) -> Self {
        Self { config }
    }

    /// Nominal cross-sectional area of unextruded filament spool ($\pi r^2$) in $\text{mm}^2$.
    #[inline]
    pub fn filament_cross_section_mm2(&self) -> f64 {
        let r = self.config.filament_diameter_mm * 0.5;
        (PI as f64) * r * r
    }

    /// Computes analytic duration for an isolated single move starting and ending at zero velocity.
    ///
    /// For a long move ($d \ge v^2 / a$):
    /// $$t = \frac{d}{v} + \frac{v}{a}$$
    /// For a short triangular move ($d < v^2 / a$):
    /// $$t = 2 \sqrt{\frac{d}{a}}$$
    pub fn calculate_analytic_isolated_move_time(
        distance_mm: f64,
        feedrate_mms: f64,
        accel_mms2: f64,
    ) -> f64 {
        if !distance_mm.is_finite()
            || !feedrate_mms.is_finite()
            || !accel_mms2.is_finite()
            || distance_mm <= 0.0
            || feedrate_mms <= 0.0
            || accel_mms2 <= 0.0
        {
            return 0.0;
        }
        let d_ramp = (feedrate_mms * feedrate_mms) / accel_mms2;
        if distance_mm >= d_ramp {
            distance_mm / feedrate_mms + feedrate_mms / accel_mms2
        } else {
            2.0 * sqrt_f64(distance_mm / accel_mms2)
        }
    }

    /// Estimates print time and material usage from a sequence of `LayerBeads`.
    pub fn estimate_beads(&self, layers: &[LayerBeads]) -> PrintEstimate {
        let mut segments = Vec::new();
        let fil_area = self.filament_cross_section_mm2();
        let mut cur_x = 0.0;
        let mut cur_y = 0.0;
        let mut cur_z = 0.0;

        for layer in layers {
            let z = layer.z_mm;
            for bead in &layer.beads {
                if bead.vertices.is_empty() {
                    continue;
                }

                let v0 = &bead.vertices[0];
                let travel_dist = sqrt_f64(
                    (v0.x - cur_x) * (v0.x - cur_x)
                        + (v0.y - cur_y) * (v0.y - cur_y)
                        + (z - cur_z) * (z - cur_z),
                );

                if travel_dist > 0.001 {
                    segments.push(MoveSegment {
                        dx: v0.x - cur_x,
                        dy: v0.y - cur_y,
                        dz: z - cur_z,
                        length_mm: travel_dist,
                        feedrate_mms: self.config.default_travel_mms,
                        is_extruding: false,
                        extruded_filament_mm: 0.0,
                    });
                    cur_x = v0.x;
                    cur_y = v0.y;
                    cur_z = z;
                }

                let mut prev_v = *v0;
                for v in bead.vertices.iter().skip(1) {
                    let seg_dist = sqrt_f64(
                        (v.x - prev_v.x) * (v.x - prev_v.x) + (v.y - prev_v.y) * (v.y - prev_v.y),
                    );
                    if seg_dist <= 1e-6 {
                        continue;
                    }

                    // Span volume uses the mean cross-section of both endpoints, which is
                    // exact for a span whose bead area varies linearly. Using only the
                    // destination vertex biases tapered (variable-width) walls, and the
                    // VIR spline encoder already averages the two endpoint areas.
                    let span_area_mm2 =
                        0.5 * (prev_v.width_mm * prev_v.height_mm + v.width_mm * v.height_mm);
                    let vol_mm3 = span_area_mm2 * seg_dist;
                    let e_len = vol_mm3 / fil_area;

                    segments.push(MoveSegment {
                        dx: v.x - prev_v.x,
                        dy: v.y - prev_v.y,
                        dz: 0.0,
                        length_mm: seg_dist,
                        feedrate_mms: self.config.default_print_mms,
                        is_extruding: true,
                        extruded_filament_mm: e_len,
                    });

                    cur_x = v.x;
                    cur_y = v.y;
                    prev_v = *v;
                }

                if bead.is_closed_loop && bead.vertices.len() > 2 {
                    let last = &bead.vertices[bead.vertices.len() - 1];
                    let close_dist = sqrt_f64(
                        (v0.x - last.x) * (v0.x - last.x) + (v0.y - last.y) * (v0.y - last.y),
                    );
                    if close_dist > 0.001 {
                        let vol_mm3 = v0.width_mm * v0.height_mm * close_dist;
                        let e_len = vol_mm3 / fil_area;

                        segments.push(MoveSegment {
                            dx: v0.x - last.x,
                            dy: v0.y - last.y,
                            dz: 0.0,
                            length_mm: close_dist,
                            feedrate_mms: self.config.default_print_mms,
                            is_extruding: true,
                            extruded_filament_mm: e_len,
                        });
                        cur_x = v0.x;
                        cur_y = v0.y;
                    }
                }
            }
        }

        self.solve_kinematics(&segments, layers.len() as u32, 0.0)
    }

    /// Builds a [`PrintEstimate`] from already-accumulated totals.
    ///
    /// This is the single place the filament-length -> volume -> mass -> cost chain
    /// lives, so the kinematics solver and the out-of-core slicing pipeline cannot
    /// drift apart in their material accounting.
    pub fn estimate_from_totals(
        &self,
        total_time_s: f64,
        filament_length_mm: f64,
        layer_count: u32,
    ) -> PrintEstimate {
        let volume_cm3 = filament_length_mm * self.filament_cross_section_mm2() / 1000.0;
        let mass_g = volume_cm3 * self.config.filament_density_g_cm3;
        let cost = (mass_g / 1000.0) * self.config.filament_cost_per_kg;
        PrintEstimate {
            total_time_s,
            filament_length_mm,
            filament_volume_cm3: volume_cm3,
            filament_mass_g: mass_g,
            filament_cost: cost,
            layer_count,
        }
    }

    /// Estimates print time and material usage from a slice of flat `ExtrusionBeadComponent`s.
    pub fn estimate_bead_components(&self, beads: &[ExtrusionBeadComponent]) -> PrintEstimate {
        let layer = LayerBeads {
            layer_index: 0,
            z_mm: 0.20,
            beads: beads.to_vec(),
        };
        self.estimate_beads(&[layer])
    }

    /// Internal solver computing junction velocities, trapezoid acceleration ramps, and material summaries.
    fn solve_kinematics(
        &self,
        segments: &[MoveSegment],
        layer_count: u32,
        fixed_dwell_s: f64,
    ) -> PrintEstimate {
        if segments.is_empty() {
            return PrintEstimate {
                total_time_s: fixed_dwell_s,
                filament_length_mm: 0.0,
                filament_volume_cm3: 0.0,
                filament_mass_g: 0.0,
                filament_cost: 0.0,
                layer_count,
            };
        }

        let n = segments.len();
        let a = self.config.accel_limit_mms2;
        let v_max = self.config.max_feedrate_mms;
        let valid_kinematics = a.is_finite()
            && a > 0.0
            && v_max.is_finite()
            && v_max > 0.0
            && segments.iter().all(|seg| {
                seg.dx.is_finite()
                    && seg.dy.is_finite()
                    && seg.dz.is_finite()
                    && seg.length_mm.is_finite()
                    && seg.length_mm >= 0.0
                    && seg.feedrate_mms.is_finite()
                    && seg.feedrate_mms > 0.0
                    && seg.extruded_filament_mm.is_finite()
            });
        if !valid_kinematics {
            // No finite motion profile exists for zero/negative/nonfinite
            // acceleration or feedrate. Preserve the material accounting that
            // is independent of motion instead of propagating NaN/Infinity.
            let total_e_mm = segments
                .iter()
                .filter(|seg| seg.is_extruding && seg.extruded_filament_mm.is_finite())
                .map(|seg| seg.extruded_filament_mm)
                .sum();
            return self.estimate_from_totals(
                if fixed_dwell_s.is_finite() {
                    fixed_dwell_s
                } else {
                    0.0
                },
                total_e_mm,
                layer_count,
            );
        }

        // 1. Calculate junction velocity limits between adjacent segments based on cosine of angle
        let mut junction_v = vec![0.0f64; n + 1]; // junction_v[0] = 0, junction_v[n] = 0

        for i in 0..n.saturating_sub(1) {
            let s1 = &segments[i];
            let s2 = &segments[i + 1];

            if s1.length_mm > 1e-6 && s2.length_mm > 1e-6 {
                let dot =
                    (s1.dx * s2.dx + s1.dy * s2.dy + s1.dz * s2.dz) / (s1.length_mm * s2.length_mm);
                let cos_theta = dot.clamp(-1.0, 1.0);

                // Half-angle corner factor: 1.0 for straight line, 0.707 for 90 deg, 0.0 for full reversal
                let corner_factor = sqrt_f64((1.0 + cos_theta) * 0.5);
                let v_target = s1.feedrate_mms.min(s2.feedrate_mms).min(v_max);
                junction_v[i + 1] = v_target * corner_factor;
            }
        }

        // 2. Compute trapezoidal duration and accumulate filament consumption
        let mut total_time = fixed_dwell_s;
        let mut total_e_mm = 0.0f64;

        for i in 0..n {
            let seg = &segments[i];
            let d = seg.length_mm;
            let v_nominal = seg.feedrate_mms.min(v_max);
            let v_start = junction_v[i].min(v_nominal);
            let v_end = junction_v[i + 1].min(v_nominal);

            // Compute peak reachable velocity
            let v_peak_sq = (2.0 * a * d + v_start * v_start + v_end * v_end) * 0.5;
            let v_peak = if v_peak_sq > 0.0 {
                sqrt_f64(v_peak_sq).min(v_nominal)
            } else {
                v_nominal
            };

            let t_seg = if v_peak >= v_nominal {
                // Saturated cruise segment
                let d_ramp = (v_nominal * v_nominal - v_start * v_start) / (2.0 * a)
                    + (v_nominal * v_nominal - v_end * v_end) / (2.0 * a);
                let d_cruise = if d > d_ramp { d - d_ramp } else { 0.0 };
                let t_acc = (v_nominal - v_start) / a;
                let t_dec = (v_nominal - v_end) / a;
                let t_cruise = d_cruise / v_nominal;
                t_acc + t_cruise + t_dec
            } else {
                // Unsaturated triangular segment
                let t_acc = (v_peak - v_start).max(0.0) / a;
                let t_dec = (v_peak - v_end).max(0.0) / a;
                t_acc + t_dec
            };

            total_time += t_seg;
            if seg.is_extruding {
                total_e_mm += seg.extruded_filament_mm;
            }
        }

        // 3. Volumetric and financial conversions
        self.estimate_from_totals(total_time, total_e_mm, layer_count)
    }
}
