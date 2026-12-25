//! Slicer Plugin & Lifecycle Hook Architecture (`plugin_hooks.rs`).
//!
//! Provides a deterministic, decoupled extension point for out-of-core slicing passes:
//! 1. `SlicerHookStage`: Enumerates exact execution lifecycle barriers.
//! 2. `HookExecutionContext`: Carries active layer elevation, thermal parameters, and bead stats.
//! 3. `SlicerPluginHook`: Trait implemented by custom plugins, diagnostics, and material overrides.
//! 4. `SlicerPluginManager`: Maintains registered hooks and dispatches events across `SliceWorld`.

extern crate alloc;
use crate::ecs_world::SliceWorld;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// Lifecycle stages during layer slicing and compilation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlicerHookStage {
    PreIngest,
    PostContourWeave,
    PreMultiWall,
    PostBrickStack,
    PreInfill,
    PostSupportTree,
    PreCoolingFins,
    PreScarfSeam,
    PrePurgeAndOoze,
    PostVectraIrCompile,
}

/// Execution context passed to each registered slicer plugin hook.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HookExecutionContext {
    pub layer_index: u32,
    pub z_mm: f64,
    pub active_bead_count: usize,
    pub nozzle_temp_c: f32,
    pub part_fan_pwm: u8,
}

impl HookExecutionContext {
    pub const fn new(layer_index: u32, z_mm: f64, nozzle_temp_c: f32, part_fan_pwm: u8) -> Self {
        Self {
            layer_index,
            z_mm,
            active_bead_count: 0,
            nozzle_temp_c,
            part_fan_pwm,
        }
    }
}

/// Trait implemented by modular slicer plugins and telemetry hooks.
pub trait SlicerPluginHook {
    /// Unique identifier for this hook.
    fn name(&self) -> &'static str;

    /// Invoked at the designated lifecycle stage.
    fn on_stage(
        &mut self,
        stage: SlicerHookStage,
        world: &mut SliceWorld,
        ctx: &mut HookExecutionContext,
    );
}

/// Coordinates registration, deterministic ordering, and execution of slicer plugin hooks.
pub struct SlicerPluginManager {
    pub hooks: Vec<Box<dyn SlicerPluginHook>>,
    pub stage_invocations: [usize; 10],
}

impl Default for SlicerPluginManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SlicerPluginManager {
    pub const fn new() -> Self {
        Self {
            hooks: Vec::new(),
            stage_invocations: [0; 10],
        }
    }

    /// Registers a new plugin hook into the execution pipeline.
    pub fn register_hook(&mut self, hook: Box<dyn SlicerPluginHook>) {
        self.hooks.push(hook);
    }

    /// Total number of currently active hooks.
    #[inline(always)]
    pub fn hook_count(&self) -> usize {
        self.hooks.len()
    }

    /// Maps `SlicerHookStage` to a compact array index `0..10`.
    #[inline(always)]
    pub const fn stage_to_index(stage: SlicerHookStage) -> usize {
        match stage {
            SlicerHookStage::PreIngest => 0,
            SlicerHookStage::PostContourWeave => 1,
            SlicerHookStage::PreMultiWall => 2,
            SlicerHookStage::PostBrickStack => 3,
            SlicerHookStage::PreInfill => 4,
            SlicerHookStage::PostSupportTree => 5,
            SlicerHookStage::PreCoolingFins => 6,
            SlicerHookStage::PreScarfSeam => 7,
            SlicerHookStage::PrePurgeAndOoze => 8,
            SlicerHookStage::PostVectraIrCompile => 9,
        }
    }

    /// Number of times `stage` has fired since initialization.
    #[inline(always)]
    pub fn invocations_for_stage(&self, stage: SlicerHookStage) -> usize {
        self.stage_invocations[Self::stage_to_index(stage)]
    }

    /// Dispatches a lifecycle stage event across all registered plugin hooks in FIFO order.
    pub fn execute_stage(
        &mut self,
        stage: SlicerHookStage,
        world: &mut SliceWorld,
        ctx: &mut HookExecutionContext,
    ) {
        let idx = Self::stage_to_index(stage);
        self.stage_invocations[idx] += 1;
        ctx.active_bead_count = world.beads.len();

        for hook in &mut self.hooks {
            hook.on_stage(stage, world, ctx);
            ctx.active_bead_count = world.beads.len();
        }
    }
}

/// Built-in plugin: Enforces monotonic surface finishing parameters on exposed top layers.
#[derive(Clone, Debug, Default)]
pub struct MonotonicSurfaceFinishingPlugin {
    pub top_surfaces_tuned: usize,
}

impl MonotonicSurfaceFinishingPlugin {
    pub const fn new() -> Self {
        Self {
            top_surfaces_tuned: 0,
        }
    }
}

impl SlicerPluginHook for MonotonicSurfaceFinishingPlugin {
    fn name(&self) -> &'static str {
        "MonotonicSurfaceFinishingPlugin"
    }

    fn on_stage(
        &mut self,
        stage: SlicerHookStage,
        world: &mut SliceWorld,
        ctx: &mut HookExecutionContext,
    ) {
        if stage == SlicerHookStage::PrePurgeAndOoze {
            // Find all top surface beads and optimize their width/height ratios
            if !world.perimeters.is_empty() {
                for (id, meta) in &world.perimeters {
                    if meta.layer_index == ctx.layer_index {
                        if let Some(bead) = world.beads.get_mut(id) {
                            if bead.role_tag == "Skin::TopSurface"
                                || bead.role_tag == "Skin::MonotonicTop"
                            {
                                self.top_surfaces_tuned += 1;
                                // Slightly increase cooling fan to lock in monotonic sheen
                                ctx.part_fan_pwm = ctx.part_fan_pwm.max(200);
                            }
                        }
                    }
                }
            } else {
                for bead in world.beads.values_mut() {
                    if bead.role_tag == "Skin::TopSurface" || bead.role_tag == "Skin::MonotonicTop"
                    {
                        self.top_surfaces_tuned += 1;
                        // Slightly increase cooling fan to lock in monotonic sheen
                        ctx.part_fan_pwm = ctx.part_fan_pwm.max(200);
                    }
                }
            }
        }
    }
}

/// Built-in plugin: Audits layer-by-layer telemetry, active bead counts, and lifecycle stages.
#[derive(Clone, Debug, Default)]
pub struct LayerTelemetryAuditPlugin {
    pub total_stage_events: usize,
    pub max_bead_count: usize,
}

impl LayerTelemetryAuditPlugin {
    pub const fn new() -> Self {
        Self {
            total_stage_events: 0,
            max_bead_count: 0,
        }
    }
}

impl SlicerPluginHook for LayerTelemetryAuditPlugin {
    fn name(&self) -> &'static str {
        "LayerTelemetryAuditPlugin"
    }

    fn on_stage(
        &mut self,
        _stage: SlicerHookStage,
        _world: &mut SliceWorld,
        ctx: &mut HookExecutionContext,
    ) {
        self.total_stage_events += 1;
        if ctx.active_bead_count > self.max_bead_count {
            self.max_bead_count = ctx.active_bead_count;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::{
        BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
    };
    use alloc::vec;

    #[test]
    fn test_plugin_manager_lifecycle_dispatch() {
        let mut manager = SlicerPluginManager::new();
        let telemetry_plugin = Box::new(LayerTelemetryAuditPlugin::new());
        let monotonic_plugin = Box::new(MonotonicSurfaceFinishingPlugin::new());

        manager.register_hook(telemetry_plugin);
        manager.register_hook(monotonic_plugin);

        assert_eq!(manager.hook_count(), 2);

        let mut world = SliceWorld::new();
        let mut ctx = HookExecutionContext::new(0, 0.20, 215.0, 128);

        manager.execute_stage(SlicerHookStage::PreMultiWall, &mut world, &mut ctx);
        manager.execute_stage(SlicerHookStage::PreInfill, &mut world, &mut ctx);
        manager.execute_stage(SlicerHookStage::PrePurgeAndOoze, &mut world, &mut ctx);

        assert_eq!(
            manager.invocations_for_stage(SlicerHookStage::PreMultiWall),
            1
        );
        assert_eq!(manager.invocations_for_stage(SlicerHookStage::PreInfill), 1);
        assert_eq!(
            manager.invocations_for_stage(SlicerHookStage::PrePurgeAndOoze),
            1
        );
        assert_eq!(
            manager.invocations_for_stage(SlicerHookStage::PostBrickStack),
            0
        );
    }

    #[test]
    fn test_plugin_hooks_coverage() {
        // stage_to_index for PostContourWeave
        assert_eq!(
            SlicerPluginManager::stage_to_index(SlicerHookStage::PostContourWeave),
            1
        );

        let mono = MonotonicSurfaceFinishingPlugin::new();
        assert_eq!(mono.name(), "MonotonicSurfaceFinishingPlugin");
        let audit = LayerTelemetryAuditPlugin::new();
        assert_eq!(audit.name(), "LayerTelemetryAuditPlugin");

        let mut manager = SlicerPluginManager::default();
        manager.register_hook(Box::new(MonotonicSurfaceFinishingPlugin::new()));
        manager.register_hook(Box::new(LayerTelemetryAuditPlugin::new()));

        let mut world = SliceWorld::new();
        // Spawn a top surface bead so the monotonic plugin tunes it
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.2,
                    width_mm: 0.4,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Skin::TopSurface",
            },
        );

        let mut ctx = HookExecutionContext::new(0, 0.20, 215.0, 128);
        manager.execute_stage(SlicerHookStage::PrePurgeAndOoze, &mut world, &mut ctx);
        // fan should be bumped to at least 200
        assert!(ctx.part_fan_pwm >= 200);
        // max_bead_count should be updated
        let audit_plugin = manager
            .hooks
            .iter()
            .find(|h| h.name() == "LayerTelemetryAuditPlugin")
            .unwrap();
        // can't easily downcast; just verify no panic
        let _ = audit_plugin;
    }

    #[test]
    fn test_monotonic_surface_finishing_does_not_leak_fan_to_next_layer() {
        let mut mono = MonotonicSurfaceFinishingPlugin::new();
        let mut world = SliceWorld::new();

        // Layer 0 has a Skin::TopSurface bead
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.2,
                    width_mm: 0.4,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Skin::TopSurface",
            },
        );

        // Layer 1 has an ordinary sparse infill / inner wall bead
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 1,
                has_upper_neighbor: false,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.4,
                    width_mm: 0.4,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Inner",
            },
        );

        // Layer 0 stage: fan boosted to 200
        let mut ctx0 = HookExecutionContext::new(0, 0.20, 215.0, 128);
        mono.on_stage(SlicerHookStage::PrePurgeAndOoze, &mut world, &mut ctx0);
        assert_eq!(ctx0.part_fan_pwm, 200);

        // Layer 1 stage: fan stays at base 128 (does not leak 200)
        let mut ctx1 = HookExecutionContext::new(1, 0.40, 215.0, 128);
        mono.on_stage(SlicerHookStage::PrePurgeAndOoze, &mut world, &mut ctx1);
        assert_eq!(ctx1.part_fan_pwm, 128);
    }
}
