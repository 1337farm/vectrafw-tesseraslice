//! Streaming G-code & Klipper Macro Parser and VectraIR JIT Spline Compiler (`gcode_parser.rs`).
//!
//! Provides a zero-dependency `#![no_std]` streaming G-code interpreter:
//! 1. Parses standard RepRap/Marlin/Klipper G/M codes and Klipper extended macros.
//! 2. Maintains modal interpreter state (XYZ/E absolute/relative modes, current position, feedrates).
//! 3. Emits high-level `GcodeAction` variants.
//! 4. JIT-compiles legacy G-code move streams directly into `VectraIrQuinticSplinePacket` packets.

extern crate alloc;
use alloc::vec::Vec;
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

    /// Compiles a legacy `.gcode` script into a stream of $C^4$-continuous `VectraIrQuinticSplinePacket`
    /// frames alongside parsed `GcodeAction` events, allowing instant backward compatibility with
    /// legacy toolpaths on Vectra OS Core 1.
    pub fn compile_gcode_script_to_vectra_ir(
        &mut self,
        gcode_text: &str,
    ) -> (Vec<VectraIrQuinticSplinePacket>, Vec<GcodeAction>) {
        let mut packets = Vec::new();
        let mut actions = Vec::new();

        let mut prev_x = self.cur_x;
        let mut prev_y = self.cur_y;
        let mut prev_z = self.cur_z;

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
                    let dx = *x_mm - prev_x;
                    let dy = *y_mm - prev_y;
                    let dz = *z_mm - prev_z;
                    let chord = sqrt_f32(dx * dx + dy * dy + dz * dz);

                    if chord > 1e-4 {
                        let dur_sec = (chord / feedrate_mms.max(5.0)).max(0.000_250);
                        let duration_ticks = ((dur_sec / 0.000_250) as u32).max(1);

                        // Nominal bead cross-sectional area: 0.45 * 0.20 = 0.09 mm^2
                        let area = if *is_extruding { 0.09f32 } else { 0.0f32 };

                        let mut pkt = VectraIrQuinticSplinePacket {
                            poly_x: [prev_x, 0.0, 0.0, 10.0 * dx, -15.0 * dx, 6.0 * dx],
                            poly_y: [prev_y, 0.0, 0.0, 10.0 * dy, -15.0 * dy, 6.0 * dy],
                            poly_z: [prev_z, 0.0, 0.0, 10.0 * dz, -15.0 * dz, 6.0 * dz],
                            area_poly: [area, 0.0, 0.0, 0.0],
                            duration_ticks,
                            target_extruder_mm: *e_mm,
                            target_hotend_temp_c: self.cur_hotend_temp_c,
                            part_fan_pwm: self.cur_fan_pwm,
                            reserved_pad: 0,
                            feedforward_flags: FeedforwardEventFlags::NONE,
                            crc32c: 0,
                        };
                        pkt.seal();
                        packets.push(pkt);
                    }
                    prev_x = *x_mm;
                    prev_y = *y_mm;
                    prev_z = *z_mm;
                }
                GcodeAction::ArcMove {
                    target_x_mm,
                    target_y_mm,
                    target_z_mm,
                    center_offset_i: _,
                    center_offset_j: _,
                    e_mm,
                    feedrate_mms,
                    clockwise: _,
                } => {
                    // Linear chord subdivision for arc moves
                    let segments = 4;
                    for step in 1..=segments {
                        let frac = (step as f32) / (segments as f32);
                        let curr_x = prev_x + frac * (*target_x_mm - prev_x);
                        let curr_y = prev_y + frac * (*target_y_mm - prev_y);
                        let curr_z = prev_z + frac * (*target_z_mm - prev_z);

                        let dx = curr_x - prev_x;
                        let dy = curr_y - prev_y;
                        let dz = curr_z - prev_z;
                        let chord = sqrt_f32(dx * dx + dy * dy + dz * dz);

                        if chord > 1e-4 {
                            let dur_sec = (chord / feedrate_mms.max(5.0)).max(0.000_250);
                            let duration_ticks = ((dur_sec / 0.000_250) as u32).max(1);

                            let mut pkt = VectraIrQuinticSplinePacket {
                                poly_x: [prev_x, 0.0, 0.0, 10.0 * dx, -15.0 * dx, 6.0 * dx],
                                poly_y: [prev_y, 0.0, 0.0, 10.0 * dy, -15.0 * dy, 6.0 * dy],
                                poly_z: [prev_z, 0.0, 0.0, 10.0 * dz, -15.0 * dz, 6.0 * dz],
                                area_poly: [0.09, 0.0, 0.0, 0.0],
                                duration_ticks,
                                target_extruder_mm: *e_mm * frac,
                                target_hotend_temp_c: self.cur_hotend_temp_c,
                                part_fan_pwm: self.cur_fan_pwm,
                                reserved_pad: 0,
                                feedforward_flags: FeedforwardEventFlags::NONE,
                                crc32c: 0,
                            };
                            pkt.seal();
                            packets.push(pkt);
                        }
                        prev_x = curr_x;
                        prev_y = curr_y;
                        prev_z = curr_z;
                    }
                }
                _ => {}
            }
            actions.push(action);
        }

        (packets, actions)
    }
}
