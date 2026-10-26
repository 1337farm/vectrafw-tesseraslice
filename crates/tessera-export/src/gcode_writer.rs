//! Flashforge / Orca-compatible G-code Emitter (`gcode_writer.rs`).
//!
//! Transforms per-layer extrusion bead sequences (`ExtrusionBeadComponent`) with structural role tags
//! (`Perimeter::Outer`, `Infill`, `Skin`, `Support`, `Bridge`, `Ironing`, `Purge`) into deterministic,
//! production-grade ASCII G-code suitable for Flashforge Adventurer 5M (AD5M) and Klipper/OrcaSlicer ecosystems.
//!
//! Strictly `#![no_std]` + `extern crate alloc;` compliant, utilizing `vectra_core::math::*` for pure
//! deterministic float arithmetic without standard library float methods.

extern crate alloc;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use tessera_slicer::ecs_world::ExtrusionBeadComponent;
use vectra_core::math::{abs_f64, sqrt_f64, PI};

/// Structural bead role classifying motion speed, extrusion dynamics, and G-code comment tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeadRole {
    OuterPerimeter,
    InnerPerimeter,
    Infill,
    SkinSolid,
    Support,
    Bridge,
    Ironing,
    Brim,
    Skirt,
    Purge,
    Custom,
}

impl BeadRole {
    /// Classifies an `ExtrusionBeadComponent.role_tag` into a standard `BeadRole`.
    pub fn from_tag(tag: &str) -> Self {
        if tag.contains("Brim") {
            Self::Brim
        } else if tag.contains("Skirt") || tag.contains("Raft") {
            Self::Skirt
        } else if tag.contains("Outer") {
            Self::OuterPerimeter
        } else if tag.contains("Inner")
            || tag.contains("Brick")
            || tag.contains("VariableWidth")
            || tag.contains("Perimeter")
        {
            Self::InnerPerimeter
        } else if tag.contains("Infill") || tag.contains("Gyroid") || tag.contains("Grid") {
            Self::Infill
        } else if tag.contains("Skin") || tag.contains("Solid") || tag.contains("Monotonic") {
            Self::SkinSolid
        } else if tag.contains("Support") || tag.contains("Pillar") {
            Self::Support
        } else if tag.contains("Bridge") {
            Self::Bridge
        } else if tag.contains("Ironing") {
            Self::Ironing
        } else if tag.contains("Purge") || tag.contains("Ooze") {
            Self::Purge
        } else {
            Self::Custom
        }
    }

    /// Flashforge / OrcaSlicer standard section comment tag.
    pub fn gcode_comment(&self) -> &'static str {
        match self {
            Self::OuterPerimeter => ";TYPE:Outer wall",
            Self::InnerPerimeter => ";TYPE:Inner wall",
            Self::Infill => ";TYPE:Sparse infill",
            Self::SkinSolid => ";TYPE:Solid infill",
            Self::Support => ";TYPE:Support",
            Self::Bridge => ";TYPE:Bridge",
            Self::Ironing => ";TYPE:Ironing",
            Self::Brim => ";TYPE:Brim",
            Self::Skirt => ";TYPE:Skirt",
            Self::Purge => ";TYPE:Custom",
            Self::Custom => ";TYPE:Custom",
        }
    }
}

/// Configuration parameters governing G-code generation.
#[derive(Clone, Debug)]
pub struct GcodeWriterConfig {
    pub generator_name: &'static str,
    pub profile_name: &'static str,
    pub layer_height_mm: f64,
    pub filament_diameter_mm: f64,
    pub flow_multiplier: f64,
    pub hotend_temp_c: f64,
    pub bed_temp_c: f64,
    pub fan_pwm: u8,
    pub fan_start_layer: u32,
    pub relative_e: bool,
    pub firmware_retraction: bool,
    pub retract_length_mm: f64,
    pub retract_speed_mms: f64,
    pub travel_speed_mms: f64,
    pub outer_wall_speed_mms: f64,
    pub inner_wall_speed_mms: f64,
    pub infill_speed_mms: f64,
    pub skin_speed_mms: f64,
    pub support_speed_mms: f64,
    pub bridge_speed_mms: f64,
    pub ironing_speed_mms: f64,
    pub emit_purge_line: bool,
}

impl Default for GcodeWriterConfig {
    fn default() -> Self {
        Self {
            generator_name: "TesseraSlice 0.1.0",
            profile_name: "Flashforge AD5M High-Speed PLA",
            layer_height_mm: 0.20,
            filament_diameter_mm: 1.75,
            flow_multiplier: 1.0,
            hotend_temp_c: 215.0,
            bed_temp_c: 60.0,
            fan_pwm: 200,
            fan_start_layer: 1,
            relative_e: true,
            firmware_retraction: false,
            retract_length_mm: 0.8,
            retract_speed_mms: 35.0,
            travel_speed_mms: 300.0,
            outer_wall_speed_mms: 150.0,
            inner_wall_speed_mms: 250.0,
            infill_speed_mms: 300.0,
            skin_speed_mms: 200.0,
            support_speed_mms: 150.0,
            bridge_speed_mms: 60.0,
            ironing_speed_mms: 100.0,
            emit_purge_line: true,
        }
    }
}

/// Per-layer container of extrusion beads.
#[derive(Clone, Debug)]
pub struct LayerBeads {
    pub layer_index: u32,
    pub z_mm: f64,
    pub beads: Vec<ExtrusionBeadComponent>,
}

/// State tracking for modal coordinates, extrusion, and fan speed.
struct WriterState {
    cur_x: f64,
    cur_y: f64,
    cur_z: f64,
    cur_e: f64,
    cur_feedrate_min: f64,
    is_retracted: bool,
    fan_on: bool,
    current_role: Option<BeadRole>,
}

impl Default for WriterState {
    fn default() -> Self {
        Self {
            cur_x: 0.0,
            cur_y: 0.0,
            cur_z: 0.0,
            cur_e: 0.0,
            cur_feedrate_min: 0.0,
            is_retracted: false,
            fan_on: false,
            current_role: None,
        }
    }
}

/// G-code emitter generating clean Flashforge / OrcaSlicer compatible toolpath scripts.
pub struct GcodeWriter {
    pub config: GcodeWriterConfig,
    state: WriterState,
}

impl GcodeWriter {
    /// Creates a new `GcodeWriter` with default AD5M configuration.
    pub fn new() -> Self {
        Self {
            config: GcodeWriterConfig::default(),
            state: WriterState::default(),
        }
    }

    /// Creates a `GcodeWriter` with a custom configuration.
    pub fn with_config(config: GcodeWriterConfig) -> Self {
        Self {
            config,
            state: WriterState::default(),
        }
    }

    /// Returns the nominal filament cross-sectional area ($\pi r^2$) in $\text{mm}^2$.
    #[inline]
    pub fn filament_area_mm2(&self) -> f64 {
        let r = self.config.filament_diameter_mm * 0.5;
        (PI as f64) * r * r
    }

    /// Emits the complete start sequence: header comments, modal setups, heating, homing, and purge line.
    pub fn write_header_and_start_sequence(&mut self, out: &mut String, total_layers: u32) {
        out.push_str("; ==========================================\n");
        out.push_str(&format!("; generated by {}\n", self.config.generator_name));
        out.push_str(&format!("; profile: {}\n", self.config.profile_name));
        out.push_str(&format!("; layer_height = {:.3}\n", self.config.layer_height_mm));
        out.push_str(&format!("; filament_diameter = {:.2}\n", self.config.filament_diameter_mm));
        out.push_str(&format!("; total layers = {}\n", total_layers));
        out.push_str("; ==========================================\n\n");

        out.push_str("G21 ; millimeter units\n");
        out.push_str("G90 ; absolute coordinates\n");
        if self.config.relative_e {
            out.push_str("M83 ; relative extrusion mode\n");
        } else {
            out.push_str("M82 ; absolute extrusion mode\n");
        }

        out.push_str(&format!("M140 S{:.0} ; set bed temp\n", self.config.bed_temp_c));
        out.push_str(&format!("M104 S{:.0} ; set hotend temp\n", self.config.hotend_temp_c));
        out.push_str(&format!("M190 S{:.0} ; wait for bed temp\n", self.config.bed_temp_c));
        out.push_str(&format!("M109 S{:.0} ; wait for hotend temp\n", self.config.hotend_temp_c));
        out.push_str("G28 ; home all axes\n");

        if self.config.emit_purge_line {
            out.push_str("\n; --- Purge / Priming Line ---\n");
            out.push_str("G1 Z0.28 F1800 ; position nozzle for purge\n");
            out.push_str("G1 X10.0 Y10.0 F6000\n");
            if self.config.relative_e {
                out.push_str("G1 X100.0 Y10.0 E9.0 F1200 ; prime line 1\n");
                out.push_str("G1 X100.0 Y10.4 F6000\n");
                out.push_str("G1 X20.0 Y10.4 E8.0 F1200 ; prime line 2\n");
            } else {
                out.push_str("G1 X100.0 Y10.0 E9.0 F1200 ; prime line 1\n");
                out.push_str("G1 X100.0 Y10.4 F6000\n");
                out.push_str("G1 X20.0 Y10.4 E17.0 F1200 ; prime line 2\n");
            }
            out.push_str("G92 E0 ; reset extrusion distance\n");
            self.state.cur_x = 20.0;
            self.state.cur_y = 10.4;
            self.state.cur_z = 0.28;
            self.state.cur_e = 0.0;
        }
        out.push('\n');
    }

    /// Emits the end sequence: retract, lift Z, park toolhead, turn off heaters, disable fan, disable steppers.
    pub fn write_end_sequence(&mut self, out: &mut String) {
        out.push_str("\n; --- End Print Sequence ---\n");
        out.push_str("M107 ; turn off fan\n");
        out.push_str("M104 S0 ; turn off hotend\n");
        out.push_str("M140 S0 ; turn off bed\n");
        if self.config.firmware_retraction {
            out.push_str("G10 ; firmware retract\n");
        } else if self.config.relative_e {
            out.push_str(&format!(
                "G1 E-{:.4} F{:.0} ; retract\n",
                self.config.retract_length_mm,
                self.config.retract_speed_mms * 60.0
            ));
        }
        out.push_str("G91 ; relative coordinates\n");
        out.push_str("G1 Z5.0 F3000 ; lift nozzle\n");
        out.push_str("G90 ; absolute coordinates\n");
        out.push_str("G1 X10.0 Y200.0 F6000 ; park bed forward\n");
        out.push_str("M84 ; disable stepper motors\n");
    }

    /// Emits toolpaths for a single layer of extrusion beads.
    pub fn write_layer(
        &mut self,
        out: &mut String,
        layer_index: u32,
        z_mm: f64,
        beads: &[ExtrusionBeadComponent],
    ) {
        out.push_str(&format!(";LAYER:{}\n", layer_index));
        out.push_str(&format!(";Z:{:.3}\n", z_mm));

        // Part cooling fan logic
        if layer_index >= self.config.fan_start_layer && !self.state.fan_on {
            out.push_str(&format!("M106 S{} ; enable part fan\n", self.config.fan_pwm));
            self.state.fan_on = true;
        } else if layer_index < self.config.fan_start_layer && self.state.fan_on {
            out.push_str("M107 ; disable part fan for base layers\n");
            self.state.fan_on = false;
        }

        // Z elevation move if needed
        if abs_f64(self.state.cur_z - z_mm) > 0.001 {
            let z_feed = self.config.travel_speed_mms * 60.0;
            out.push_str(&format!("G1 Z{:.3} F{:.0}\n", z_mm, z_feed));
            self.state.cur_z = z_mm;
        }

        let fil_area = self.filament_area_mm2();

        for bead in beads {
            if bead.vertices.is_empty() {
                continue;
            }

            let role = BeadRole::from_tag(bead.role_tag);
            if self.state.current_role != Some(role) {
                out.push_str(&format!("{}\n", role.gcode_comment()));
                self.state.current_role = Some(role);
            }

            let role_speed_mms = match role {
                BeadRole::OuterPerimeter => self.config.outer_wall_speed_mms,
                BeadRole::InnerPerimeter => self.config.inner_wall_speed_mms,
                BeadRole::Infill => self.config.infill_speed_mms,
                BeadRole::SkinSolid => self.config.skin_speed_mms,
                BeadRole::Support => self.config.support_speed_mms,
                BeadRole::Bridge => self.config.bridge_speed_mms,
                BeadRole::Ironing => self.config.ironing_speed_mms,
                BeadRole::Brim | BeadRole::Skirt => self.config.inner_wall_speed_mms,
                BeadRole::Purge | BeadRole::Custom => self.config.inner_wall_speed_mms,
            };
            let role_feedrate_min = role_speed_mms * 60.0;

            // Rapid travel to first vertex of bead
            let v0 = &bead.vertices[0];
            let dist_to_start = sqrt_f64(
                (v0.x - self.state.cur_x) * (v0.x - self.state.cur_x)
                    + (v0.y - self.state.cur_y) * (v0.y - self.state.cur_y),
            );

            if dist_to_start > 0.05 {
                // Perform retraction on non-trivial travels
                if dist_to_start > 1.0 && !self.state.is_retracted {
                    self.emit_retract(out);
                }

                let travel_feed = self.config.travel_speed_mms * 60.0;
                out.push_str(&format!(
                    "G1 X{:.3} Y{:.3} F{:.0}\n",
                    v0.x, v0.y, travel_feed
                ));
                self.state.cur_x = v0.x;
                self.state.cur_y = v0.y;
                self.state.cur_feedrate_min = travel_feed;

                // Unretract before extruding
                if self.state.is_retracted {
                    self.emit_unretract(out);
                }
            }

            // Extrude along successive vertices
            let mut prev_v = *v0;
            for v in bead.vertices.iter().skip(1) {
                let seg_len = sqrt_f64(
                    (v.x - prev_v.x) * (v.x - prev_v.x) + (v.y - prev_v.y) * (v.y - prev_v.y),
                );
                if seg_len <= 1e-6 {
                    continue;
                }

                let bead_cross_section = v.width_mm * v.height_mm;
                let volume_mm3 = bead_cross_section * seg_len;
                let e_delta = (volume_mm3 / fil_area) * self.config.flow_multiplier;

                let e_arg = if self.config.relative_e {
                    e_delta
                } else {
                    self.state.cur_e += e_delta;
                    self.state.cur_e
                };

                if abs_f64(self.state.cur_feedrate_min - role_feedrate_min) > 1.0 {
                    out.push_str(&format!(
                        "G1 X{:.3} Y{:.3} E{:.4} F{:.0}\n",
                        v.x, v.y, e_arg, role_feedrate_min
                    ));
                    self.state.cur_feedrate_min = role_feedrate_min;
                } else {
                    out.push_str(&format!("G1 X{:.3} Y{:.3} E{:.4}\n", v.x, v.y, e_arg));
                }

                self.state.cur_x = v.x;
                self.state.cur_y = v.y;
                prev_v = *v;
            }

            // Loop closure for closed loops if end != start
            if bead.is_closed_loop && bead.vertices.len() > 2 {
                let last = &bead.vertices[bead.vertices.len() - 1];
                let dist_closure = sqrt_f64(
                    (v0.x - last.x) * (v0.x - last.x) + (v0.y - last.y) * (v0.y - last.y),
                );
                if dist_closure > 0.05 && (bead.vertices.len() <= 8 || dist_closure <= 2.50) {
                    let bead_cross_section = v0.width_mm * v0.height_mm;
                    let volume_mm3 = bead_cross_section * dist_closure;
                    let e_delta = (volume_mm3 / fil_area) * self.config.flow_multiplier;

                    let e_arg = if self.config.relative_e {
                        e_delta
                    } else {
                        self.state.cur_e += e_delta;
                        self.state.cur_e
                    };

                    out.push_str(&format!("G1 X{:.3} Y{:.3} E{:.4}\n", v0.x, v0.y, e_arg));
                    self.state.cur_x = v0.x;
                    self.state.cur_y = v0.y;
                }
            }
        }
    }

    fn emit_retract(&mut self, out: &mut String) {
        if self.config.firmware_retraction {
            out.push_str("G10 ; firmware retract\n");
        } else if self.config.relative_e {
            out.push_str(&format!(
                "G1 E-{:.4} F{:.0}\n",
                self.config.retract_length_mm,
                self.config.retract_speed_mms * 60.0
            ));
        } else {
            self.state.cur_e -= self.config.retract_length_mm;
            out.push_str(&format!(
                "G1 E{:.4} F{:.0}\n",
                self.state.cur_e,
                self.config.retract_speed_mms * 60.0
            ));
        }
        self.state.is_retracted = true;
    }

    fn emit_unretract(&mut self, out: &mut String) {
        if self.config.firmware_retraction {
            out.push_str("G11 ; firmware unretract\n");
        } else if self.config.relative_e {
            out.push_str(&format!(
                "G1 E{:.4} F{:.0}\n",
                self.config.retract_length_mm,
                self.config.retract_speed_mms * 60.0
            ));
        } else {
            self.state.cur_e += self.config.retract_length_mm;
            out.push_str(&format!(
                "G1 E{:.4} F{:.0}\n",
                self.state.cur_e,
                self.config.retract_speed_mms * 60.0
            ));
        }
        self.state.is_retracted = false;
    }

    /// Generates full G-code text from an ordered sequence of `LayerBeads`.
    pub fn generate(&mut self, layers: &[LayerBeads]) -> String {
        let mut out = String::with_capacity(layers.len() * 4096);
        self.write_header_and_start_sequence(&mut out, layers.len() as u32);
        for layer in layers {
            self.write_layer(&mut out, layer.layer_index, layer.z_mm, &layer.beads);
        }
        self.write_end_sequence(&mut out);
        out
    }
}
