//! vectra-layer-viz: per-layer print-progress viewer.
//!
//! Reuses the `tessera-render` 3D pipeline (instanced swept tubes) with one
//! layer per panel and 1-2 panels via `set_viewport`. Playback is purely
//! time-based: a shared slider maps to (layer, segment) and the drawn
//! instance count + a nozzle marker instance visualize line position.
//!
//! Zero new external crates, zero JS app logic, zero assets.

pub mod camera;
pub mod flatten;
pub mod model;
pub mod nozzle;
pub mod viz;

#[cfg(target_arch = "wasm32")]
pub mod web;
