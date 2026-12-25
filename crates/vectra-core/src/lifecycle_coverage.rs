//! Lean coverage for `vectra-core::lifecycle`: `LifecycleExtension` HList const
//! evaluation and hook dispatch, `FirmwarePluginHook` HNil/HCons dispatch.

extern crate alloc;
use vectra_core::lifecycle::{FirmwarePluginHook, HCons, HNil, HookPhase, LifecycleExtension};

struct NoopExt;
impl LifecycleExtension for NoopExt {}

struct TickExt(u32);
impl LifecycleExtension for TickExt {
    const HAS_4KHZ_TICK: bool = true;
    fn on_4khz_tick(&mut self) {
        self.0 += 1;
    }
}

struct PollExt(u32);
impl LifecycleExtension for PollExt {
    const HAS_10KHZ_POLL: bool = true;
    fn on_10khz_poll(&mut self) {
        self.0 += 1;
    }
}

struct TelmExt(u32);
impl LifecycleExtension for TelmExt {
    const HAS_100HZ_TELEMETRY: bool = true;
    fn on_100hz_telemetry(&mut self) {
        self.0 += 1;
    }
}

struct SliceExt(u32);
impl LifecycleExtension for SliceExt {
    const HAS_SLICE_PASS: bool = true;
    fn on_slice_pass(&mut self) {
        self.0 += 1;
    }
}

#[test]
fn empty_tuple_has_no_hooks() {
    const { assert!(!<() as LifecycleExtension>::HAS_4KHZ_TICK) };
    const { assert!(!<() as LifecycleExtension>::HAS_10KHZ_POLL) };
    const { assert!(!<() as LifecycleExtension>::HAS_100HZ_TELEMETRY) };
    const { assert!(!<() as LifecycleExtension>::HAS_SLICE_PASS) };
}

#[test]
fn single_noop_ext_has_no_hooks() {
    let _ = NoopExt;
    const { assert!(!<NoopExt as LifecycleExtension>::HAS_4KHZ_TICK) };
    const { assert!(!<NoopExt as LifecycleExtension>::HAS_10KHZ_POLL) };
    const { assert!(!<NoopExt as LifecycleExtension>::HAS_100HZ_TELEMETRY) };
    const { assert!(!<NoopExt as LifecycleExtension>::HAS_SLICE_PASS) };
}

#[test]
fn single_tick_ext_has_only_tick() {
    const { assert!(<TickExt as LifecycleExtension>::HAS_4KHZ_TICK) };
    const { assert!(!<TickExt as LifecycleExtension>::HAS_10KHZ_POLL) };
    const { assert!(!<TickExt as LifecycleExtension>::HAS_100HZ_TELEMETRY) };
    const { assert!(!<TickExt as LifecycleExtension>::HAS_SLICE_PASS) };
}

#[test]
fn cons_list_combines_has_constants() {
    type List = (TickExt, (PollExt, TelmExt));
    const { assert!(<List as LifecycleExtension>::HAS_4KHZ_TICK) };
    const { assert!(<List as LifecycleExtension>::HAS_10KHZ_POLL) };
    const { assert!(<List as LifecycleExtension>::HAS_100HZ_TELEMETRY) };
    const { assert!(!<List as LifecycleExtension>::HAS_SLICE_PASS) };
}

#[test]
fn cons_list_with_slice_ext_has_slice_pass() {
    type List = (SliceExt, ());
    const { assert!(<List as LifecycleExtension>::HAS_SLICE_PASS) };
}

#[test]
fn cons_list_all_four_phases() {
    type List = (TickExt, (PollExt, (TelmExt, SliceExt)));
    const { assert!(<List as LifecycleExtension>::HAS_4KHZ_TICK) };
    const { assert!(<List as LifecycleExtension>::HAS_10KHZ_POLL) };
    const { assert!(<List as LifecycleExtension>::HAS_100HZ_TELEMETRY) };
    const { assert!(<List as LifecycleExtension>::HAS_SLICE_PASS) };
}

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
    let mut list = (TickExt(0), (PollExt(0), TelmExt(0)));
    list.on_4khz_tick();
    list.on_10khz_poll();
    list.on_100hz_telemetry();
    list.on_slice_pass();
    assert_eq!(list.0 .0, 1);
    assert_eq!(list.1 .0 .0, 1);
    assert_eq!(list.1 .1 .0, 1);
}

#[test]
fn cons_list_all_phases_dispatch() {
    let mut list = (TickExt(0), (PollExt(0), (TelmExt(0), SliceExt(0))));
    list.on_4khz_tick();
    list.on_10khz_poll();
    list.on_100hz_telemetry();
    list.on_slice_pass();
    assert_eq!(list.0 .0, 1);
    assert_eq!(list.1 .0 .0, 1);
    assert_eq!(list.1 .1 .0 .0, 1);
    assert_eq!(list.1 .1 .1 .0, 1);
}

#[test]
fn hook_phase_all_variants_constructible() {
    let variants = [
        HookPhase::BootInit,
        HookPhase::PreSplineEval,
        HookPhase::PostKinodynamicStep,
        HookPhase::ThermalTick,
        HookPhase::RetractAntiOoze,
        HookPhase::PurgeCycle,
        HookPhase::EmergencyFault,
    ];
    assert_eq!(variants.len(), 7);
    assert_ne!(HookPhase::BootInit, HookPhase::EmergencyFault);
    assert!((HookPhase::PurgeCycle as u8) < (HookPhase::EmergencyFault as u8));
}

struct CountingPlugin(u32);
impl FirmwarePluginHook for CountingPlugin {
    fn on_hook(&mut self, _phase: HookPhase, _context_val: i64) -> Result<(), &'static str> {
        self.0 += 1;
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
    let mut list = HCons(CountingPlugin(0), CountingPlugin(0));
    assert!(list.on_hook(HookPhase::PreSplineEval, 1).is_ok());
    assert!(list.on_hook(HookPhase::PostKinodynamicStep, 2).is_ok());
    assert!(list.on_hook(HookPhase::EmergencyFault, 99).is_ok());
    assert_eq!(list.0 .0, 3);
    assert_eq!(list.1 .0, 3);
}

#[test]
fn hcons_tuple_form_dispatches() {
    let mut list = (CountingPlugin(0), CountingPlugin(0));
    assert!(list.on_hook(HookPhase::PurgeCycle, 3).is_ok());
    assert!(list.on_hook(HookPhase::ThermalTick, 4).is_ok());
    assert_eq!(list.0 .0, 2);
    assert_eq!(list.1 .0, 2);
}

#[test]
fn hcons_with_hnil_tail_dispatches_head_only() {
    let mut list = HCons(CountingPlugin(0), HNil);
    assert!(list.on_hook(HookPhase::BootInit, 0).is_ok());
    assert_eq!(list.0 .0, 1);
}

#[test]
fn hcons_new_constructs() {
    let mut h = HCons::new(HNil, HNil);
    let mut h2 = HCons::new(CountingPlugin(0), HNil);
    assert!(h.on_hook(HookPhase::BootInit, 0).is_ok());
    assert!(h2.on_hook(HookPhase::BootInit, 0).is_ok());
    assert_eq!(h2.0 .0, 1);
}
