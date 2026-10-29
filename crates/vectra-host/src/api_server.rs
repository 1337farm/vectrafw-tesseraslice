//! Network Control, Slicing & Telemetry API Server (`api_server.rs`).
//!
//! Operates over the Allwinner T113-S3 `EMAC` (`0x0450_0000` 10/100M Ethernet) and
//! `SMHC1` (`0x0402_1000` Realtek 2.4 GHz 802.11b/g/n SDIO Wi-Fi) interfaces:
//! - REST/JSON HTTP v1 Endpoints:
//!   - `GET /api/v1/status`: Returns live nozzle/bed thermals, USB `.vslab` vault state,
//!     active Brick-Stacking / Pareto intent profile, HiFi4 DSP RLS frequencies, and SafetyKernel status.
//!   - `POST /api/v1/intent`: Updates the 5-axis `IntentVector` via GBNF-validated JSON.
//!   - `POST /api/v1/slm_prompt`: Compiles a natural-language user prompt via `NeuroSymbolicSlmCompiler`.
//!   - `POST /api/v1/homing`: Initiates the Split-MCU X/Y Homing Loop (`110 mm` origin, $\le 625\text{ nm}$ latch).
//!   - `POST /api/v1/bed_mesh/probe`: Initiates the Under-Bed 4-Point Strain Gauge (`Sub-MCU U7`) mesh probe.
//!   - `POST /api/v1/emergency_stop`: Triggers immediate hardware power-gate & step-DMA shutdown.
//! - Flashforge Legacy TCP Control (`~M105`, `~M114`, `~M115`, `~M119`) for slicer network discovery.

use crate::ui_engine::{UiCommand, UiTelemetrySnapshot};
use core::fmt::Write;
use tessera_slicer::ingest_vault::UsbIngestionStatus;
use tessera_slicer::slm_gbnf_compiler::NeuroSymbolicSlmCompiler;

/// Fixed-capacity `no_std` UTF-8 response buffer for zero-heap HTTP/TCP packet formatting.
pub struct FixedResponseBuffer<const N: usize> {
    pub bytes: [u8; N],
    pub len: usize,
}

impl<const N: usize> Default for FixedResponseBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> FixedResponseBuffer<N> {
    pub const fn new() -> Self {
        Self {
            bytes: [0u8; N],
            len: 0,
        }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for FixedResponseBuffer<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let raw = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let to_copy = raw.len().min(avail);
        self.bytes[self.len..self.len + to_copy].copy_from_slice(&raw[..to_copy]);
        self.len += to_copy;
        Ok(())
    }
}

/// Stateless REST/HTTP & Flashforge M-Code Network API Dispatcher on Core 0.
pub struct VectraApiServer;

impl VectraApiServer {
    /// Processes an incoming HTTP/REST or Flashforge TCP request payload, writes the response
    /// into `resp`, and optionally emits a `UiCommand` for the Core 0 executive.
    pub fn handle_request<const N: usize>(
        request_str: &str,
        telemetry: &UiTelemetrySnapshot,
        resp: &mut FixedResponseBuffer<N>,
    ) -> Option<UiCommand> {
        resp.len = 0;
        let trimmed = request_str.trim();

        // 1. Flashforge Legacy TCP Discovery & Telemetry Commands (~M105, ~M115, ~M114, ~M119)
        if trimmed.starts_with("~M105") {
            let _ = write!(
                resp,
                "CMD M105 Received.\r\nT0:{:.1}/{:.1} B:{:.1}/{:.1}\r\nok\r\n",
                telemetry.hotend_actual_c,
                telemetry.hotend_target_c,
                telemetry.bed_actual_c,
                telemetry.bed_target_c
            );
            return None;
        }
        if trimmed.starts_with("~M115") {
            let _ = write!(
                resp,
                "CMD M115 Received.\r\nMachine Type: Flashforge Adventurer 5M (VectraFW Bare-Metal + TesseraSlice)\r\nFirmware: v0.1.0-no_std\r\nX: 220 Y: 220 Z: 220\r\nok\r\n"
            );
            return None;
        }
        if trimmed.starts_with("~M114") {
            let _ = write!(
                resp,
                "CMD M114 Received.\r\nX:{:.3} Y:{:.3} Z:{:.3}\r\nok\r\n",
                telemetry.pos_xyz_mm[0], telemetry.pos_xyz_mm[1], telemetry.pos_xyz_mm[2]
            );
            return None;
        }
        if trimmed.starts_with("~M486") || trimmed.starts_with("M486") {
            let _ = write!(resp, "CMD M486 Received.\r\nok\r\n");
            return None;
        }

        // 2. HTTP / REST v1 Endpoints
        if trimmed.starts_with("GET /api/v1/status") {
            let usb_safe = matches!(
                telemetry.usb_status,
                UsbIngestionStatus::SafeToRemoveUnmounted { .. }
            );
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"firmware\":\"VectraFW\",\"slicer\":\"TesseraSlice\",\"hotend_c\":{:.1},\"hotend_target_c\":{:.1},\"bed_c\":{:.1},\"bed_target_c\":{:.1},\"usb_safe_to_remove\":{},\"brick_stacking\":{},\"perimeters\":{},\"dsp_fx_hz\":{:.2},\"dsp_fy_hz\":{:.2},\"safety_ok\":{}}}",
                telemetry.hotend_actual_c,
                telemetry.hotend_target_c,
                telemetry.bed_actual_c,
                telemetry.bed_target_c,
                usb_safe,
                telemetry.slice_profile.enable_brick_stacking,
                telemetry.slice_profile.perimeter_count,
                telemetry.dsp_fx_hz,
                telemetry.dsp_fy_hz,
                telemetry.safety_fault_code.is_none()
            );
            return None;
        }

        if trimmed.starts_with("POST /api/v1/emergency_stop") {
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"status\":\"emergency_stopped\"}}"
            );
            return Some(UiCommand::EmergencyStop);
        }

        if trimmed.starts_with("POST /api/v1/homing") {
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"status\":\"split_mcu_homing_started\",\"origin_mm\":110.0,\"max_uncertainty_nm\":625}}"
            );
            return Some(UiCommand::TriggerSplitMcuHomingXY);
        }

        if trimmed.starts_with("POST /api/v1/bed_mesh/probe") {
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"status\":\"under_bed_u7_strain_probe_started\",\"tare_cmd\":\"H1\",\"trigger_grams\":\"200-216\"}}"
            );
            return Some(UiCommand::TriggerUnderBedStrainMeshProbe);
        }

        if trimmed.starts_with("POST /api/v1/print/start") {
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"status\":\"vslab_vault_and_jit_slice_started\"}}"
            );
            return Some(UiCommand::TriggerUsbVaultAndJitSlice);
        }

        if trimmed.starts_with("POST /api/v1/intent") {
            if let Some(body_idx) = trimmed.find('{') {
                if let Ok(compiled) =
                    NeuroSymbolicSlmCompiler::parse_gbnf_json(&trimmed[body_idx..])
                {
                    let _ = write!(
                        resp,
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"status\":\"intent_updated\",\"strength\":{:.2}}}",
                        compiled.intent.strength
                    );
                    return Some(UiCommand::UpdateIntentAxis {
                        axis_index: 2,
                        value: compiled.intent.strength,
                    });
                }
            }
            let _ = write!(
                resp,
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\n\r\n{{\"error\":\"invalid_gbnf_intent_json\"}}"
            );
            return None;
        }

        if trimmed.starts_with("POST /api/v1/slm_prompt") {
            let body = trimmed.split("\r\n\r\n").nth(1).unwrap_or(trimmed);
            let compiled = NeuroSymbolicSlmCompiler::compile_natural_language_prompt(body);
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"status\":\"prompt_compiled\",\"speed\":{:.2},\"quality\":{:.2},\"strength\":{:.2}}}",
                compiled.intent.speed, compiled.intent.quality, compiled.intent.strength
            );
            return Some(UiCommand::UpdateIntentAxis {
                axis_index: 2,
                value: compiled.intent.strength,
            });
        }

        if trimmed.starts_with("POST /printer/gcode/script") {
            let _ = write!(
                resp,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{{\"result\":\"ok\"}}"
            );
            return None;
        }

        let _ = write!(
            resp,
            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{{\"error\":\"not_found\"}}"
        );
        None
    }
}
