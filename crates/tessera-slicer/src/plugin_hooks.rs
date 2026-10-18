//! Slicer Plugin & Lifecycle Hook Architecture (`plugin_hooks.rs`).
//!
//! Provides a deterministic, decoupled extension point for out-of-core slicing passes:
//! 1. `SlicerHookStage`: Enumerates exact execution lifecycle barriers.
//! 2. `HookExecutionContext`: Carries active layer elevation, thermal parameters, and bead stats.
//! 3. `SlicerPluginHook`: Trait implemented by custom plugins, diagnostics, and material overrides.
//! 4. `SlicerPluginManager`: Maintains registered hooks and dispatches events across `SliceWorld`.

extern crate alloc;
use alloc::boxed::Box;
use alloc::vec::Vec;
use crate::ecs_world::SliceWorld;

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
