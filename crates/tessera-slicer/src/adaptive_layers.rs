//! Curvature & Slope-Driven Adaptive Variable Layer Height Engine (`adaptive_layers.rs`).
//!
//! Synthesizes continuous variable layer heights ($0.08\text{ mm} .. 0.28\text{ mm}$) based on
//! surface normal inclination $|n_z|$:
//! - Vertical walls ($n_z \approx 0$): Maximum layer height ($0.28\text{ mm}$, bounded by $\le 0.75 \cdot d_{\text{nozzle}}$)
//!   for rapid deposition with zero stair-step penalty.
//! - Shallow roofs and domes ($|n_z| \to 1.0$): Reduced layer height down to $0.08\text{ mm}$ to eliminate
//!   visible cusp contouring ($\Delta x_{\text{cusp}} \le 0.02\text{ mm}$).
//! - Adjacent Layer Smoothing: Enforces $|\Delta h| \le 0.04\text{ mm}$ between successive layers
//!   to avoid abrupt volumetric flow transients and extruder pressure spikes.

extern crate alloc;
use alloc::vec::Vec;

use crate::ingest_vault::{QuantizedTriangleMicron, StlTriangle};
use vectra_core::math::sqrt_f32;

/// Individual layer allocation record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerAllocation {
    pub layer_index: u32,
    pub z_mm: f64,
    pub layer_height_mm: f64,
}

/// Configuration parameters for adaptive variable layer height synthesis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveLayerConfig {
    pub nozzle_diameter_mm: f64,
    pub min_layer_height_mm: f64,
    pub max_layer_height_mm: f64,
    pub max_adjacent_step_mm: f64,
    pub nominal_layer_height_mm: f64,
}

impl Default for AdaptiveLayerConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl AdaptiveLayerConfig {
    pub const fn new_default() -> Self {
        Self {
            nozzle_diameter_mm: 0.40,
            min_layer_height_mm: 0.08,
            max_layer_height_mm: 0.28,  // <= 0.75 * 0.40 = 0.30
            max_adjacent_step_mm: 0.04, // Adjacent step <= 0.04 mm
            nominal_layer_height_mm: 0.20,
        }
    }
}

/// Adaptive Layer Height Planner.
pub struct AdaptiveLayerPlanner {
    pub config: AdaptiveLayerConfig,
}

impl AdaptiveLayerPlanner {
    pub const fn new(config: AdaptiveLayerConfig) -> Self {
        Self { config }
    }

    fn config_is_valid(&self) -> bool {
        let c = &self.config;
        c.nozzle_diameter_mm.is_finite()
            && c.nozzle_diameter_mm > 0.0
            && c.min_layer_height_mm.is_finite()
            && c.min_layer_height_mm > 0.0
            && c.max_layer_height_mm.is_finite()
            && c.max_layer_height_mm >= c.min_layer_height_mm
            && c.nominal_layer_height_mm.is_finite()
            && c.nominal_layer_height_mm >= c.min_layer_height_mm
            && c.nominal_layer_height_mm <= c.max_layer_height_mm
            && c.max_adjacent_step_mm.is_finite()
            && c.max_adjacent_step_mm > 0.0
    }

    /// Computes the normalized unit normal $Z$ component $|n_z|$ of a triangle.
    fn compute_triangle_nz(tri: &QuantizedTriangleMicron) -> f32 {
        let p0 = [
            tri.v0[0] as f32 * 0.004,
            tri.v0[1] as f32 * 0.004,
            tri.v0[2] as f32 * 0.004,
        ];
        let p1 = [
            tri.v1[0] as f32 * 0.004,
            tri.v1[1] as f32 * 0.004,
            tri.v1[2] as f32 * 0.004,
        ];
        let p2 = [
            tri.v2[0] as f32 * 0.004,
            tri.v2[1] as f32 * 0.004,
            tri.v2[2] as f32 * 0.004,
        ];

        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];

        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];

        let len = sqrt_f32(nx * nx + ny * ny + nz * nz);
        if len > 1e-6 {
            let val = nz / len;
            if val < 0.0 {
                -val
            } else {
                val
            }
        } else {
            0.0
        }
    }

    /// Evaluates recommended layer height at elevation `z_mm` across intersecting triangles.
    pub fn evaluate_target_layer_height_at_z(
        &self,
        triangles: &[QuantizedTriangleMicron],
        z_mm: f64,
    ) -> f64 {
        let z_um = (z_mm * 1000.0) as u32;
        let mut min_h = self.config.max_layer_height_mm;
        let mut found = false;

        for tri in triangles {
            let z_min = tri.z_min_um();
            let z_max = tri.z_max_um();

            if z_min <= z_um + 200 && z_max + 200 >= z_um {
                found = true;
                let nz = Self::compute_triangle_nz(tri) as f64;

                // Smooth quadratic interpolation between max (at nz=0) and min (at nz=1)
                let slope_h = self.config.max_layer_height_mm
                    - (self.config.max_layer_height_mm - self.config.min_layer_height_mm)
                        * (nz * nz);

                if slope_h < min_h {
                    min_h = slope_h;
                }
            }
        }

        if found {
            min_h.clamp(
                self.config.min_layer_height_mm,
                self.config.max_layer_height_mm,
            )
        } else {
            self.config.nominal_layer_height_mm
        }
    }

    /// Computes full adaptive layer Z schedule bucketed into fine Z-bins once in $O(N_{\text{tri}})$
    /// and then constructs the adaptive Z schedule in $O(L)$ without re-scanning `triangles` at every Z step.
    pub fn compute_adaptive_z_schedule_indexed(
        &self,
        triangles: &[StlTriangle],
        z_min: f32,
        z_max: f32,
    ) -> Vec<(f32, f32)> {
        let mut schedule = Vec::new();
        if !self.config_is_valid() || !z_min.is_finite() || !z_max.is_finite() || z_max <= z_min {
            return schedule;
        }

        let min_h = self.config.min_layer_height_mm as f32;
        let max_h = self.config.max_layer_height_mm as f32;
        let nominal_h = self.config.nominal_layer_height_mm as f32;
        let step = self.config.max_adjacent_step_mm as f32;
        if !min_h.is_finite()
            || min_h <= 0.0
            || !max_h.is_finite()
            || max_h < min_h
            || !nominal_h.is_finite()
            || nominal_h < min_h
            || nominal_h > max_h
            || !step.is_finite()
            || step <= 0.0
            || !(z_max - z_min).is_finite()
            || z_min + max_h <= z_min
        {
            return schedule;
        }

        let bin_size_mm = 0.20f32;
        let num_bins = (((z_max - z_min).max(0.0) / bin_size_mm) as usize + 3).max(1);
        let mut bin_min_h = alloc::vec![max_h; num_bins];
        let mut bin_has_tri = alloc::vec![false; num_bins];

        for tri in triangles {
            let z_tri_min = (tri.z_min_um() as f32) * 0.001;
            let z_tri_max = (tri.z_max_um() as f32) * 0.001;
            let nz = Self::compute_triangle_nz(tri);
            let slope_h = (max_h - (max_h - min_h) * (nz * nz)).clamp(min_h, max_h);

            let b_start =
                (((z_tri_min - 0.2 - z_min).max(0.0) / bin_size_mm) as usize).min(num_bins - 1);
            let b_end = ((((z_tri_max + 0.2 - z_min).max(0.0) / bin_size_mm) as usize) + 1)
                .min(num_bins - 1);

            for b in b_start..=b_end {
                bin_has_tri[b] = true;
                if slope_h < bin_min_h[b] {
                    bin_min_h[b] = slope_h;
                }
            }
        }

        let mut current_z = z_min;
        let mut prev_h = nominal_h;

        while current_z < z_max {
            let b = (((current_z - z_min).max(0.0) / bin_size_mm) as usize).min(num_bins - 1);
            let target_h = if bin_has_tri[b] {
                bin_min_h[b]
            } else {
                nominal_h
            };

            let smoothed_h = target_h
                .clamp(prev_h - step, prev_h + step)
                .clamp(min_h, max_h);
            let next_z = current_z + smoothed_h;
            if !smoothed_h.is_finite()
                || smoothed_h <= 0.0
                || !next_z.is_finite()
                || next_z <= current_z
            {
                return Default::default();
            }

            current_z = next_z;
            schedule.push((current_z, smoothed_h));
            prev_h = smoothed_h;
        }

        schedule
    }

    /// Evaluates adaptive layer Z schedule. Uses `compute_adaptive_z_schedule_indexed`
    /// when `triangles.len() > 64` for $O(N_{\text{tri}} + L)$ fast execution.
    pub fn compute_adaptive_z_schedule(
        &self,
        triangles: &[StlTriangle],
        z_min: f32,
        z_max: f32,
    ) -> Vec<(f32, f32)> {
        if triangles.len() > 64 {
            self.compute_adaptive_z_schedule_indexed(triangles, z_min, z_max)
        } else {
            let mut schedule = Vec::new();
            if !self.config_is_valid() || !z_min.is_finite() || !z_max.is_finite() || z_max <= z_min
            {
                return schedule;
            }
            let mut current_z = z_min as f64;
            let mut prev_h = self.config.nominal_layer_height_mm;
            let step = self.config.max_adjacent_step_mm;

            while current_z < z_max as f64 {
                let target_h = self.evaluate_target_layer_height_at_z(triangles, current_z);
                let smoothed_h = target_h.clamp(prev_h - step, prev_h + step).clamp(
                    self.config.min_layer_height_mm,
                    self.config.max_layer_height_mm,
                );
                let next_z = current_z + smoothed_h;
                let next_z_f32 = next_z as f32;
                let smoothed_h_f32 = smoothed_h as f32;
                if !smoothed_h.is_finite()
                    || smoothed_h <= 0.0
                    || !next_z.is_finite()
                    || next_z <= current_z
                    || !next_z_f32.is_finite()
                    || next_z_f32 <= current_z as f32
                    || !smoothed_h_f32.is_finite()
                    || smoothed_h_f32 <= 0.0
                {
                    return Default::default();
                }

                current_z = next_z;
                schedule.push((next_z_f32, smoothed_h_f32));
                prev_h = smoothed_h;
            }
            schedule
        }
    }

    /// Computes full adaptive layer allocation stack from $z_{\min}$ to $z_{\max}$,
    /// enforcing smoothness constraint $|\Delta h| \le 0.04\text{ mm}$ between adjacent layers.
    pub fn plan_adaptive_layers(
        &self,
        triangles: &[QuantizedTriangleMicron],
        z_min_mm: f64,
        z_max_mm: f64,
    ) -> Vec<LayerAllocation> {
        let mut layers = Vec::new();
        if !self.config_is_valid()
            || !z_min_mm.is_finite()
            || !z_max_mm.is_finite()
            || z_max_mm <= z_min_mm
        {
            return layers;
        }

        if triangles.len() > 64 {
            let sched = self.compute_adaptive_z_schedule_indexed(
                triangles,
                z_min_mm as f32,
                z_max_mm as f32,
            );
            sched
                .into_iter()
                .enumerate()
                .map(|(layer_index, (z_mm, layer_height_mm))| LayerAllocation {
                    layer_index: layer_index as u32,
                    z_mm: z_mm as f64,
                    layer_height_mm: (layer_height_mm as f64).min(self.config.max_layer_height_mm),
                })
                .collect()
        } else {
            let mut current_z = z_min_mm;
            let mut prev_h = self.config.nominal_layer_height_mm;
            let mut layer_idx = 0u32;
            let step = self.config.max_adjacent_step_mm;

            while current_z < z_max_mm {
                let target_h = self.evaluate_target_layer_height_at_z(triangles, current_z);
                let smoothed_h = target_h.clamp(prev_h - step, prev_h + step).clamp(
                    self.config.min_layer_height_mm,
                    self.config.max_layer_height_mm,
                );
                let next_z = current_z + smoothed_h;
                if !smoothed_h.is_finite()
                    || smoothed_h <= 0.0
                    || !next_z.is_finite()
                    || next_z <= current_z
                {
                    return Default::default();
                }

                current_z = next_z;
                layers.push(LayerAllocation {
                    layer_index: layer_idx,
                    z_mm: current_z,
                    layer_height_mm: smoothed_h,
                });

                prev_h = smoothed_h;
                layer_idx += 1;
            }

            layers
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use vectra_core::math::abs_f64;

    fn make_vertical_triangle(z0: f32, z1: f32) -> QuantizedTriangleMicron {
        // Vertical wall: normal is entirely in XY, nz = 0
        QuantizedTriangleMicron::from_mm(
            [100.0, 100.0, z0],
            [120.0, 100.0, z0],
            [100.0, 100.0, z1],
            0,
        )
    }

    fn make_sloped_triangle(z0: f32, z1: f32) -> QuantizedTriangleMicron {
        // Sloped surface: large nz component
        QuantizedTriangleMicron::from_mm(
            [100.0, 100.0, z0],
            [120.0, 100.0, z0],
            [110.0, 110.0, z1],
            0,
        )
    }

    #[test]
    fn test_vertical_walls_receive_max_layer_height() {
        let tris = vec![make_vertical_triangle(0.0, 10.0)];
        let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());

        let layers = planner.plan_adaptive_layers(&tris, 0.0, 5.0);
        assert!(!layers.is_empty());

        // For pure vertical walls (nz=0), layer height must rise to max_layer_height (0.28 mm)
        let last_layer = layers.last().unwrap();
        assert!((last_layer.layer_height_mm - 0.28).abs() < 1e-4);
    }

    #[test]
    fn test_sloped_geometry_reduces_layer_height() {
        let tris = vec![make_sloped_triangle(0.0, 0.5)];
        let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());

        let h = planner.evaluate_target_layer_height_at_z(&tris, 0.25);
        assert!(
            h < 0.25,
            "Sloped surface must recommend thinner layers, got {}",
            h
        );
        assert!(h >= 0.08);
    }

    #[test]
    fn test_adjacent_layer_height_difference_smoothing_constraint() {
        // Mixed vertical and sloped triangles
        let tris = vec![
            make_vertical_triangle(0.0, 2.0),
            make_sloped_triangle(2.0, 4.0),
            make_vertical_triangle(4.0, 8.0),
        ];

        let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let layers = planner.plan_adaptive_layers(&tris, 0.0, 8.0);

        assert!(layers.len() >= 5);
        for i in 0..(layers.len() - 1) {
            let diff = abs_f64(layers[i + 1].layer_height_mm - layers[i].layer_height_mm);
            assert!(
                diff <= 0.040_001,
                "Layer height change between layer {} ({}) and {} ({}) exceeded 0.04 mm limit: diff = {}",
                i,
                layers[i].layer_height_mm,
                i + 1,
                layers[i + 1].layer_height_mm,
                diff
            );
            assert!(layers[i].layer_height_mm >= 0.08);
            assert!(layers[i].layer_height_mm <= 0.28);
        }
    }
}

#[cfg(test)]
mod tests_extra {
    use super::*;
    use crate::ingest_vault::QuantizedTriangleMicron;

    use alloc::vec::Vec;

    fn make_tri(p0: [f32; 3], p1: [f32; 3], p2: [f32; 3]) -> QuantizedTriangleMicron {
        QuantizedTriangleMicron::from_mm(p0, p1, p2, 0)
    }

    #[test]
    fn test_default_config() {
        let c = AdaptiveLayerConfig::default();
        assert_eq!(c, AdaptiveLayerConfig::new_default());
    }

    #[test]
    fn test_evaluate_target_no_triangles() {
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let h = p.evaluate_target_layer_height_at_z(&[], 0.5);
        assert_eq!(h, p.config.nominal_layer_height_mm);
    }

    #[test]
    fn test_evaluate_target_with_triangle() {
        let tri = make_tri([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [5.0, 10.0, 2.0]);
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let h = p.evaluate_target_layer_height_at_z(&[tri], 0.5);
        assert!(h >= p.config.min_layer_height_mm && h <= p.config.max_layer_height_mm);
    }

    #[test]
    fn test_evaluate_target_negative_nz() {
        let tri = make_tri([0.0, 0.0, 0.0], [5.0, 10.0, 2.0], [10.0, 0.0, 0.0]);
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let h = p.evaluate_target_layer_height_at_z(&[tri], 0.5);
        assert!(h >= p.config.min_layer_height_mm && h <= p.config.max_layer_height_mm);
    }

    #[test]
    fn test_compute_adaptive_z_schedule_empty() {
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let tris: &[QuantizedTriangleMicron] = &[];
        let sched = p.compute_adaptive_z_schedule(tris, 0.0, 0.0);
        assert!(sched.is_empty());
        let sched2 = p.compute_adaptive_z_schedule_indexed(tris, 0.0, 0.0);
        assert!(sched2.is_empty());
    }

    #[test]
    fn test_compute_adaptive_z_schedule_slow_path() {
        let tri = make_tri([0.0, 0.0, 0.0], [10.0, 0.0, 2.0], [5.0, 10.0, 1.0]);
        let tris = [tri];
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let sched = p.compute_adaptive_z_schedule(&tris, 0.0, 2.0);
        assert!(!sched.is_empty());
    }

    #[test]
    fn test_compute_adaptive_z_schedule_fast_path() {
        let mut tris = Vec::new();
        for _ in 0..70 {
            tris.push(make_tri(
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 2.0],
                [5.0, 10.0, 1.0],
            ));
        }
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let sched = p.compute_adaptive_z_schedule(&tris, 0.0, 2.0);
        assert!(!sched.is_empty());
    }

    #[test]
    fn test_compute_adaptive_z_schedule_indexed_zmax_le_zmin() {
        let tri = make_tri([0.0, 0.0, 0.0], [10.0, 0.0, 2.0], [5.0, 10.0, 1.0]);
        let tris = [tri];
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let sched = p.compute_adaptive_z_schedule_indexed(&tris, 5.0, 3.0);
        assert!(sched.is_empty());
    }

    #[test]
    fn test_plan_adaptive_layers_empty_z() {
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let layers = p.plan_adaptive_layers(&[], 2.0, 0.0);
        assert!(layers.is_empty());
    }

    #[test]
    fn test_plan_adaptive_layers_slow_path() {
        let tri = make_tri([0.0, 0.0, 0.0], [10.0, 0.0, 2.0], [5.0, 10.0, 1.0]);
        let tris = [tri];
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let layers = p.plan_adaptive_layers(&tris, 0.0, 2.0);
        assert!(!layers.is_empty());
    }

    #[test]
    fn test_plan_adaptive_layers_fast_path() {
        let mut tris = Vec::new();
        for _ in 0..70 {
            tris.push(make_tri(
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 2.0],
                [5.0, 10.0, 1.0],
            ));
        }
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let layers = p.plan_adaptive_layers(&tris, 0.0, 2.0);
        assert!(!layers.is_empty());
        for l in &layers {
            assert!(l.layer_height_mm <= p.config.max_layer_height_mm);
        }
    }

    #[test]
    fn test_invalid_configs_return_empty_on_indexed_and_nonindexed_paths() {
        let tri = make_tri([0.0, 0.0, 0.0], [10.0, 0.0, 2.0], [5.0, 10.0, 1.0]);
        let indexed_tris = [tri; 70];
        let mut configs = Vec::new();
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.1] {
            let mut config = AdaptiveLayerConfig::new_default();
            config.nozzle_diameter_mm = value;
            configs.push(config);
            let mut config = AdaptiveLayerConfig::new_default();
            config.min_layer_height_mm = value;
            configs.push(config);
            let mut config = AdaptiveLayerConfig::new_default();
            config.max_layer_height_mm = value;
            configs.push(config);
            let mut config = AdaptiveLayerConfig::new_default();
            config.nominal_layer_height_mm = value;
            configs.push(config);
            let mut config = AdaptiveLayerConfig::new_default();
            config.max_adjacent_step_mm = value;
            configs.push(config);
        }
        let mut reversed = AdaptiveLayerConfig::new_default();
        reversed.min_layer_height_mm = 0.30;
        reversed.max_layer_height_mm = 0.20;
        configs.push(reversed);
        let mut nominal_below_min = AdaptiveLayerConfig::new_default();
        nominal_below_min.nominal_layer_height_mm = 0.04;
        configs.push(nominal_below_min);

        for config in configs {
            let p = AdaptiveLayerPlanner::new(config);
            assert!(p.compute_adaptive_z_schedule(&[], 0.0, 1.0).is_empty());
            assert!(p
                .compute_adaptive_z_schedule(&indexed_tris, 0.0, 1.0)
                .is_empty());
            assert!(p.plan_adaptive_layers(&[], 0.0, 1.0).is_empty());
            assert!(p.plan_adaptive_layers(&indexed_tris, 0.0, 1.0).is_empty());
        }
    }

    #[test]
    fn test_nonfinite_bounds_return_empty_on_indexed_and_nonindexed_paths() {
        let tri = make_tri([0.0, 0.0, 0.0], [10.0, 0.0, 2.0], [5.0, 10.0, 1.0]);
        let indexed_tris = [tri; 70];
        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        for (z_min, z_max) in [
            (f64::NAN, 1.0),
            (0.0, f64::NAN),
            (f64::NEG_INFINITY, 1.0),
            (0.0, f64::INFINITY),
        ] {
            assert!(p
                .compute_adaptive_z_schedule(&[], z_min as f32, z_max as f32)
                .is_empty());
            assert!(p
                .compute_adaptive_z_schedule(&indexed_tris, z_min as f32, z_max as f32)
                .is_empty());
            assert!(p.plan_adaptive_layers(&[], z_min, z_max).is_empty());
            assert!(p
                .plan_adaptive_layers(&indexed_tris, z_min, z_max)
                .is_empty());
        }
    }

    #[test]
    fn test_no_forward_progress_returns_empty() {
        let mut config = AdaptiveLayerConfig::new_default();
        config.min_layer_height_mm = 0.001;
        config.max_layer_height_mm = 0.001;
        config.nominal_layer_height_mm = 0.001;
        let p = AdaptiveLayerPlanner::new(config);
        let z_min = 16_777_216.0f32;
        let z_max = z_min + 2.0;
        assert!(p.compute_adaptive_z_schedule(&[], z_min, z_max).is_empty());
        assert!(p
            .compute_adaptive_z_schedule_indexed(&[], z_min, z_max)
            .is_empty());

        let p = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        assert!(p
            .plan_adaptive_layers(&[], 1.0e308, 1.000_000_000_000_000_2e308)
            .is_empty());
    }
}
