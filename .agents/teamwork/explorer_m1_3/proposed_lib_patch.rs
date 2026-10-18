//! Proposed Modifications to `crates/vectra-motion/src/lib.rs`.

// 1. In module declarations (lines 7-15):
pub mod bed_mesh;
pub mod flow_calibration;
pub mod input_shaper_bank;
pub mod lookahead_planner;
pub mod pa_calibration;
pub mod proactive_controller;
pub mod shaper_autotune;
pub mod spline_evaluator;
pub mod vibration_control;

// 2. Re-exports:
pub use bed_mesh::{BedMeshGrid, BedMeshGrid4x4, BedMeshGrid5x5};
pub use spline_evaluator::{eval_spline_tick_3d_with_bed_mesh, TrajectoryTick3D};

// 3. Unit test integrations in `mod tests`:
// Embed all unit tests from `proposed_bed_mesh_tests.rs`.
