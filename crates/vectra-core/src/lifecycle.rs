//! Compile-Time Zero-Cost Extensions & Tree Shaking (`LifecycleExtension`).
//!
//! Firmware and slicer extensions implement `LifecycleExtension` and are composed
//! statically at compile time using variadic type-level cons-lists (`HList`: `()` and `(Head, Tail)`).
//! Through Rust/LLVM monomorphization and whole-program Link-Time Optimization (`lto = "fat"`),
//! any omitted hook evaluates its `HAS_*` boolean constant to `false` at compile time,
//! eliminating conditional branches, runtime vtables, and dead plugin code with 100% tree shaking.

/// Compile-time composable extension trait for firmware and slicer lifecycle hooks.
pub trait LifecycleExtension {
    /// True if this extension (or any node in the `HList`) implements a 4 kHz real-time motion tick.
    const HAS_4KHZ_TICK: bool = false;
    /// True if this extension implements a 10 kHz endstop / fast sensor poll tick.
    const HAS_10KHZ_POLL: bool = false;
    /// True if this extension implements a 100 Hz thermal / load-cell telemetry tick.
    const HAS_100HZ_TELEMETRY: bool = false;
    /// True if this extension implements an out-of-core Z-slab slicing pass.
    const HAS_SLICE_PASS: bool = false;

    #[inline(always)]
    fn on_4khz_tick(&mut self) {}

    #[inline(always)]
    fn on_10khz_poll(&mut self) {}

    #[inline(always)]
    fn on_100hz_telemetry(&mut self) {}

    #[inline(always)]
    fn on_slice_pass(&mut self) {}
}

/// Terminal empty node of a variadic `HList` cons-list.
impl LifecycleExtension for () {
    const HAS_4KHZ_TICK: bool = false;
    const HAS_10KHZ_POLL: bool = false;
    const HAS_100HZ_TELEMETRY: bool = false;
    const HAS_SLICE_PASS: bool = false;
}

/// Recursive variadic `HList` cons-cell `(Head, Tail)` with compile-time dead-branch elimination.
impl<Head: LifecycleExtension, Tail: LifecycleExtension> LifecycleExtension for (Head, Tail) {
    const HAS_4KHZ_TICK: bool = Head::HAS_4KHZ_TICK || Tail::HAS_4KHZ_TICK;
    const HAS_10KHZ_POLL: bool = Head::HAS_10KHZ_POLL || Tail::HAS_10KHZ_POLL;
    const HAS_100HZ_TELEMETRY: bool = Head::HAS_100HZ_TELEMETRY || Tail::HAS_100HZ_TELEMETRY;
    const HAS_SLICE_PASS: bool = Head::HAS_SLICE_PASS || Tail::HAS_SLICE_PASS;

    #[inline(always)]
    fn on_4khz_tick(&mut self) {
        if Head::HAS_4KHZ_TICK {
            self.0.on_4khz_tick();
        }
        if Tail::HAS_4KHZ_TICK {
            self.1.on_4khz_tick();
        }
    }

    #[inline(always)]
    fn on_10khz_poll(&mut self) {
        if Head::HAS_10KHZ_POLL {
            self.0.on_10khz_poll();
        }
        if Tail::HAS_10KHZ_POLL {
            self.1.on_10khz_poll();
        }
    }

    #[inline(always)]
    fn on_100hz_telemetry(&mut self) {
        if Head::HAS_100HZ_TELEMETRY {
            self.0.on_100hz_telemetry();
        }
        if Tail::HAS_100HZ_TELEMETRY {
            self.1.on_100hz_telemetry();
        }
    }

    #[inline(always)]
    fn on_slice_pass(&mut self) {
        if Head::HAS_SLICE_PASS {
            self.0.on_slice_pass();
        }
        if Tail::HAS_SLICE_PASS {
            self.1.on_slice_pass();
        }
    }
}

/// Explicit lifecycle execution phases for firmware plugins and safety hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookPhase {
    /// Cold/warm system boot and hardware initialization.
    BootInit,
    /// Immediately prior to evaluating a new VectraIR quintic spline segment.
    PreSplineEval,
    /// Immediately following a 4 kHz kinodynamic integration step.
    PostKinodynamicStep,
    /// Periodic 100 Hz thermal observer and heater duty calculation.
    ThermalTick,
    /// Fast pressure advance retraction / anti-ooze transient.
    RetractAntiOoze,
    /// Sacrificial nozzle purge, wipe, or brush pass.
    PurgeCycle,
    /// Latched safety kernel emergency fault shutdown.
    EmergencyFault,
}

/// Zero-vtable compile-time composable plugin hook trait.
pub trait FirmwarePluginHook {
    /// Dispatches a lifecycle hook notification with an associated 64-bit context value
    /// (e.g. timestamp, layer index, or fault code).
    fn on_hook(&mut self, phase: HookPhase, context_val: i64) -> Result<(), &'static str>;
}

/// Type-level terminal empty cons-cell for heterogeneous plugin lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HNil;

/// Type-level recursive cons-cell `HCons<Head, Tail>` composing heterogeneous plugin lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HCons<H, T>(pub H, pub T);

impl<H, T> HCons<H, T> {
    #[inline(always)]
    pub const fn new(head: H, tail: T) -> Self {
        Self(head, tail)
    }
}

impl FirmwarePluginHook for HNil {
    #[inline(always)]
    fn on_hook(&mut self, _phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
        Ok(())
    }
}

impl<H: FirmwarePluginHook, T: FirmwarePluginHook> FirmwarePluginHook for HCons<H, T> {
    #[inline(always)]
    fn on_hook(&mut self, phase: HookPhase, context_val: i64) -> Result<(), &'static str> {
        self.0.on_hook(phase, context_val)?;
        self.1.on_hook(phase, context_val)
    }
}

impl FirmwarePluginHook for () {
    #[inline(always)]
    fn on_hook(&mut self, _phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
        Ok(())
    }
}

impl<Head: FirmwarePluginHook, Tail: FirmwarePluginHook> FirmwarePluginHook for (Head, Tail) {
    #[inline(always)]
    fn on_hook(&mut self, phase: HookPhase, context_val: i64) -> Result<(), &'static str> {
        self.0.on_hook(phase, context_val)?;
        self.1.on_hook(phase, context_val)
    }
}

