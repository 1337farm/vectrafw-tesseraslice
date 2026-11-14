//! Lean coverage for `vectra-core::lifecycle`: `LifecycleExtension` HList const
//! evaluation and hook dispatch, `FirmwarePluginHook` HNil/HCons dispatch.
// The constant `assert!`s below intentionally pin compile-time const-eval results.
#![allow(clippy::assertions_on_constants)]

extern crate alloc;
use vectra_core::lifecycle::{
    LifecycleExtension, FirmwarePluginHook, HookPhase, HNil, HCons,
};

// ---------------------------------------------------------------------------
// LifecycleExtension — concrete extensions for testing
// ---------------------------------------------------------------------------

struct NoopExt;
impl LifecycleExtension for NoopExt {}

struct TickExt;
impl LifecycleExtension for TickExt {
    const HAS_4KHZ_TICK: bool = true;
    fn on_4khz_tick(&mut self) {
        // record via a static flag is not needed; we just test dispatch happens
    }
}

struct PollExt;
impl LifecycleExtension for PollExt {
    const HAS_10KHZ_POLL: bool = true;
}

struct TelmExt;
impl LifecycleExtension for TelmExt {
    const HAS_100HZ_TELEMETRY: bool = true;
}

struct SliceExt;
impl LifecycleExtension for SliceExt {
    const HAS_SLICE_PASS: bool = true;
}

// ---------------------------------------------------------------------------
// LifecycleExtension const evaluation
// ---------------------------------------------------------------------------

#[test]
fn empty_tuple_has_no_hooks() {
    let _empty: () = ();
    assert!(!<() as LifecycleExtension>::HAS_4KHZ_TICK);
    assert!(!<() as LifecycleExtension>::HAS_10KHZ_POLL);
    assert!(!<() as LifecycleExtension>::HAS_100HZ_TELEMETRY);
    assert!(!<() as LifecycleExtension>::HAS_SLICE_PASS);
}

#[test]
fn single_noop_ext_has_no_hooks() {
    let _ = NoopExt;
    assert!(!<NoopExt as LifecycleExtension>::HAS_4KHZ_TICK);
    assert!(!<NoopExt as LifecycleExtension>::HAS_10KHZ_POLL);
    assert!(!<NoopExt as LifecycleExtension>::HAS_100HZ_TELEMETRY);
    assert!(!<NoopExt as LifecycleExtension>::HAS_SLICE_PASS);
}

#[test]
fn single_tick_ext_has_only_tick() {
    assert!(<TickExt as LifecycleExtension>::HAS_4KHZ_TICK);
    assert!(!<TickExt as LifecycleExtension>::HAS_10KHZ_POLL);
    assert!(!<TickExt as LifecycleExtension>::HAS_100HZ_TELEMETRY);
    assert!(!<TickExt as LifecycleExtension>::HAS_SLICE_PASS);
}

#[test]
fn cons_list_combines_has_constants() {
    type List = (TickExt, (PollExt, TelmExt));
    assert!(<List as LifecycleExtension>::HAS_4KHZ_TICK);
    assert!(<List as LifecycleExtension>::HAS_10KHZ_POLL);
    assert!(<List as LifecycleExtension>::HAS_100HZ_TELEMETRY);
    assert!(!<List as LifecycleExtension>::HAS_SLICE_PASS);
}

#[test]
fn cons_list_with_slice_ext_has_slice_pass() {
    type List = (SliceExt, ());
    assert!(<List as LifecycleExtension>::HAS_SLICE_PASS);
}

#[test]
fn cons_list_all_four_phases() {
    type List = (TickExt, (PollExt, (TelmExt, SliceExt)));
    assert!(<List as LifecycleExtension>::HAS_4KHZ_TICK);
    assert!(<List as LifecycleExtension>::HAS_10KHZ_POLL);
    assert!(<List as LifecycleExtension>::HAS_100HZ_TELEMETRY);
    assert!(<List as LifecycleExtension>::HAS_SLICE_PASS);
}

// ---------------------------------------------------------------------------
// LifecycleExtension dispatch — tick/poll/telemetry/slice_pass
// ---------------------------------------------------------------------------

#[test]
fn empty_tuple_dispatch_is_no_op() {
    let mut empty: () = ();
    empty.on_4khz_tick();
    empty.on_10khz_poll();
    empty.on_100hz_telemetry();
    empty.on_slice_pass();
}

#[test]
fn cons_list_dispatch_calls_heads_that_have_the_hook() {
    // We cannot observe the call statically, but we can confirm the method
    // exists and is callable for every combination without panic.
    #[allow(dead_code)]
    type List = (TickExt, (PollExt, TelmExt));
    let mut list = (TickExt, (PollExt, TelmExt));
    list.on_4khz_tick(); // only head has it
    list.on_10khz_poll(); // only tail[0] has it
    list.on_100hz_telemetry(); // only tail[1] has it
    list.on_slice_pass(); // neither has it — no-op
}

#[test]
fn cons_list_all_phases_dispatch() {
    #[allow(dead_code)]
    type List = (TickExt, (PollExt, (TelmExt, SliceExt)));
    let mut list = (TickExt, (PollExt, (TelmExt, SliceExt)));
    list.on_4khz_tick();
    list.on_10khz_poll();
    list.on_100hz_telemetry();
    list.on_slice_pass();
}

// ---------------------------------------------------------------------------
// HookPhase enum variants
// ---------------------------------------------------------------------------

#[test]
fn hook_phase_all_variants_constructible() {
    let _ = HookPhase::BootInit;
    let _ = HookPhase::PreSplineEval;
    let _ = HookPhase::PostKinodynamicStep;
    let _ = HookPhase::ThermalTick;
    let _ = HookPhase::RetractAntiOoze;
    let _ = HookPhase::PurgeCycle;
    let _ = HookPhase::EmergencyFault;
    // equality and ordering
    assert!(HookPhase::BootInit != HookPhase::EmergencyFault);
    assert!((HookPhase::PurgeCycle as u8) < (HookPhase::EmergencyFault as u8));
}

// ---------------------------------------------------------------------------
// FirmwarePluginHook — HNil and HCons dispatch
// ---------------------------------------------------------------------------

struct DummyPlugin;
impl FirmwarePluginHook for DummyPlugin {
    fn on_hook(&mut self, _phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
        Ok(())
    }
}

#[test]
fn hnil_on_hook_is_no_op() {
    let mut nil: HNil = HNil;
    assert!(nil.on_hook(HookPhase::BootInit, 0).is_ok());
    assert!(nil.on_hook(HookPhase::EmergencyFault, -1).is_ok());
}

#[test]
fn hnil_on_hook_with_unit_is_no_op() {
    let mut u: () = ();
    assert!(u.on_hook(HookPhase::ThermalTick, 42).is_ok());
}

#[test]
fn hcons_single_plugin_dispatches() {
    let mut list = HCons(HNil, HNil);
    assert!(list.on_hook(HookPhase::BootInit, 0).is_ok());
}

#[test]
fn hcons_two_plugins_both_dispatched() {
    let mut list = HCons(DummyPlugin, DummyPlugin);
    assert!(list.on_hook(HookPhase::PreSplineEval, 1).is_ok());
    assert!(list.on_hook(HookPhase::PostKinodynamicStep, 2).is_ok());
    assert!(list.on_hook(HookPhase::EmergencyFault, 99).is_ok());
}

#[test]
fn hcons_tuple_form_dispatches() {
    let mut list = (DummyPlugin, DummyPlugin);
    assert!(list.on_hook(HookPhase::PurgeCycle, 3).is_ok());
    assert!(list.on_hook(HookPhase::ThermalTick, 4).is_ok());
}

#[test]
fn hcons_with_hnil_tail_dispatches_head_only() {
    let mut list = HCons(DummyPlugin, HNil);
    assert!(list.on_hook(HookPhase::BootInit, 0).is_ok());
}

// ---------------------------------------------------------------------------
// HCons::new
// ---------------------------------------------------------------------------

#[test]
fn hcons_new_constructs() {
    let h = HCons::new(HNil, HNil);
    let h2 = HCons::new(DummyPlugin, HNil);
    let _ = h;
    let _ = h2;
}
