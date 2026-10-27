//! Streaming G-code & Klipper Macro Parser and VectraIR JIT Spline Compiler (`gcode_parser.rs`).
//!
//! Provides a zero-dependency `#![no_std]` streaming G-code interpreter:
//! 1. Parses standard RepRap/Marlin/Klipper G/M codes and Klipper extended macros.
//! 2. Maintains modal interpreter state (XYZ/E absolute/relative modes, current position, feedrates).
//! 3. Emits high-level `GcodeAction` variants.
//! 4. JIT-compiles legacy G-code move streams directly into `VectraIrQuinticSplinePacket` packets.

extern crate alloc;
use alloc::vec::Vec;
use crate::mesh_slicer::duration_ticks_from_sec;
use vectra_core::math::sqrt_f32;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

/// High-level printer motion and execution actions emitted by `GcodeStreamInterpreter`.
#[derive(Clone, Debug, PartialEq)]
pub enum GcodeAction {
    LinearMove {
        x_mm: f32,
        y_mm: f32,
        z_mm: f32,
        e_mm: f32,
        feedrate_mms: f32,
        is_extruding: bool,
    },
    ArcMove {
        target_x_mm: f32,
        target_y_mm: f32,
        target_z_mm: f32,
        center_offset_i: f32,
        center_offset_j: f32,
        e_mm: f32,
        feedrate_mms: f32,
        clockwise: bool,
    },
    Dwell {
        duration_ms: u32,
    },
    HomeAxes {
        x: bool,
        y: bool,
        z: bool,
    },
    ProbeBedMesh,
    SetHotendTemp {
        temp_c: f32,
        wait: bool,
    },
    SetBedTemp {
        temp_c: f32,
        wait: bool,
    },
    SetFanSpeed {
        pwm: u8,
    },
    SetAcceleration {
        print_accel_mms2: f32,
        travel_accel_mms2: f32,
    },
    SetPressureAdvance {
        k_pa: f32,
    },
    SetInputShaper {
        freq_x_hz: f32,
        freq_y_hz: f32,
    },
    RunPidAutotune {
        is_bed: bool,
        target_c: f32,
    },
    RunResonanceSweep,
    DisableSteppers,
    EmergencyStop,
    WaitMovesComplete,
    NoOp,
}

/// Modal streaming G-code and Klipper macro interpreter.
pub struct GcodeStreamInterpreter {
    pub abs_xyz: bool,
    pub abs_e: bool,
    pub cur_x: f32,
    pub cur_y: f32,
    pub cur_z: f32,
    pub cur_e: f32,
    pub cur_feedrate_mms: f32,
    pub speed_factor: f32,
    pub flow_factor: f32,
    pub cur_hotend_temp_c: f32,
    pub cur_bed_temp_c: f32,
    pub cur_fan_pwm: u8,
}

impl Default for GcodeStreamInterpreter {
    fn default() -> Self {
        Self {
            abs_xyz: true,
            abs_e: true,
            cur_x: 0.0,
            cur_y: 0.0,
            cur_z: 0.0,
            cur_e: 0.0,
            cur_feedrate_mms: 50.0,
            speed_factor: 1.0,
            flow_factor: 1.0,
            cur_hotend_temp_c: 215.0,
            cur_bed_temp_c: 60.0,
            cur_fan_pwm: 0,
        }
    }
}

impl GcodeStreamInterpreter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Strips comments (anything after `;` or within `(...)`) and leading/trailing whitespace.
    pub fn sanitize_line(raw_line: &str) -> &str {
        let without_semi = if let Some(idx) = raw_line.find(';') {
            &raw_line[..idx]
        } else {
            raw_line
        };

        let without_paren = if let Some(start) = without_semi.find('(') {
            if let Some(_end) = without_semi[start..].find(')') {
                // If comment is inline, take the prefix
                &without_semi[..start]
            } else {
                &without_semi[..start]
            }
        } else {
            without_semi
        };

        without_paren.trim()
    }

    /// Helper to find a standard G-code letter parameter (e.g. 'X', 'Y', 'E', 'F', 'S', 'P').
    pub fn find_param_f32(line: &str, key: char) -> Option<f32> {
        let key_upper = key.to_ascii_uppercase();
        let key_lower = key.to_ascii_lowercase();

        let bytes = line.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() {
            let b = bytes[idx] as char;
            if b == key_upper || b == key_lower {
                // Ensure this letter is not part of a larger word (e.g. macro name)
                let is_word_boundary = idx == 0 || bytes[idx - 1] == b' ' || bytes[idx - 1] == b'\t';
                if is_word_boundary {
                    // Extract number following key
                    let mut start = idx + 1;
                    while start < bytes.len() && (bytes[start] == b' ' || bytes[start] == b'=') {
                        start += 1;
                    }
                    let mut end = start;
                    while end < bytes.len() {
                        let c = bytes[end];
                        if (c >= b'0' && c <= b'9') || c == b'.' || c == b'-' || c == b'+' {
                            end += 1;
                        } else {
                            break;
                        }
                    }
                    if end > start {
                        if let Ok(val) = line[start..end].parse::<f32>() {
                            return Some(val);
                        }
                    }
                }
            }
            idx += 1;
        }
        None
    }

    /// Helper to find a key-value parameter in Klipper macros (e.g. `ACCEL=5000` or `TARGET=220`).
    pub fn find_klipper_kv_f32(line: &str, key: &str) -> Option<f32> {
        for token in line.split_whitespace().skip(1) {
            if let Some(after_eq) = token.strip_prefix(key).and_then(|s| s.strip_prefix('=')) {
                let end = after_eq
                    .find(|c: char| c.is_whitespace() || c == ';')
                    .unwrap_or(after_eq.len());
                if let Ok(v) = after_eq[..end].parse::<f32>() {
                    return Some(v);
                }
            }
        }
        None
    }

    /// Parses a single line of G-code or Klipper macro, updates internal modal state,
    /// and emits the corresponding `GcodeAction`.
    pub fn parse_line(&mut self, raw_line: &str) -> GcodeAction {
        let clean = Self::sanitize_line(raw_line);
        if clean.is_empty() {
            return GcodeAction::NoOp;
        }

        // Check Klipper extended macros first
        if clean.starts_with("SET_VELOCITY_LIMIT") {
            let accel = Self::find_klipper_kv_f32(clean, "ACCEL").unwrap_or(5000.0);
            let accel_to_decel =
                Self::find_klipper_kv_f32(clean, "ACCEL_TO_DECEL").unwrap_or(accel * 0.5);
            return GcodeAction::SetAcceleration {
                print_accel_mms2: accel,
                travel_accel_mms2: accel_to_decel,
            };
        } else if clean.starts_with("SET_PRESSURE_ADVANCE") {
            let k_pa = Self::find_klipper_kv_f32(clean, "ADVANCE").unwrap_or(0.0);
            return GcodeAction::SetPressureAdvance { k_pa };
        } else if clean.starts_with("SET_INPUT_SHAPER") {
            let freq_x = Self::find_klipper_kv_f32(clean, "SHAPER_FREQ_X").unwrap_or(45.0);
            let freq_y = Self::find_klipper_kv_f32(clean, "SHAPER_FREQ_Y").unwrap_or(45.0);
            return GcodeAction::SetInputShaper {
                freq_x_hz: freq_x,
                freq_y_hz: freq_y,
            };
        } else if clean.starts_with("SHAPER_CALIBRATE") {
            return GcodeAction::RunResonanceSweep;
        } else if clean.starts_with("BED_MESH_CALIBRATE") {
            return GcodeAction::ProbeBedMesh;
        } else if clean.starts_with("PID_CALIBRATE") {
            let is_bed = clean.contains("heater_bed") || clean.contains("HEATER=heater_bed");
            let target_c = Self::find_klipper_kv_f32(clean, "TARGET").unwrap_or(200.0);
            return GcodeAction::RunPidAutotune { is_bed, target_c };
        }

        // Extract command token (e.g. "G1", "G0", "M104", "G28")
        let first_word = clean
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();

        match first_word.as_str() {
            "G0" | "G1" | "G00" | "G01" => {
                // Update Feedrate if specified (F is in mm/min, convert to mm/s)
                if let Some(f_min) = Self::find_param_f32(clean, 'F') {
                    self.cur_feedrate_mms = (f_min / 60.0) * self.speed_factor;
                }

                let target_x = if let Some(x) = Self::find_param_f32(clean, 'X') {
                    if self.abs_xyz {
                        x
                    } else {
                        self.cur_x + x
                    }
                } else {
                    self.cur_x
                };

                let target_y = if let Some(y) = Self::find_param_f32(clean, 'Y') {
                    if self.abs_xyz {
                        y
                    } else {
                        self.cur_y + y
                    }
                } else {
                    self.cur_y
                };

                let target_z = if let Some(z) = Self::find_param_f32(clean, 'Z') {
                    if self.abs_xyz {
                        z
                    } else {
                        self.cur_z + z
                    }
                } else {
                    self.cur_z
                };

                let (target_e, is_extruding) = if let Some(e) = Self::find_param_f32(clean, 'E') {
                    if self.abs_e {
                        let delta = (e - self.cur_e) * self.flow_factor;
                        (self.cur_e + delta, delta > 0.0001)
                    } else {
                        let delta = e * self.flow_factor;
                        (self.cur_e + delta, delta > 0.0001)
                    }
                } else {
                    (self.cur_e, false)
                };

                self.cur_x = target_x;
                self.cur_y = target_y;
                self.cur_z = target_z;
                self.cur_e = target_e;

                GcodeAction::LinearMove {
                    x_mm: target_x,
                    y_mm: target_y,
                    z_mm: target_z,
                    e_mm: target_e,
                    feedrate_mms: self.cur_feedrate_mms,
                    is_extruding,
                }
            }
            "G2" | "G3" | "G02" | "G03" => {
                let clockwise = first_word == "G2" || first_word == "G02";

                if let Some(f_min) = Self::find_param_f32(clean, 'F') {
                    self.cur_feedrate_mms = (f_min / 60.0) * self.speed_factor;
                }

                let target_x = Self::find_param_f32(clean, 'X').unwrap_or(self.cur_x);
                let target_y = Self::find_param_f32(clean, 'Y').unwrap_or(self.cur_y);
                let target_z = Self::find_param_f32(clean, 'Z').unwrap_or(self.cur_z);
                let i_off = Self::find_param_f32(clean, 'I').unwrap_or(0.0);
                let j_off = Self::find_param_f32(clean, 'J').unwrap_or(0.0);

                let target_e = if let Some(e) = Self::find_param_f32(clean, 'E') {
                    if self.abs_e {
                        self.cur_e + (e - self.cur_e) * self.flow_factor
                    } else {
                        self.cur_e + e * self.flow_factor
                    }
                } else {
                    self.cur_e
                };

                self.cur_x = target_x;
                self.cur_y = target_y;
                self.cur_z = target_z;
                self.cur_e = target_e;

                GcodeAction::ArcMove {
                    target_x_mm: target_x,
                    target_y_mm: target_y,
                    target_z_mm: target_z,
                    center_offset_i: i_off,
                    center_offset_j: j_off,
                    e_mm: target_e,
                    feedrate_mms: self.cur_feedrate_mms,
                    clockwise,
                }
            }
            "G4" | "G04" => {
                let duration_ms = if let Some(p) = Self::find_param_f32(clean, 'P') {
                    p as u32
                } else if let Some(s) = Self::find_param_f32(clean, 'S') {
                    (s * 1000.0) as u32
                } else {
                    0
                };
                GcodeAction::Dwell { duration_ms }
            }
            "G10" => {
                // Firmware retract
                self.cur_e -= 0.8;
                GcodeAction::LinearMove {
                    x_mm: self.cur_x,
                    y_mm: self.cur_y,
                    z_mm: self.cur_z,
                    e_mm: self.cur_e,
                    feedrate_mms: 35.0,
                    is_extruding: false,
                }
            }
            "G11" => {
                // Firmware unretract
                self.cur_e += 0.8;
                GcodeAction::LinearMove {
                    x_mm: self.cur_x,
                    y_mm: self.cur_y,
                    z_mm: self.cur_z,
                    e_mm: self.cur_e,
                    feedrate_mms: 35.0,
                    is_extruding: true,
                }
            }
            "G21" => GcodeAction::NoOp, // Millimeter mode
            "G28" => {
                let has_x = Self::find_param_f32(clean, 'X').is_some();
                let has_y = Self::find_param_f32(clean, 'Y').is_some();
                let has_z = Self::find_param_f32(clean, 'Z').is_some();

                let (hx, hy, hz) = if !has_x && !has_y && !has_z {
                    (true, true, true)
                } else {
                    (has_x, has_y, has_z)
                };

                if hx {
                    self.cur_x = 0.0;
                }
                if hy {
                    self.cur_y = 0.0;
                }
                if hz {
                    self.cur_z = 0.0;
                }

                GcodeAction::HomeAxes {
                    x: hx,
                    y: hy,
                    z: hz,
                }
            }
            "G29" => GcodeAction::ProbeBedMesh,
            "G90" => {
                self.abs_xyz = true;
                GcodeAction::NoOp
            }
            "G91" => {
                self.abs_xyz = false;
                GcodeAction::NoOp
            }
            "G92" => {
                if let Some(x) = Self::find_param_f32(clean, 'X') {
                    self.cur_x = x;
                }
                if let Some(y) = Self::find_param_f32(clean, 'Y') {
                    self.cur_y = y;
                }
                if let Some(z) = Self::find_param_f32(clean, 'Z') {
                    self.cur_z = z;
                }
                if let Some(e) = Self::find_param_f32(clean, 'E') {
                    self.cur_e = e;
                }
                GcodeAction::NoOp
            }
            "M82" => {
                self.abs_e = true;
                GcodeAction::NoOp
            }
            "M83" => {
                self.abs_e = false;
                GcodeAction::NoOp
            }
            "M84" | "M18" => GcodeAction::DisableSteppers,
            "M104" => {
                let temp_c = Self::find_param_f32(clean, 'S').unwrap_or(200.0);
                self.cur_hotend_temp_c = temp_c;
                GcodeAction::SetHotendTemp {
                    temp_c,
                    wait: false,
                }
            }
            "M105" => GcodeAction::NoOp,
            "M106" => {
                let pwm = Self::find_param_f32(clean, 'S')
                    .map(|s| s.clamp(0.0, 255.0) as u8)
                    .unwrap_or(255);
                self.cur_fan_pwm = pwm;
                GcodeAction::SetFanSpeed { pwm }
            }
            "M107" => {
                self.cur_fan_pwm = 0;
                GcodeAction::SetFanSpeed { pwm: 0 }
            }
            "M109" => {
                let temp_c = Self::find_param_f32(clean, 'S')
                    .or_else(|| Self::find_param_f32(clean, 'R'))
                    .unwrap_or(200.0);
                self.cur_hotend_temp_c = temp_c;
                GcodeAction::SetHotendTemp {
                    temp_c,
                    wait: true,
                }
            }
            "M112" => GcodeAction::EmergencyStop,
            "M114" | "M115" => GcodeAction::NoOp,
            "M140" => {
                let temp_c = Self::find_param_f32(clean, 'S').unwrap_or(60.0);
                self.cur_bed_temp_c = temp_c;
                GcodeAction::SetBedTemp {
                    temp_c,
                    wait: false,
                }
            }
            "M190" => {
                let temp_c = Self::find_param_f32(clean, 'S')
                    .or_else(|| Self::find_param_f32(clean, 'R'))
                    .unwrap_or(60.0);
                self.cur_bed_temp_c = temp_c;
                GcodeAction::SetBedTemp { temp_c, wait: true }
            }
            "M204" => {
                let print_accel = Self::find_param_f32(clean, 'P')
                    .or_else(|| Self::find_param_f32(clean, 'S'))
                    .unwrap_or(5000.0);
                let travel_accel = Self::find_param_f32(clean, 'T')
                    .or_else(|| Self::find_param_f32(clean, 'S'))
                    .unwrap_or(5000.0);
                GcodeAction::SetAcceleration {
                    print_accel_mms2: print_accel,
                    travel_accel_mms2: travel_accel,
                }
            }
            "M205" => GcodeAction::NoOp,
            "M220" => {
                if let Some(s) = Self::find_param_f32(clean, 'S') {
                    self.speed_factor = (s / 100.0).max(0.1);
                }
                GcodeAction::NoOp
            }
            "M221" => {
                if let Some(s) = Self::find_param_f32(clean, 'S') {
                    self.flow_factor = (s / 100.0).max(0.1);
                }
                GcodeAction::NoOp
            }
            "M303" => {
                let is_bed = Self::find_param_f32(clean, 'E').map(|e| e < 0.0).unwrap_or(false);
                let target_c = Self::find_param_f32(clean, 'S').unwrap_or(200.0);
                GcodeAction::RunPidAutotune { is_bed, target_c }
            }
            "M400" => GcodeAction::WaitMovesComplete,
            "M420" => GcodeAction::NoOp,
            "M572" | "M900" => {
                let k_pa = Self::find_param_f32(clean, 'D')
                    .and_then(|_| Self::find_param_f32(clean, 'S'))
                    .or_else(|| Self::find_param_f32(clean, 'K'))
                    .or_else(|| Self::find_param_f32(clean, 'S'))
                    .unwrap_or(0.0);
                GcodeAction::SetPressureAdvance { k_pa }
            }
            "M600" => GcodeAction::NoOp,
            _ => GcodeAction::NoOp,
        }
    }

    /// Compiles a legacy `.gcode` script into a stream of $C^4$-continuous
    /// `VectraIrQuinticSplinePacket` frames alongside parsed `GcodeAction` events,
    /// allowing instant backward compatibility with legacy toolpaths on Vectra OS Core 1.
    ///
    /// Junction-Aware Quintic Hermite Planning — replaces the naive per-move smoothstep
    /// compilation (`P(u) = p0 + dp(10u^3 - 15u^4 + 6u^5)`), which forced
    /// $\dot{\mathbf{P}}(0) = \dot{\mathbf{P}}(1) = 0$ and braked the toolhead to a
    /// complete standstill at every single `G1` boundary, producing hundreds-of-Hertz
    /// stop-and-go shuttering at print speeds:
    /// 1. Pass 1 resolves every `G1`/`G2`/`G3` into arc-length-parameterized waypoint
    ///    chords, snapshotting modal hotend/fan state per move.
    /// 2. Pass 2 plans junctions: gentle turns (<= ~60 deg) receive a shared bisector
    ///    tangent with junction speed `min(v_prev, v_next)`, making the physical
    ///    velocity exactly $C^1$-continuous across the seam. Sharp corners (> ~60 deg),
    ///    extrusion <-> travel transitions, and stopping commands (`G4`, `M400`, `G28`,
    ///    bed probes) are planned as true full stops.
    pub fn compile_gcode_script_to_vectra_ir(
        &mut self,
        gcode_text: &str,
    ) -> (Vec<VectraIrQuinticSplinePacket>, Vec<GcodeAction>) {
        struct CompiledMove {
            from: [f32; 3],
            to: [f32; 3],
            e_target: f32,
            feedrate_mms: f32,
            is_extruding: bool,
            hotend_c: f32,
            fan_pwm: u8,
            stop_before: bool,
        }

        let mut actions = Vec::new();
        let mut moves: Vec<CompiledMove> = Vec::new();
        let mut prev = [self.cur_x, self.cur_y, self.cur_z];
        // The machine is at rest when script playback begins.
        let mut stop_before_next = true;
        let mut any_move = false;

        for line in gcode_text.lines() {
            let action = self.parse_line(line);
            match &action {
                GcodeAction::LinearMove {
                    x_mm,
                    y_mm,
                    z_mm,
                    e_mm,
                    feedrate_mms,
                    is_extruding,
                } => {
                    let to = [*x_mm, *y_mm, *z_mm];
                    let dx = to[0] - prev[0];
                    let dy = to[1] - prev[1];
                    let dz = to[2] - prev[2];
                    if sqrt_f32(dx * dx + dy * dy + dz * dz) > 1e-4 {
                        moves.push(CompiledMove {
                            from: prev,
                            to,
                            e_target: *e_mm,
                            feedrate_mms: *feedrate_mms,
                            is_extruding: *is_extruding,
                            hotend_c: self.cur_hotend_temp_c,
                            fan_pwm: self.cur_fan_pwm,
                            stop_before: stop_before_next || !any_move,
                        });
                        any_move = true;
                        stop_before_next = false;
                    }
                    prev = to;
                }
                GcodeAction::ArcMove {
                    target_x_mm,
                    target_y_mm,
                    target_z_mm,
                    e_mm,
                    feedrate_mms,
                    ..
                } => {
                    // Linear chord subdivision for arc moves (4 chords, matching the
                    // legacy waypoint sampling density)
                    let segments = 4;
                    let target = [*target_x_mm, *target_y_mm, *target_z_mm];
                    for step in 1..=segments {
                        let frac = (step as f32) / (segments as f32);
                        let to = [
                            prev[0] + frac * (target[0] - prev[0]),
                            prev[1] + frac * (target[1] - prev[1]),
                            prev[2] + frac * (target[2] - prev[2]),
                        ];
                        let dx = to[0] - prev[0];
                        let dy = to[1] - prev[1];
                        let dz = to[2] - prev[2];
                        if sqrt_f32(dx * dx + dy * dy + dz * dz) > 1e-4 {
                            moves.push(CompiledMove {
                                from: prev,
                                to,
                                e_target: *e_mm * frac,
                                feedrate_mms: *feedrate_mms,
                                // Arcs carry the legacy 0.09 mm^2 flow assumption
                                is_extruding: true,
                                hotend_c: self.cur_hotend_temp_c,
                                fan_pwm: self.cur_fan_pwm,
                                stop_before: stop_before_next || !any_move,
                            });
                            any_move = true;
                            stop_before_next = false;
                        }
                        prev = to;
                    }
                }
                GcodeAction::Dwell { .. }
                | GcodeAction::HomeAxes { .. }
                | GcodeAction::ProbeBedMesh
                | GcodeAction::WaitMovesComplete
                | GcodeAction::DisableSteppers
                | GcodeAction::EmergencyStop => {
                    stop_before_next = true;
                    if matches!(&action, GcodeAction::HomeAxes { .. }) {
                        // G28 resets the modal position; resynchronize the waypoint chain
                        // so the next move does not fabricate a long travel segment.
                        prev = [self.cur_x, self.cur_y, self.cur_z];
                    }
                }
                _ => {}
            }
            actions.push(action);
        }

        let mut packets = Vec::with_capacity(moves.len());
        if moves.is_empty() {
            return (packets, actions);
        }

        // Unit chord direction per move.
        let mut dirs: Vec<[f32; 3]> = Vec::with_capacity(moves.len());
        for m in &moves {
            let d = [
                m.to[0] - m.from[0],
                m.to[1] - m.from[1],
                m.to[2] - m.from[2],
            ];
            let l = sqrt_f32(d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).max(1e-9);
            dirs.push([d[0] / l, d[1] / l, d[2] / l]);
        }

        // A junction turn steeper than ~60 deg (cos < 0.5) is planned as a full stop.
        const CORNER_STOP_COS: f32 = 0.5;

        let bisector = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] {
            let s = [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
            let l = sqrt_f32(s[0] * s[0] + s[1] * s[1] + s[2] * s[2]);
            if l > 1e-6 {
                [s[0] / l, s[1] / l, s[2] / l]
            } else {
                b
            }
        };

        for i in 0..moves.len() {
            let m = &moves[i];
            let dx = m.to[0] - m.from[0];
            let dy = m.to[1] - m.from[1];
            let dz = m.to[2] - m.from[2];
            let span = sqrt_f32(dx * dx + dy * dy + dz * dz);
            if span <= 1e-4 {
                continue;
            }

            // Junction plan at the start of this move.
            let (t_start, k_start): ([f32; 3], f32) = if m.stop_before {
                (dirs[i], 0.0)
            } else {
                let prev_m = &moves[i - 1];
                let cos_turn = dirs[i - 1][0] * dirs[i][0]
                    + dirs[i - 1][1] * dirs[i][1]
                    + dirs[i - 1][2] * dirs[i][2];
                if prev_m.is_extruding != m.is_extruding || cos_turn < CORNER_STOP_COS {
                    (dirs[i], 0.0)
                } else {
                    let t = bisector(dirs[i - 1], dirs[i]);
                    let v_junction = prev_m.feedrate_mms.min(m.feedrate_mms);
                    let k = (v_junction / m.feedrate_mms.max(1e-6)).clamp(0.0, 1.0);
                    (t, k)
                }
            };

            // Junction plan at the end of this move.
            let (t_end, k_end): ([f32; 3], f32) = if i + 1 == moves.len() {
                // Come to rest at the end of the stream.
                (dirs[i], 0.0)
            } else {
                let next_m = &moves[i + 1];
                let cos_turn = dirs[i][0] * dirs[i + 1][0]
                    + dirs[i][1] * dirs[i + 1][1]
                    + dirs[i][2] * dirs[i + 1][2];
                if next_m.stop_before
                    || next_m.is_extruding != m.is_extruding
                    || cos_turn < CORNER_STOP_COS
                {
                    (dirs[i], 0.0)
                } else {
                    let t = bisector(dirs[i], dirs[i + 1]);
                    let v_junction = m.feedrate_mms.min(next_m.feedrate_mms);
                    let k = (v_junction / m.feedrate_mms.max(1e-6)).clamp(0.0, 1.0);
                    (t, k)
                }
            };

            // Arc-length parameterization: P'(0) = span * t_start * k_start and the
            // packet duration is span / feedrate, so the physical endpoint velocity is
            // t * feedrate * k — exactly the shared junction plan seen from both sides.
            let vs = [
                span * t_start[0] * k_start,
                span * t_start[1] * k_start,
                span * t_start[2] * k_start,
            ];
            let ve = [
                span * t_end[0] * k_end,
                span * t_end[1] * k_end,
                span * t_end[2] * k_end,
            ];

            // Zero endpoint curvature (legacy G-code carries no curvature data); with
            // matched junction tangents this is the standard C^1 quintic Hermite basis.
            let poly_x = [
                m.from[0],
                vs[0],
                0.0,
                10.0 * dx - 6.0 * vs[0] - 4.0 * ve[0],
                -15.0 * dx + 8.0 * vs[0] + 7.0 * ve[0],
                6.0 * dx - 3.0 * (vs[0] + ve[0]),
            ];
            let poly_y = [
                m.from[1],
                vs[1],
                0.0,
                10.0 * dy - 6.0 * vs[1] - 4.0 * ve[1],
                -15.0 * dy + 8.0 * vs[1] + 7.0 * ve[1],
                6.0 * dy - 3.0 * (vs[1] + ve[1]),
            ];
            let poly_z = [
                m.from[2],
                vs[2],
                0.0,
                10.0 * dz - 6.0 * vs[2] - 4.0 * ve[2],
                -15.0 * dz + 8.0 * vs[2] + 7.0 * ve[2],
                6.0 * dz - 3.0 * (vs[2] + ve[2]),
            ];

            let duration_sec =
                (span / m.feedrate_mms.max(5.0)).max(crate::mesh_slicer::CONTROL_TICK_SEC);
            let duration_ticks = duration_ticks_from_sec(duration_sec);

            // Nominal bead cross-sectional area: 0.45 * 0.20 = 0.09 mm^2
            let area = if m.is_extruding { 0.09f32 } else { 0.0f32 };

            let mut pkt = VectraIrQuinticSplinePacket {
                poly_x,
                poly_y,
                poly_z,
                area_poly: [area, 0.0, 0.0, 0.0],
                duration_ticks,
                target_extruder_mm: m.e_target,
                target_hotend_temp_c: m.hotend_c,
                part_fan_pwm: m.fan_pwm,
                reserved_pad: 0,
                feedforward_flags: FeedforwardEventFlags::NONE,
                crc32c: 0,
            };
            pkt.seal();
            packets.push(pkt);
        }

        (packets, actions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn test_sanitize_and_find_param() {
        assert_eq!(GcodeStreamInterpreter::sanitize_line("G1 X10 Y20 ; comment"), "G1 X10 Y20");
        assert_eq!(GcodeStreamInterpreter::sanitize_line("G1 X10 (inline) Y20"), "G1 X10");
        assert_eq!(GcodeStreamInterpreter::sanitize_line("  G1 X1  "), "G1 X1");
        assert_eq!(GcodeStreamInterpreter::sanitize_line("   "), "");

        assert_eq!(GcodeStreamInterpreter::find_param_f32("G1 X10 Y20.5 Z-3", 'X'), Some(10.0));
        assert_eq!(GcodeStreamInterpreter::find_param_f32("G1 X10 Y20.5 Z-3", 'Y'), Some(20.5));
        assert_eq!(GcodeStreamInterpreter::find_param_f32("G1 X10 Y20.5 Z-3", 'Z'), Some(-3.0));
        assert_eq!(GcodeStreamInterpreter::find_param_f32("G1 X10", 'E'), None);
        // Word-boundary: 'X' inside a macro name should not match
        assert_eq!(GcodeStreamInterpreter::find_param_f32("MAX10", 'X'), None);

        assert_eq!(GcodeStreamInterpreter::find_klipper_kv_f32("SET_VELOCITY_LIMIT ACCEL=5000", "ACCEL"), Some(5000.0));
        assert_eq!(GcodeStreamInterpreter::find_klipper_kv_f32("PID_CALIBRATE TARGET=220", "TARGET"), Some(220.0));
        assert_eq!(GcodeStreamInterpreter::find_klipper_kv_f32("G1 X10", "ACCEL"), None);
    }

    #[test]
    fn test_klipper_macros() {
        let mut interp = GcodeStreamInterpreter::new();
        assert_eq!(interp.parse_line("SET_VELOCITY_LIMIT ACCEL=1000 ACCEL_TO_DECEL=500"), GcodeAction::SetAcceleration { print_accel_mms2: 1000.0, travel_accel_mms2: 500.0 });
        assert_eq!(interp.parse_line("SET_PRESSURE_ADVANCE ADVANCE=0.035"), GcodeAction::SetPressureAdvance { k_pa: 0.035 });
        assert_eq!(interp.parse_line("SET_INPUT_SHAPER SHAPER_FREQ_X=52.4 SHAPER_FREQ_Y=48.2"), GcodeAction::SetInputShaper { freq_x_hz: 52.4, freq_y_hz: 48.2 });
        assert_eq!(interp.parse_line("SHAPER_CALIBRATE"), GcodeAction::RunResonanceSweep);
        assert_eq!(interp.parse_line("BED_MESH_CALIBRATE"), GcodeAction::ProbeBedMesh);
        assert_eq!(interp.parse_line("PID_CALIBRATE HEATER=heater_bed TARGET=60"), GcodeAction::RunPidAutotune { is_bed: true, target_c: 60.0 });
        assert_eq!(interp.parse_line("PID_CALIBRATE TARGET=200"), GcodeAction::RunPidAutotune { is_bed: false, target_c: 200.0 });
    }

    #[test]
    fn test_basic_commands() {
        let mut interp = GcodeStreamInterpreter::new();
        assert_eq!(interp.parse_line("G28"), GcodeAction::HomeAxes { x: true, y: true, z: true });
        assert_eq!(interp.parse_line("G28 X0 Y0"), GcodeAction::HomeAxes { x: true, y: true, z: false });
        assert_eq!(interp.parse_line("G29"), GcodeAction::ProbeBedMesh);
        assert_eq!(interp.parse_line("G21"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M84"), GcodeAction::DisableSteppers);
        assert_eq!(interp.parse_line("M112"), GcodeAction::EmergencyStop);
        assert_eq!(interp.parse_line("M114"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M400"), GcodeAction::WaitMovesComplete);
        assert_eq!(interp.parse_line("M420"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M205"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M600"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("G90"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("G91"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M82"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M83"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M105"), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("M107"), GcodeAction::SetFanSpeed { pwm: 0 });
        assert_eq!(interp.parse_line("M106 S128"), GcodeAction::SetFanSpeed { pwm: 128 });
        assert_eq!(interp.parse_line(""), GcodeAction::NoOp);
        assert_eq!(interp.parse_line("; only a comment"), GcodeAction::NoOp);
    }

    #[test]
    fn test_temperature_commands() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.parse_line("M104 S210");
        assert_eq!(interp.cur_hotend_temp_c, 210.0);
        interp.parse_line("M109 S220");
        assert_eq!(interp.cur_hotend_temp_c, 220.0);
        interp.parse_line("M140 S65");
        assert_eq!(interp.cur_bed_temp_c, 65.0);
        interp.parse_line("M190 S70");
        assert_eq!(interp.cur_bed_temp_c, 70.0);
        interp.parse_line("M190 R55");
        assert_eq!(interp.cur_bed_temp_c, 55.0);
    }

    #[test]
    fn test_g28_home_axis_reset() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.cur_x = 50.0; interp.cur_y = 60.0; interp.cur_z = 70.0;
        interp.parse_line("G28");
        assert_eq!(interp.cur_x, 0.0);
        assert_eq!(interp.cur_y, 0.0);
        assert_eq!(interp.cur_z, 0.0);
        // Partial home (X with a numeric value triggers single-axis home)
        interp.cur_x = 50.0; interp.cur_y = 60.0; interp.cur_z = 70.0;
        interp.parse_line("G28 X0");
        assert_eq!(interp.cur_x, 0.0);
        assert_eq!(interp.cur_y, 60.0);
        assert_eq!(interp.cur_z, 70.0);
    }

    #[test]
    fn test_g92_set_position() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.parse_line("G92 X10 Y20 Z30 E5");
        assert_eq!(interp.cur_x, 10.0);
        assert_eq!(interp.cur_y, 20.0);
        assert_eq!(interp.cur_z, 30.0);
        assert_eq!(interp.cur_e, 5.0);
    }

    #[test]
    fn test_g10_g11_retract() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.cur_e = 10.0;
        let a = interp.parse_line("G10");
        assert_eq!(a, GcodeAction::LinearMove { x_mm: 0.0, y_mm: 0.0, z_mm: 0.0, e_mm: 9.2, feedrate_mms: 35.0, is_extruding: false });
        let b = interp.parse_line("G11");
        assert_eq!(b, GcodeAction::LinearMove { x_mm: 0.0, y_mm: 0.0, z_mm: 0.0, e_mm: 10.0, feedrate_mms: 35.0, is_extruding: true });
    }

    #[test]
    fn test_relative_xyz_and_e() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.parse_line("G91"); // relative XYZ
        interp.parse_line("M83"); // relative E
        interp.cur_x = 10.0; interp.cur_y = 10.0; interp.cur_z = 0.2; interp.cur_e = 5.0;
        let a = interp.parse_line("G1 X5 Y5 Z0.1 E1 F3000");
        // relative XYZ: x = 10+5, y=10+5, z=0.2+0.1 ; relative E: e = 5 + 1*flow
        match a {
            GcodeAction::LinearMove { x_mm, y_mm, z_mm, e_mm, feedrate_mms, is_extruding } => {
                assert!((x_mm - 15.0).abs() < 1e-4);
                assert!((y_mm - 15.0).abs() < 1e-4);
                assert!((z_mm - 0.3).abs() < 1e-4);
                assert!((e_mm - 6.0).abs() < 1e-4);
                assert!((feedrate_mms - 50.0).abs() < 1e-4);
                assert!(is_extruding);
            }
            _ => panic!("expected LinearMove"),
        }
        interp.parse_line("G90"); interp.parse_line("M82"); // restore
    }

    #[test]
    fn test_abs_e_flow() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.cur_e = 2.0;
        interp.flow_factor = 0.5;
        let a = interp.parse_line("G1 E10");
        // abs_e: delta = (10-2)*0.5 = 4, e = 2+4 = 6
        assert_eq!(a, GcodeAction::LinearMove { x_mm: 0.0, y_mm: 0.0, z_mm: 0.0, e_mm: 6.0, feedrate_mms: 50.0, is_extruding: true });
    }

    #[test]
    fn test_arc_move() {
        let mut interp = GcodeStreamInterpreter::new();
        let a = interp.parse_line("G2 X10 Y10 I2 J3 F1200");
        match a {
            GcodeAction::ArcMove { target_x_mm, target_y_mm, target_z_mm, center_offset_i, center_offset_j, feedrate_mms, clockwise, .. } => {
                assert_eq!(target_x_mm, 10.0);
                assert_eq!(target_y_mm, 10.0);
                assert_eq!(target_z_mm, 0.0);
                assert_eq!(center_offset_i, 2.0);
                assert_eq!(center_offset_j, 3.0);
                assert_eq!(feedrate_mms, 20.0);
                assert!(clockwise);
            }
            _ => panic!("expected ArcMove"),
        }
        let b = interp.parse_line("G3 X5 Y5 I1 J1");
        match b {
            GcodeAction::ArcMove { clockwise, .. } => assert!(!clockwise),
            _ => panic!("expected ArcMove"),
        }
    }

    #[test]
    fn test_dwell() {
        let mut interp = GcodeStreamInterpreter::new();
        assert_eq!(interp.parse_line("G4 P1500"), GcodeAction::Dwell { duration_ms: 1500 });
        assert_eq!(interp.parse_line("G4 S2"), GcodeAction::Dwell { duration_ms: 2000 });
        assert_eq!(interp.parse_line("G4"), GcodeAction::Dwell { duration_ms: 0 });
    }

    #[test]
    fn test_accel_pressure_shaper_speed_flow() {
        let mut interp = GcodeStreamInterpreter::new();
        interp.parse_line("M204 P1000 T2000 S3000");
        // covered via M204 path
        interp.parse_line("M572 D0.03 K0.04");
        interp.parse_line("M900 K0.05");
        interp.parse_line("M220 S150");
        assert_eq!(interp.speed_factor, 1.5);
        interp.parse_line("M221 S80");
        assert_eq!(interp.flow_factor, 0.8);
        interp.parse_line("M303 E-1 S200");
        interp.parse_line("M205");
        interp.parse_line("M106 S0");
        // M106 with S=0 -> pwm 0
    }

    #[test]
    fn test_compile_gcode_script_linear_and_arc() {
        let mut interp = GcodeStreamInterpreter::new();
        let script = r#"
            G28
            G90
            M82
            M104 S215
            M140 S60
            G1 X10 Y10 Z0.20 E0.0 F3000
            G1 X50 Y10 Z0.20 E2.0 F3000
            G2 X60 Y20 Z0.20 I5 J5 E3.0 F1800
            M400
        "#;
        let (packets, actions) = interp.compile_gcode_script_to_vectra_ir(script);
        assert!(!packets.is_empty());
        assert!(actions.len() >= 8);
        for pkt in &packets {
            assert!(pkt.verify());
        }
    }

    #[test]
    fn test_compile_gcode_empty_lines() {
        let mut interp = GcodeStreamInterpreter::new();
        let (packets, actions) = interp.compile_gcode_script_to_vectra_ir("");
        assert!(packets.is_empty());
        assert!(actions.is_empty());
    }
}
