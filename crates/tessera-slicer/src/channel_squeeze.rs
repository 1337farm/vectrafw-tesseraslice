//! Narrow-channel squeeze + exterior crispness guard plugins
//! (`channel_squeeze.rs`).
//!
//! Two `SlicerPluginHook` implementations, both firing at
//! `SlicerHookStage::PostBrickStack` (walls — including brick stagger — are
//! final, infill/skin not yet emitted):
//!
//! * `NarrowChannelSqueezePlugin` (fix): medial-axis / variable-width beads
//!   sized below the nominal inner width are starved by construction — the
//!   gap is exact-fit, so volumetric rate matches a full bead and the joint
//!   is under-packed. The plugin scales those beads' `width_mm` up toward
//!   nominal, capped at `max_boost` (default 1.5x), i.e. extra filament is
//!   deliberately jammed into the channel (the follow-up ironing pass sweeps
//!   it flat). Only `Perimeter::VariableWidth` beads are touched; normal
//!   rings, brick courses, and hole walls are never modified.
//! * `ExteriorCrispnessGuardPlugin` (detector): asserts every
//!   `Perimeter::Outer` bead sits at exactly the nominal outer width. Any
//!   droop, boost, or extra-fill line on the exterior (over-extrusion from
//!   any source: fuzzy skin, brick flow, squeeze leaks) counts a violation.
//!   Bridges/overhangs are intentionally exempt — droop there is thermal
//!   mass by design and never tagged `Outer`.
//!
//! On/off contract (per project rule — everything toggleable):
//! * Off by omission: simply do not `register_hook` the plugin. Zero cost,
//!   zero behavior change.
//! * Off by flag: `enabled = false` makes `on_stage` a no-op (no modifier).
//! * Replaced: `SlicerPluginManager::replace_hook` swaps the registered
//!   hook for another implementation under the same name (e.g. a swirl-iron
//!   variant later); `remove_hook` drops it outright.
//!
//! Registration wiring (profile flags + pipeline `register_hook` calls) is a
//! separate commit owned by the pipeline track — this module is complete and
//! unit-tested standalone: construct the plugin, spawn beads into a
//! `SliceWorld`, call `on_stage`, assert.

extern crate alloc;

use crate::ecs_world::SliceWorld;
use crate::plugin_hooks::{HookExecutionContext, SlicerHookStage, SlicerPluginHook};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::f64;

/// Role tag emitted by the medial-axis / variable-width gap passes.
const VARIABLE_WIDTH_ROLE: &str = "Perimeter::VariableWidth";
/// Exterior wall role guarded for crispness.
const OUTER_WALL_ROLE: &str = "Perimeter::Outer";

/// Squeezes extra filament into narrow channels by boosting starved
/// variable-width beads toward nominal width (cap `max_boost`).
pub struct NarrowChannelSqueezePlugin {
    /// Master switch: `false` makes `on_stage` a no-op.
    pub enabled: bool,
    /// Nominal inner-wall width (mm) beads are boosted toward.
    pub nominal_width_mm: f64,
    /// Hard cap on the per-vertex boost factor (default 1.5).
    pub max_boost: f64,
    /// Beads modified on the last `on_stage` run (telemetry).
    pub beads_squeezed: usize,
    /// Vertices modified on the last `on_stage` run (telemetry).
    pub vertices_boosted: usize,
}

impl NarrowChannelSqueezePlugin {
    /// Boosts `width_mm` toward `nominal_width_mm`, capped at 1.5x.
    pub fn new(nominal_width_mm: f64) -> Self {
        Self {
            enabled: true,
            nominal_width_mm,
            max_boost: 1.5,
            beads_squeezed: 0,
            vertices_boosted: 0,
        }
    }

    /// Pure factor: 1.0 at/above nominal, up to `max_boost` when starved.
    /// Degenerate (non-positive) widths yield 1.0 — never divide by zero,
    /// never touch the bead.
    fn boost_for(&self, width_mm: f64) -> f64 {
        if !(width_mm > 0.0) || width_mm >= self.nominal_width_mm {
            return 1.0;
        }
        (self.nominal_width_mm / width_mm).min(self.max_boost)
    }
}

impl SlicerPluginHook for NarrowChannelSqueezePlugin {
    fn name(&self) -> &'static str {
        "narrow_channel_squeeze"
    }

    fn on_stage(
        &mut self,
        stage: SlicerHookStage,
        world: &mut SliceWorld,
        ctx: &mut HookExecutionContext,
    ) {
        self.beads_squeezed = 0;
        self.vertices_boosted = 0;
        if !self.enabled || stage != SlicerHookStage::PostBrickStack {
            return;
        }
        let has_ctx_layer = world
            .perimeters
            .values()
            .any(|m| m.layer_index == ctx.layer_index);
        // Collect IDs first: `world.beads` is borrowed mutably below.
        let targets: Vec<_> = world
            .perimeters
            .iter()
            .filter(|(_, meta)| {
                if has_ctx_layer {
                    meta.layer_index == ctx.layer_index
                } else {
                    meta.layer_index < u32::MAX
                }
            })
            .filter_map(|(id, _)| {
                let bead = world.beads.get(id)?;
                (bead.role_tag == VARIABLE_WIDTH_ROLE && bead.vertices.len() >= 2).then_some(*id)
            })
            .collect();
        for id in targets {
            let Some(bead) = world.beads.get_mut(&id) else {
                continue;
            };
            let mut touched = false;
            for v in bead.vertices.make_varied_mut(&world.bead_styles) {
                let boost = self.boost_for(v.width_mm);
                if boost > 1.0 {
                    v.width_mm *= boost;
                    self.vertices_boosted += 1;
                    touched = true;
                }
            }
            if touched {
                self.beads_squeezed += 1;
            }
        }
    }
}

/// Detector: counts exterior-wall beads deviating from nominal width.
pub struct ExteriorCrispnessGuardPlugin {
    /// Master switch: `false` makes `on_stage` a no-op (nothing checked).
    pub enabled: bool,
    /// Nominal outer-wall width (mm).
    pub nominal_outer_width_mm: f64,
    /// Absolute tolerance (mm) per vertex.
    pub tolerance_mm: f64,
    /// Outer beads inspected on the last run.
    pub checked: usize,
    /// Beads with at least one out-of-tolerance vertex.
    pub violations: usize,
}

impl ExteriorCrispnessGuardPlugin {
    pub fn new(nominal_outer_width_mm: f64) -> Self {
        Self {
            enabled: true,
            nominal_outer_width_mm,
            tolerance_mm: 1e-6,
            checked: 0,
            violations: 0,
        }
    }
}

impl SlicerPluginHook for ExteriorCrispnessGuardPlugin {
    fn name(&self) -> &'static str {
        "exterior_crispness_guard"
    }

    fn on_stage(
        &mut self,
        stage: SlicerHookStage,
        world: &mut SliceWorld,
        ctx: &mut HookExecutionContext,
    ) {
        self.checked = 0;
        self.violations = 0;
        if !self.enabled || stage != SlicerHookStage::PostBrickStack {
            return;
        }
        let has_ctx_layer = world
            .perimeters
            .values()
            .any(|m| m.layer_index == ctx.layer_index);
        if !world.perimeters.is_empty() {
            for (id, meta) in &world.perimeters {
                if has_ctx_layer && meta.layer_index != ctx.layer_index {
                    continue;
                }
                let Some(bead) = world.beads.get(id) else {
                    continue;
                };
                if bead.role_tag != OUTER_WALL_ROLE || bead.vertices.len() < 2 {
                    continue;
                }
                self.checked += 1;
                let bad = (0..bead.vertices.len()).any(|i| {
                    let v = bead.vertices.vertex(i, &world.bead_styles);
                    (v.width_mm - self.nominal_outer_width_mm).abs() > self.tolerance_mm
                });
                if bad {
                    self.violations += 1;
                }
            }
        } else {
            for bead in world.beads.values() {
                if bead.role_tag != OUTER_WALL_ROLE || bead.vertices.len() < 2 {
                    continue;
                }
                self.checked += 1;
                let bad = (0..bead.vertices.len()).any(|i| {
                    let v = bead.vertices.vertex(i, &world.bead_styles);
                    (v.width_mm - self.nominal_outer_width_mm).abs() > self.tolerance_mm
                });
                if bad {
                    self.violations += 1;
                }
            }
        }
    }
}

/// Swap the hook registered under `name` for `hook` (the replacement
/// pattern: old behavior fully omitted, new implementation takes its
/// slot). Returns `false` when no hook under `name` exists.
pub fn replace_hook(
    hooks: &mut Vec<Box<dyn SlicerPluginHook>>,
    name: &str,
    hook: Box<dyn SlicerPluginHook>,
) -> bool {
    for slot in hooks.iter_mut() {
        if slot.name() == name {
            *slot = hook;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent};

    fn meta() -> PerimeterLoopComponent {
        PerimeterLoopComponent {
            island_id: 0,
            layer_index: 5,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        }
    }

    fn bead(role: &'static str, widths: &[f64]) -> ExtrusionBeadComponent {
        ExtrusionBeadComponent {
            vertices: widths
                .iter()
                .map(|w| BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 1.14,
                    width_mm: *w,
                    height_mm: 0.228,
                })
                .collect(),
            is_closed_loop: false,
            role_tag: role,
        }
    }

    fn ctx() -> HookExecutionContext {
        HookExecutionContext::new(5, 1.14, 215.0, 128)
    }

    #[test]
    fn squeeze_boosts_starved_gap_bead_toward_nominal() {
        let mut world = SliceWorld::new();
        world.spawn_perimeter(meta(), bead(VARIABLE_WIDTH_ROLE, &[0.3, 0.3]));
        let mut plugin = NarrowChannelSqueezePlugin::new(0.42);
        let mut c = ctx();
        plugin.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut c);
        assert_eq!(plugin.beads_squeezed, 1);
        assert_eq!(plugin.vertices_boosted, 2);
        let widths: Vec<f64> = world
            .beads
            .values()
            .flat_map(|b| b.vertices.iter().map(|v| v.width_mm))
            .collect();
        // 0.42/0.30 = 1.4x under the 1.5 cap.
        for w in widths {
            assert!((w - 0.42).abs() < 1e-9, "w={w}");
        }
    }

    #[test]
    fn squeeze_caps_boost_and_ignores_full_width() {
        let mut world = SliceWorld::new();
        world.spawn_perimeter(meta(), bead(VARIABLE_WIDTH_ROLE, &[0.2, 0.42, 0.5]));
        let mut plugin = NarrowChannelSqueezePlugin::new(0.42);
        let mut c = ctx();
        plugin.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut c);
        assert_eq!(plugin.beads_squeezed, 1);
        assert_eq!(plugin.vertices_boosted, 1);
        let widths: Vec<f64> = world
            .beads
            .values()
            .flat_map(|b| b.vertices.iter().map(|v| v.width_mm))
            .collect();
        // 0.2 -> capped 1.5x = 0.30; 0.42 and 0.50 untouched.
        assert!((widths[0] - 0.30).abs() < 1e-9);
        assert!((widths[1] - 0.42).abs() < 1e-9);
        assert!((widths[2] - 0.50).abs() < 1e-9);
    }

    #[test]
    fn squeeze_ignores_other_roles_stages_and_degenerate() {
        let mut world = SliceWorld::new();
        world.spawn_perimeter(meta(), bead("Perimeter::Inner", &[0.2, 0.2]));
        world.spawn_perimeter(meta(), bead("Perimeter::Outer", &[0.3]));
        world.spawn_perimeter(meta(), bead(VARIABLE_WIDTH_ROLE, &[0.0, -1.0]));
        let mut plugin = NarrowChannelSqueezePlugin::new(0.42);
        let mut c = ctx();
        // Wrong stage: no-op.
        plugin.on_stage(SlicerHookStage::PreInfill, &mut world, &mut c);
        assert_eq!(plugin.beads_squeezed, 0);
        // Right stage: degenerate widths yield boost 1.0, other roles skipped.
        plugin.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut c);
        assert_eq!(plugin.beads_squeezed, 0);
        assert_eq!(plugin.vertices_boosted, 0);
        // Disabled flag: no modifier even on target beads.
        world.spawn_perimeter(meta(), bead(VARIABLE_WIDTH_ROLE, &[0.3, 0.3]));
        plugin.enabled = false;
        plugin.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut c);
        assert_eq!(plugin.beads_squeezed, 0);
        let w = world.beads.values().last().unwrap().vertices[0].width_mm;
        assert!((w - 0.3).abs() < 1e-12);
    }

    #[test]
    fn guard_passes_exact_outer_and_flags_boosted() {
        let mut world = SliceWorld::new();
        world.spawn_perimeter(meta(), bead(OUTER_WALL_ROLE, &[0.42, 0.42]));
        world.spawn_perimeter(meta(), bead(OUTER_WALL_ROLE, &[0.462, 0.42]));
        world.spawn_perimeter(meta(), bead("Perimeter::Inner", &[0.9, 0.9]));
        let mut guard = ExteriorCrispnessGuardPlugin::new(0.42);
        let mut c = ctx();
        guard.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut c);
        assert_eq!(guard.checked, 2);
        assert_eq!(guard.violations, 1);
    }

    #[test]
    fn guard_disabled_checks_nothing() {
        let mut world = SliceWorld::new();
        world.spawn_perimeter(meta(), bead(OUTER_WALL_ROLE, &[0.9, 0.9]));
        let mut guard = ExteriorCrispnessGuardPlugin::new(0.42);
        guard.enabled = false;
        let mut c = ctx();
        guard.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut c);
        assert_eq!(guard.checked, 0);
        assert_eq!(guard.violations, 0);
    }

    #[test]
    fn hook_swap_replaces_by_name() {
        let mut hooks: Vec<Box<dyn SlicerPluginHook>> = Vec::new();
        hooks.push(Box::new(NarrowChannelSqueezePlugin::new(0.42)));
        assert!(replace_hook(
            &mut hooks,
            "narrow_channel_squeeze",
            Box::new(ExteriorCrispnessGuardPlugin::new(0.42)),
        ));
        assert_eq!(hooks.len(), 1);
        assert_eq!(hooks[0].name(), "exterior_crispness_guard");
        assert!(!replace_hook(
            &mut hooks,
            "no_such_hook",
            Box::new(ExteriorCrispnessGuardPlugin::new(0.42)),
        ));
    }

    #[test]
    fn test_squeeze_does_not_compound_across_layers() {
        let mut world = SliceWorld::new();
        let meta_l0 = PerimeterLoopComponent {
            island_id: 0,
            layer_index: 0,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        };
        let meta_l1 = PerimeterLoopComponent {
            island_id: 0,
            layer_index: 1,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        };
        let id0 = world.spawn_perimeter(meta_l0, bead(VARIABLE_WIDTH_ROLE, &[0.3, 0.3]));
        let id1 = world.spawn_perimeter(meta_l1, bead(VARIABLE_WIDTH_ROLE, &[0.3, 0.3]));

        let mut plugin = NarrowChannelSqueezePlugin::new(0.42);
        let mut ctx0 = HookExecutionContext::new(0, 0.20, 215.0, 128);
        plugin.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut ctx0);
        assert_eq!(plugin.beads_squeezed, 1);
        assert_eq!(plugin.vertices_boosted, 2);

        // Layer 0 is boosted to 0.42, Layer 1 is still 0.30
        let w0 = world.beads.get(&id0).unwrap().vertices[0].width_mm;
        let w1 = world.beads.get(&id1).unwrap().vertices[0].width_mm;
        assert!((w0 - 0.42).abs() < 1e-9);
        assert!((w1 - 0.30).abs() < 1e-9);

        // Now run on Layer 1
        let mut ctx1 = HookExecutionContext::new(1, 0.40, 215.0, 128);
        plugin.on_stage(SlicerHookStage::PostBrickStack, &mut world, &mut ctx1);
        assert_eq!(plugin.beads_squeezed, 1);
        assert_eq!(plugin.vertices_boosted, 2);

        // Layer 0 must NOT have been compounded again
        let w0_after = world.beads.get(&id0).unwrap().vertices[0].width_mm;
        let w1_after = world.beads.get(&id1).unwrap().vertices[0].width_mm;
        assert!((w0_after - 0.42).abs() < 1e-9);
        assert!((w1_after - 0.42).abs() < 1e-9);
    }
}
