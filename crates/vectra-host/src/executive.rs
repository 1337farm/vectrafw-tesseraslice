//! Dual-Core Asymmetric Multiprocessing (AMP) System Executive (`executive.rs`).
//!
//! Binds together the complete `VectraFW` and `TesseraSlice` control stack across the
//! Allwinner T113-S3 Dual-Core ARM Cortex-A7 SoC:
//! - **Core 0 (`Core0HostExecutive`)**:
//!   - Manages `TesseraStreamingPipeline` (16 MB Z-slab arena at `0x4500_0000..0x45FF_FFFF`),
//!     `IngestVault` (Zero-USB-Dependency `.vslab` eMMC vaulting), `DeterministicSafetyGatekeeper`
//!     (3D nozzle clearance cone + thermal ceilings), `LuenbergerThermalObserver`,
//!     `HiFi4DspRlsTracker` (`MSGBOX 0x0300_3000`), `VectraApiServer`, and `EmbeddedTouchUi`.
//!   - Pushes verified `TrajectorySegment`s into the lockless 64-byte aligned `SharedTrajectoryQueue`.
//! - **Core 1 (`Core1RealTimeExecutive`)**:
//!   - Executes the hard real-time $4\text{ kHz}$ ($250\ \mu\text{s}$) trajectory loop.
//!   - Pops `TrajectorySegment`s from `SharedTrajectoryQueue`, evaluates `NonCausalSplineWindowBuffer`
//!     + `ProactiveKinodynamicController` (62-tap Blackman-Harris zero-phase FIR + LPV modal map +
//!     Differential Flatness inversion), coordinates `SplitMcuHomingCoordinator`, and encodes
//!     `UART5` (Mainboard) and `UART1` (Toolhead) real-time actuation frames.

extern crate alloc;
use alloc::vec::Vec;
use crate::api_server::{FixedResponseBuffer, VectraApiServer};
use crate::dsp_msgbox::HiFi4DspRlsTracker;
use crate::event_log::EventLog;
use crate::exclude_object::ExcludeObjects;
use crate::homing_coordinator::SplitMcuHomingCoordinator;
use crate::ipc::{SharedTrajectoryQueue, TrajectorySegment, VectraIrRingBuffer, RING_CAPACITY};
use crate::job_manager::JobManager;
use crate::peripherals::Gt911TouchPoint;
use crate::ui_engine::{EmbeddedTouchUi, UiCommand, UiTelemetrySnapshot};
use tessera_slicer::ingest_vault::{QuantizedTriangleMicron, UsbIngestionStatus};
use tessera_slicer::intent_solver::{IntentVector, MultiObjectiveIntentSolver};
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::TesseraStreamingPipeline;
use vectra_core::math::crc8_tmc2209;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;
use vectra_motion::proactive_controller::{
    MotorCommandFrame, ProactiveKinodynamicController, SpatialModalMap, TrajectoryTick, Vec2i64,
};
use vectra_motion::spline_evaluator::NonCausalSplineWindowBuffer;
use vectra_safety::gatekeeper::{DeterministicSafetyGatekeeper, SafetyGateVerdict};
use vectra_safety::thermal_observer::{LuenbergerThermalObserver, ThermalObserverStatus};

/// Core 0 Application, Slicer, Safety, Network API & Touchscreen UI Executive.
pub struct Core0HostExecutive {
    pub intent: IntentVector,
    pub pipeline: TesseraStreamingPipeline,
    pub safety_gate: DeterministicSafetyGatekeeper,
    pub thermal_observer: LuenbergerThermalObserver,
    pub dsp_rls: HiFi4DspRlsTracker,
    pub ui: EmbeddedTouchUi,
    pub usb_status: UsbIngestionStatus,
    pub hotend_actual_c: f32,
    pub hotend_target_c: f32,
    pub bed_actual_c: f32,
    pub bed_target_c: f32,
    pub pos_xyz_mm: [f32; 3],
    pub active_layer: u32,
    pub total_layers: u32,
    pub bed_mesh_nm: [[i64; 5]; 5],
    pub safety_fault_code: Option<u16>,
}

impl Core0HostExecutive {
    pub fn new() -> Self {
        let default_intent = IntentVector::new(0.50, 0.75, 0.80, 0.30, 0.50);
        Self {
            intent: default_intent,
            pipeline: TesseraStreamingPipeline::new(default_intent, 220.0),
            safety_gate: DeterministicSafetyGatekeeper::new_ad5m_default(),
            thermal_observer: LuenbergerThermalObserver::ad5m_50w_ceramic_default(),
            dsp_rls: HiFi4DspRlsTracker::new_ad5m_default(),
            ui: EmbeddedTouchUi::new(),
            usb_status: UsbIngestionStatus::MountedStreamingPass1,
            hotend_actual_c: 25.0,
            hotend_target_c: 220.0,
            bed_actual_c: 25.0,
            bed_target_c: 60.0,
            pos_xyz_mm: [110.0, 110.0, 10.0],
            active_layer: 0,
            total_layers: 0,
            bed_mesh_nm: [[0; 5]; 5],
            safety_fault_code: None,
        }
    }

    /// Builds a `UiTelemetrySnapshot` for the $480 \times 272$ ARGB8888 touchscreen UI and REST API.
    pub fn snapshot_telemetry(&self) -> UiTelemetrySnapshot {
        UiTelemetrySnapshot {
            hotend_actual_c: self.hotend_actual_c,
            hotend_target_c: self.hotend_target_c,
            bed_actual_c: self.bed_actual_c,
            bed_target_c: self.bed_target_c,
            pos_xyz_mm: self.pos_xyz_mm,
            active_layer: self.active_layer,
            total_layers: self.total_layers,
            usb_status: self.usb_status,
            intent: self.intent,
            slice_profile: self.pipeline.profile,
            dsp_fx_hz: self.dsp_rls.est_fx_center_hz,
            dsp_fy_hz: self.dsp_rls.est_fy_center_hz,
            bed_mesh_nm: self.bed_mesh_nm,
            safety_fault_code: self.safety_fault_code,
        }
    }

    /// Applies a `UiCommand` originated from either the Goodix `GT911` touchscreen or `VectraApiServer`.
    pub fn apply_command(&mut self, cmd: UiCommand, homing_coord: &mut SplitMcuHomingCoordinator) {
        match cmd {
            UiCommand::SwitchTab(tab) => {
                self.ui.active_tab = tab;
            }
            UiCommand::UpdateIntentAxis { axis_index, value } => {
                match axis_index {
                    0 => self.intent.speed = value,
                    1 => self.intent.quality = value,
                    2 => self.intent.strength = value,
                    3 => self.intent.economy = value,
                    4 => self.intent.support_free = value,
                    _ => {}
                }
                self.intent = self.intent.clamped();
                self.pipeline.profile =
                    MultiObjectiveIntentSolver::solve_stage2_parameters(self.intent);
            }
            UiCommand::SetTargetTemps { hotend_c, bed_c } => {
                self.hotend_target_c = hotend_c.clamp(0.0, 280.0);
                self.bed_target_c = bed_c.clamp(0.0, 110.0);
                self.pipeline.base_nozzle_temp_c = self.hotend_target_c;
            }
            UiCommand::TriggerSplitMcuHomingXY => {
                homing_coord.begin_homing_sequence();
            }
            UiCommand::TriggerUnderBedStrainMeshProbe => {
                // Reset mesh offsets prior to H1 tare + !PB4 probing sequence
                self.bed_mesh_nm = [[0; 5]; 5];
            }
            UiCommand::TriggerUsbVaultAndJitSlice => {
                self.active_layer = 0;
            }
            UiCommand::EmergencyStop => {
                self.hotend_target_c = 0.0;
                self.bed_target_c = 0.0;
                self.safety_fault_code = Some(0x999);
            }
        }
    }

    /// Processes a Goodix `GT911` capacitive touch event and applies any resulting command.
    pub fn on_touch_event(
        &mut self,
        pt: Gt911TouchPoint,
        homing_coord: &mut SplitMcuHomingCoordinator,
    ) -> Option<UiCommand> {
        let cmd = self.ui.process_gt911_touch(pt)?;
        self.apply_command(cmd, homing_coord);
        Some(cmd)
    }

    /// Processes an HTTP/REST or Flashforge M-code network packet and applies any resulting command.
    pub fn on_network_request<const N: usize>(
        &mut self,
        req: &str,
        resp: &mut FixedResponseBuffer<N>,
        homing_coord: &mut SplitMcuHomingCoordinator,
    ) -> Option<UiCommand> {
        let snap = self.snapshot_telemetry();
        let cmd = VectraApiServer::handle_request(req, &snap, resp);
        if let Some(c) = cmd {
            self.apply_command(c, homing_coord);
        }
        cmd
    }

    /// Steps the Luenberger Thermal State Observer (`Gate 3`) at $10\text{ Hz}$.
    pub fn step_thermal_safety_observer(&mut self, hotend_pwm: u8, dt_sec: f32) -> bool {
        match self
            .thermal_observer
            .step_observer(hotend_pwm, self.hotend_actual_c, dt_sec)
        {
            ThermalObserverStatus::Nominal { .. } => true,
            ThermalObserverStatus::EmergencyShutdown { fault_code, .. } => {
                self.safety_fault_code = Some(fault_code);
                self.hotend_target_c = 0.0;
                self.bed_target_c = 0.0;
                false
            }
        }
    }

    /// Vaults raw triangles to `.vslab`, slices a layer contour, verifies every generated
    /// `VectraIrQuinticSplinePacket` through `DeterministicSafetyGatekeeper`, and pushes
    /// approved `TrajectorySegment`s into the lockless `SharedTrajectoryQueue` for Core 1.
    pub fn slice_verify_and_enqueue_layer(
        &mut self,
        raw_triangles: &[QuantizedTriangleMicron],
        sorted_vslab_buf: &mut [QuantizedTriangleMicron],
        contours: &[PolygonContour2D],
        layer_index: u32,
        total_layers: u32,
        feedrate_mm_s: f32,
        spsc_queue: &mut SharedTrajectoryQueue,
    ) -> Result<usize, u16> {
        if let Some(code) = self.safety_fault_code {
            return Err(code);
        }

        let vault = TesseraStreamingPipeline::vault_raw_triangles(raw_triangles, sorted_vslab_buf);
        self.usb_status = vault.status;
        self.active_layer = layer_index;
        self.total_layers = total_layers;

        self.pipeline
            .spawn_contour_perimeters(contours, layer_index, total_layers);
        let packets: Vec<VectraIrQuinticSplinePacket> = self
            .pipeline
            .execute_passes_and_compile_layer(layer_index, feedrate_mm_s);

        let mut pushed_count = 0usize;
        for pkt in packets {
            let p0 = pkt.eval_position(0.0);
            let p1 = pkt.eval_position(1.0);
            let flow = pkt.eval_area(0.5) * feedrate_mm_s;

            match self.safety_gate.verify_and_rasterize_segment(
                p0,
                p1,
                flow,
                pkt.target_hotend_temp_c,
                self.bed_target_c,
            ) {
                SafetyGateVerdict::Approved | SafetyGateVerdict::Clamped { .. } => {
                    let seg = TrajectorySegment {
                        poly_x: pkt.poly_x,
                        poly_y: pkt.poly_y,
                        poly_z: pkt.poly_z,
                        duration_ticks: pkt.duration_ticks,
                        target_extruder_pos: pkt.target_extruder_mm,
                    };
                    if spsc_queue.push(seg).is_ok() {
                        pushed_count += 1;
                    }
                    self.pos_xyz_mm = p1;
                }
                SafetyGateVerdict::Rejected { fault_code, .. } => {
                    self.safety_fault_code = Some(fault_code);
                    return Err(fault_code);
                }
            }
        }

        Ok(pushed_count)
    }
}

/// Core 1 Hard Real-Time $4\text{ kHz}$ ($250\ \mu\text{s}$) Kinodynamic & Inter-MCU Executive.
pub struct Core1RealTimeExecutive {
    pub controller: ProactiveKinodynamicController,
    pub window_buf: NonCausalSplineWindowBuffer,
    pub homing: SplitMcuHomingCoordinator,
    pub active_segment: Option<TrajectorySegment>,
    pub active_tick_in_segment: u32,
    pub segment_start_extruder_mm: f32,
    pub prev_motor_cmd: MotorCommandFrame,
}

impl Core1RealTimeExecutive {
    /// Nanometers per 16x microstep on CoreXY X/Y axes ($40\text{ mm}$ pulley pitch / $3200$ = $12,500\text{ nm}$).
    pub const NM_PER_COREXY_MICROSTEP: i64 = 12_500;

    pub fn new() -> Self {
        let modal = SpatialModalMap::ad5m_default();
        let controller = ProactiveKinodynamicController::new(modal, 120.0, 0.035);
        let home_tick = TrajectoryTick {
            pos_nm: Vec2i64::new(110_000_000, 110_000_000),
            extruder_pos_nm: 0,
        };
        Self {
            controller,
            window_buf: NonCausalSplineWindowBuffer::new(home_tick),
            homing: SplitMcuHomingCoordinator::new(),
            active_segment: None,
            active_tick_in_segment: 0,
            segment_start_extruder_mm: 0.0,
            prev_motor_cmd: MotorCommandFrame {
                motor_a_nm: 220_000_000,
                motor_b_nm: 0,
                extruder_cmd_nm: 0,
            },
        }
    }

    /// Executes one deterministic $250\ \mu\text{s}$ ($4\text{ kHz}$) tick on Core 1:
    /// 1. Pulls the next `TrajectorySegment` from the lockless `SharedTrajectoryQueue` if needed.
    /// 2. Advances the 129-tick non-causal lookahead window.
    /// 3. Evaluates `ProactiveKinodynamicController::solve_tick`.
    /// 4. Returns `(MotorCommandFrame, uart5_mainboard_5byte_frame)`.
    pub fn step_4khz_tick(
        &mut self,
        spsc_queue: &mut SharedTrajectoryQueue,
    ) -> (MotorCommandFrame, [u8; 5]) {
        if self.active_segment.is_none() {
            if let Some(seg) = spsc_queue.pop() {
                self.active_segment = Some(seg);
                self.active_tick_in_segment = 0;
            }
        }

        if let Some(seg) = self.active_segment {
            let denom = seg.duration_ticks.max(1) as f32;
            let u = (self.active_tick_in_segment as f32 / denom).clamp(0.0, 1.0);
            let eval_poly = |c: &[f32; 6]| -> f32 {
                ((((c[5] * u + c[4]) * u + c[3]) * u + c[2]) * u + c[1]) * u + c[0]
            };
            let x_mm = eval_poly(&seg.poly_x);
            let y_mm = eval_poly(&seg.poly_y);
            let e_mm = self.segment_start_extruder_mm
                + u * (seg.target_extruder_pos - self.segment_start_extruder_mm);

            let next_tick = TrajectoryTick {
                pos_nm: Vec2i64::new(
                    (x_mm as f64 * 1_000_000.0) as i64,
                    (y_mm as f64 * 1_000_000.0) as i64,
                ),
                extruder_pos_nm: (e_mm as f64 * 1_000_000.0) as i64,
            };
            self.window_buf.push_future_tick(next_tick);

            self.active_tick_in_segment += 1;
            if self.active_tick_in_segment > seg.duration_ticks {
                self.segment_start_extruder_mm = seg.target_extruder_pos;
                self.active_segment = None;
            }
        }

        let cmd = self.controller.solve_tick(&self.window_buf.window);
        let da_steps = ((cmd.motor_a_nm - self.prev_motor_cmd.motor_a_nm)
            / Self::NM_PER_COREXY_MICROSTEP)
            .clamp(-10, 10) as i8;
        let db_steps = ((cmd.motor_b_nm - self.prev_motor_cmd.motor_b_nm)
            / Self::NM_PER_COREXY_MICROSTEP)
            .clamp(-10, 10) as i8;
        self.prev_motor_cmd = cmd;

        let hdr = [0xB1u8, da_steps as u8, db_steps as u8, 0u8];
        let crc = crc8_tmc2209(&hdr);
        let uart5_frame = [hdr[0], hdr[1], hdr[2], hdr[3], crc];
        (cmd, uart5_frame)
    }
}

/// Unified Host Executive for the Allwinner T113-S3 Dual Cortex-A7 SoC.
///
/// Binds Core 0 (Slicer, Safety Gatekeeper, DSP RLS, UI, Network API) and Core 1
/// (Real-Time 4 kHz Kinodynamics) with the zero-copy SPSC `VectraIrRingBuffer` and
/// executes batches with vibration compensation and purge hooks.
pub struct VectraHostExecutive {
    pub core0: Core0HostExecutive,
    pub core1: Core1RealTimeExecutive,
    pub ring: VectraIrRingBuffer<RING_CAPACITY>,
    pub spsc_queue: SharedTrajectoryQueue,
    pub hook_invocation_count: u64,
    pub event_log: EventLog<64>,
    pub job_manager: JobManager,
    pub exclude_objects: ExcludeObjects,
}

impl VectraHostExecutive {
    pub fn new() -> Self {
        Self {
            core0: Core0HostExecutive::new(),
            core1: Core1RealTimeExecutive::new(),
            ring: VectraIrRingBuffer::new(),
            spsc_queue: SharedTrajectoryQueue::new(),
            hook_invocation_count: 0,
            event_log: EventLog::new(),
            job_manager: JobManager::new(),
            exclude_objects: ExcludeObjects::new(),
        }
    }

    /// Vibration mitigation hook updating HiFi4 DSP modal resonance tracking.
    #[inline(always)]
    pub fn on_vibration_hook(&mut self, pkt: &VectraIrQuinticSplinePacket) {
        self.hook_invocation_count = self.hook_invocation_count.wrapping_add(1);
        let mid = pkt.eval_position(0.5);
        let fx = self.core0.dsp_rls.est_fx_center_hz;
        let fy = self.core0.dsp_rls.est_fy_center_hz;
        self.core0
            .dsp_rls
            .update_rls_sample([mid[0], mid[1]], [110.0, 110.0], fx, fy);
    }

    /// Purge and thermal conditioning hook handling nozzle prime/shear wipe events.
    #[inline(always)]
    pub fn on_purge_hook(&mut self, pkt: &VectraIrQuinticSplinePacket) {
        self.hook_invocation_count = self.hook_invocation_count.wrapping_add(1);
        if pkt.feedforward_flags.contains(vectra_core::vectra_ir::FeedforwardEventFlags::PRE_HEAT_VOLUMETRIC_SPIKE) {
            let new_t = self.core0.hotend_target_c + 5.0;
            self.core0.hotend_target_c = if new_t > 280.0 { 280.0 } else { new_t };
        }
    }

    /// Validates `packets` through `DeterministicSafetyGatekeeper`, executes vibration
    /// and purge hooks, pushes them via zero-copy `push_batch_slice`, and steps real-time
    /// 4 kHz kinodynamic ticks on Core 1.
    pub fn execute_batch_with_vibration_and_purge_hooks(
        &mut self,
        packets: &[VectraIrQuinticSplinePacket],
    ) -> Result<usize, &'static str> {
        if packets.is_empty() {
            return Ok(0);
        }

        // Filter packets according to ExcludeObjects registry
        let mut filtered_packets = Vec::with_capacity(packets.len());
        for pkt in packets {
            if self.exclude_objects.should_skip_packet(pkt) {
                continue;
            }
            filtered_packets.push(*pkt);
        }

        if filtered_packets.is_empty() {
            return Ok(0);
        }

        // 1. Validate all packets through DeterministicSafetyGatekeeper
        for pkt in &filtered_packets {
            let p0 = pkt.eval_position(0.0);
            let p1 = pkt.eval_position(1.0);
            let duration_sec = (pkt.duration_ticks as f32) * 0.00025;
            let feedrate = if duration_sec > 0.0 { 1.0 / duration_sec } else { 100.0 };
            let flow = pkt.eval_area(0.5) * feedrate;

            match self.core0.safety_gate.verify_and_rasterize_segment(
                p0,
                p1,
                flow,
                pkt.target_hotend_temp_c,
                self.core0.bed_target_c,
            ) {
                SafetyGateVerdict::Approved | SafetyGateVerdict::Clamped { .. } => {}
                SafetyGateVerdict::Rejected { reason, .. } => {
                    return Err(reason);
                }
            }
        }

        // 2. Invoke vibration and purge hooks for the batch
        for pkt in &filtered_packets {
            self.on_vibration_hook(pkt);
            self.on_purge_hook(pkt);
        }

        // 3. Push packets via zero-copy push_batch_slice
        let pushed = self.ring.push_batch_slice(&filtered_packets);
        if pushed == 0 && !filtered_packets.is_empty() {
            return Err("IPC ring buffer capacity exceeded");
        }

        // Convert pushed packets into TrajectorySegments for the Core 1 real-time SPSC queue
        for pkt in &filtered_packets[..pushed] {
            let seg = TrajectorySegment {
                poly_x: pkt.poly_x,
                poly_y: pkt.poly_y,
                poly_z: pkt.poly_z,
                duration_ticks: pkt.duration_ticks,
                target_extruder_pos: pkt.target_extruder_mm,
            };
            let _ = self.spsc_queue.push(seg);
        }

        // 4. Execute real-time 4 kHz ticks on Core 1
        let mut ticks_to_step = 0u32;
        for pkt in &filtered_packets[..pushed] {
            ticks_to_step = ticks_to_step.saturating_add(pkt.duration_ticks.max(1));
        }
        for _ in 0..ticks_to_step.min(20_000) {
            let _ = self.core1.step_4khz_tick(&mut self.spsc_queue);
        }

        Ok(pushed)
    }
}

impl Default for VectraHostExecutive {
    fn default() -> Self {
        Self::new()
    }
}
