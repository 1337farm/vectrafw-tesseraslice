//! Print time, filament usage, and cost reporting (`estimator.rs`).
//!
//! Time and filament totals are derived from the authoritative packet stream
//! (`duration_ticks` + `target_extruder_mm`) produced by the slicing pipeline,
//! which encodes per-bead speeds with VFA notch evasion, overhang tier slowdowns,
//! flow limits, and look-ahead junction planning. This module provides the
//! unit-conversion chain (filament length → volume → mass → cost) and the
//! analytic single-move time formula used by tests and firmware calibration.
//!
//! Pure `#![no_std]` compliant.

extern crate alloc;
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

/// Material parameters for the filament-length → volume → mass → cost chain.
///
/// Kinematic fields (acceleration, feedrate ceilings) were removed: print time
/// is now derived from the packet stream's `duration_ticks`, not from a
/// hardcoded trapezoidal solver.
#[derive(Clone, Debug)]
pub struct PrintEstimatorConfig {
    /// Raw filament spool diameter in millimetres (nominal 1.75 mm).
    pub filament_diameter_mm: f64,
    /// Filament material density in g/cm³ (e.g. 1.24 for PLA, 1.27 for PETG, 1.04 for ABS).
    pub filament_density_g_cm3: f64,
    /// Filament material purchase cost per kilogram in monetary units.
    pub filament_cost_per_kg: f64,
}

impl Default for PrintEstimatorConfig {
    fn default() -> Self {
        Self {
            filament_diameter_mm: 1.75,
            filament_density_g_cm3: 1.24, // Standard PLA
            filament_cost_per_kg: 20.0,   // $20 / kg
        }
    }
}

/// Print time, material usage, and financial cost report.
///
/// `total_time_s` and `filament_length_mm` are authoritative inputs derived
/// from the packet stream. The remaining fields are computed by
/// [`PrintEstimator::estimate_from_totals`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintEstimate {
    /// Total print execution duration in seconds (packet durations + travel time).
    pub total_time_s: f64,
    /// Total raw filament length consumed in millimetres.
    pub filament_length_mm: f64,
    /// Total volumetric material consumed in cubic centimetres.
    pub filament_volume_cm3: f64,
    /// Total filament mass consumed in grams.
    pub filament_mass_g: f64,
    /// Total financial cost in monetary units.
    pub filament_cost: f64,
    /// Total number of sliced layers processed.
    pub layer_count: u32,
}

/// Material unit-conversion helper.
///
/// Given authoritative `total_time_s` and `filament_length_mm` (from the packet
/// stream), computes volume, mass, and cost.
pub struct PrintEstimator {
    pub config: PrintEstimatorConfig,
}

impl Default for PrintEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl PrintEstimator {
    /// Constructs a `PrintEstimator` with standard PLA defaults.
    pub fn new() -> Self {
        Self {
            config: PrintEstimatorConfig::default(),
        }
    }

    /// Constructs a `PrintEstimator` with custom material properties.
    pub fn with_config(config: PrintEstimatorConfig) -> Self {
        Self { config }
    }

    /// Nominal cross-sectional area of unextruded filament spool ($\pi r^2$) in mm².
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

    /// Builds a [`PrintEstimate`] from authoritative totals.
    ///
    /// `total_time_s` should be the sum of packet `duration_ticks × 250µs` plus
    /// travel time. `filament_length_mm` should be the last packet's
    /// `target_extruder_mm` (or the pipeline's `cumulative_extruder_mm`).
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
}