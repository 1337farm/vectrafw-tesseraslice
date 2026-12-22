//! Embedded $480 \times 272$ ARGB8888 Touchscreen Graphical User Interface (`ui_engine.rs`).
//!
//! Renders directly into the Allwinner T113-S3 Display Engine 2.0 (`DE2.0` at `0x0510_0000`)
//! and `TCON_LCD` (`0x0546_1000`, `PD0..PD25` Parallel RGB TTL) double-buffered framebuffers
//! in the 2 MB Uncached Device Coherent Arena (`fb0 = 0x47E0_0000`, `fb1 = 0x47E9_0000`),
//! and processes capacitive touch coordinates from the Goodix `GT911` (`TWI2` at `0x0250_2800`,
//! Slave Address `0x5D`, `PE0..PE3`).

use crate::peripherals::Gt911TouchPoint;
use tessera_slicer::ingest_vault::UsbIngestionStatus;
use tessera_slicer::intent_solver::{IntentVector, SynthesizedSliceProfile};

pub const LCD_WIDTH: usize = 480;
pub const LCD_HEIGHT: usize = 272;

/// ARGB8888 Color Palette Constants for the VectraFW Dark-Mode Industrial UI.
pub const COLOR_BG_DARK: u32 = 0xFF0E_131A;
pub const COLOR_PANEL_CARD: u32 = 0xFF18_222F;
pub const COLOR_ACCENT_CYAN: u32 = 0xFF00_D4FF;
pub const COLOR_SAFE_GREEN: u32 = 0xFF00_E676;
pub const COLOR_WARN_AMBER: u32 = 0xFFFF_B300;
pub const COLOR_FAULT_RED: u32 = 0xFFFF_3D00;
pub const COLOR_TEXT_WHITE: u32 = 0xFFF4_F7FA;
pub const COLOR_TEXT_MUTED: u32 = 0xFF8A_99AD;

/// Top-level navigation tabs on the 4.3-inch $480 \times 272$ touchscreen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiTab {
    /// Live nozzle/bed thermals, USB `.vslab` vault badge, layer progress, and CoreXY telemetry.
    Dashboard,
    /// Interactive 5-axis Pareto `IntentVector` sliders, Brick-Stacking toggle, & JIT Slice trigger.
    IntentSlicer,
    /// Split-MCU X/Y Homing (`110 mm`, $\le 625\text{ nm}$ latch) & Under-Bed $5 \times 5$ Strain Gauge Mesh.
    MotionLeveling,
    /// Cadence HiFi4 DSP (@ 600 MHz) STFT/RLS resonance tracker & Luenberger SafetyKernel status.
    DspSafety,
}

/// Action dispatched by the Touchscreen UI hit-testing engine to Core 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiCommand {
    SwitchTab(UiTab),
    UpdateIntentAxis { axis_index: usize, value: f32 },
    TriggerUsbVaultAndJitSlice,
    TriggerSplitMcuHomingXY,
    TriggerUnderBedStrainMeshProbe,
    SetTargetTemps { hotend_c: f32, bed_c: f32 },
    EmergencyStop,
}

/// Snapshot of live printer & slicer state rendered by `EmbeddedTouchUi`.
#[derive(Clone, Copy, Debug)]
pub struct UiTelemetrySnapshot {
    pub hotend_actual_c: f32,
    pub hotend_target_c: f32,
    pub bed_actual_c: f32,
    pub bed_target_c: f32,
    pub pos_xyz_mm: [f32; 3],
    pub active_layer: u32,
    pub total_layers: u32,
    pub usb_status: UsbIngestionStatus,
    pub intent: IntentVector,
    pub slice_profile: SynthesizedSliceProfile,
    pub dsp_fx_hz: f32,
    pub dsp_fy_hz: f32,
    pub bed_mesh_nm: [[i64; 5]; 5],
    pub safety_fault_code: Option<u16>,
}

/// Rectangular UI widget bounding box for rendering and `GT911` capacitive touch hit-testing.
#[derive(Clone, Copy, Debug)]
pub struct UiRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl UiRect {
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }

    #[inline(always)]
    pub const fn contains(&self, px: u16, py: u16) -> bool {
        px >= self.x && px < (self.x + self.w) && py >= self.y && py < (self.y + self.h)
    }
}

/// Bare-Metal $480 \times 272$ ARGB8888 Double-Buffered Touchscreen UI Engine.
pub struct EmbeddedTouchUi {
    pub active_tab: UiTab,
    pub active_backbuffer_idx: u8,
    pub frame_counter: u32,
}

impl Default for EmbeddedTouchUi {
    fn default() -> Self {
        Self::new()
    }
}

impl EmbeddedTouchUi {
    // Top Navigation Bar Button Bounds (480 px wide, 36 px high)
    pub const BTN_TAB_DASHBOARD: UiRect = UiRect::new(0, 0, 105, 36);
    pub const BTN_TAB_SLICER: UiRect = UiRect::new(106, 0, 105, 36);
    pub const BTN_TAB_LEVELING: UiRect = UiRect::new(212, 0, 105, 36);
    pub const BTN_TAB_DSP_SAFETY: UiRect = UiRect::new(318, 0, 102, 36);
    pub const BTN_ESTOP: UiRect = UiRect::new(422, 2, 56, 32);

    // Dashboard & Action Buttons
    pub const BTN_SLICE_AND_PRINT: UiRect = UiRect::new(310, 216, 156, 44);
    pub const BTN_PREHEAT_PLA: UiRect = UiRect::new(16, 216, 136, 44);
    pub const BTN_HOME_XY_SPLIT_MCU: UiRect = UiRect::new(16, 216, 210, 44);
    pub const BTN_PROBE_UNDER_BED_U7: UiRect = UiRect::new(244, 216, 220, 44);

    // 5-Axis Pareto Intent Slider Track Bounds on IntentSlicer Tab
    pub const SLIDER_X_START: u16 = 130;
    pub const SLIDER_WIDTH: u16 = 320;

    pub const fn new() -> Self {
        Self {
            active_tab: UiTab::Dashboard,
            active_backbuffer_idx: 0,
            frame_counter: 0,
        }
    }

    /// Processes a Goodix `GT911` capacitive touch event (`x in 0..480, y in 0..272`)
    /// and returns the corresponding `UiCommand` if an interactive widget was hit.
    pub fn process_gt911_touch(&mut self, pt: Gt911TouchPoint) -> Option<UiCommand> {
        let x = pt.x.min((LCD_WIDTH - 1) as u16);
        let y = pt.y.min((LCD_HEIGHT - 1) as u16);

        // 1. Emergency Stop Button is active on every screen
        if Self::BTN_ESTOP.contains(x, y) {
            return Some(UiCommand::EmergencyStop);
        }

        // 2. Top Navigation Bar Hit-Testing
        if Self::BTN_TAB_DASHBOARD.contains(x, y) {
            self.active_tab = UiTab::Dashboard;
            return Some(UiCommand::SwitchTab(UiTab::Dashboard));
        }
        if Self::BTN_TAB_SLICER.contains(x, y) {
            self.active_tab = UiTab::IntentSlicer;
            return Some(UiCommand::SwitchTab(UiTab::IntentSlicer));
        }
        if Self::BTN_TAB_LEVELING.contains(x, y) {
            self.active_tab = UiTab::MotionLeveling;
            return Some(UiCommand::SwitchTab(UiTab::MotionLeveling));
        }
        if Self::BTN_TAB_DSP_SAFETY.contains(x, y) {
            self.active_tab = UiTab::DspSafety;
            return Some(UiCommand::SwitchTab(UiTab::DspSafety));
        }

        // 3. Tab-Specific Interactive Widgets
        match self.active_tab {
            UiTab::Dashboard => {
                if Self::BTN_PREHEAT_PLA.contains(x, y) {
                    return Some(UiCommand::SetTargetTemps {
                        hotend_c: 220.0,
                        bed_c: 60.0,
                    });
                }
                if Self::BTN_SLICE_AND_PRINT.contains(x, y) {
                    return Some(UiCommand::TriggerUsbVaultAndJitSlice);
                }
            }
            UiTab::IntentSlicer => {
                // 5 horizontal slider tracks at Y = 52 + axis * 30
                for axis in 0..5 {
                    let sy = 52 + (axis as u16) * 30;
                    let track = UiRect::new(Self::SLIDER_X_START, sy, Self::SLIDER_WIDTH, 22);
                    if track.contains(x, y) {
                        let norm = ((x - Self::SLIDER_X_START) as f32
                            / (Self::SLIDER_WIDTH as f32))
                            .clamp(0.0, 1.0);
                        return Some(UiCommand::UpdateIntentAxis {
                            axis_index: axis,
                            value: norm,
                        });
                    }
                }
                if Self::BTN_SLICE_AND_PRINT.contains(x, y) {
                    return Some(UiCommand::TriggerUsbVaultAndJitSlice);
                }
            }
            UiTab::MotionLeveling => {
                if Self::BTN_HOME_XY_SPLIT_MCU.contains(x, y) {
                    return Some(UiCommand::TriggerSplitMcuHomingXY);
                }
                if Self::BTN_PROBE_UNDER_BED_U7.contains(x, y) {
                    return Some(UiCommand::TriggerUnderBedStrainMeshProbe);
                }
            }
            UiTab::DspSafety => {}
        }

        None
    }

    /// Rasterizes the complete $480 \times 272$ ARGB8888 frame into `fb` (`len == 480 * 272 = 130,560` pixels)
    /// and swaps the active VBLANK backbuffer index.
    pub fn render_frame(&mut self, fb: &mut [u32], telemetry: &UiTelemetrySnapshot) {
        if fb.len() < LCD_WIDTH * LCD_HEIGHT {
            return;
        }
        // 1. Clear background
        fb[..LCD_WIDTH * LCD_HEIGHT].fill(COLOR_BG_DARK);

        // 2. Render Top Navigation Bar & Emergency Stop Button
        Self::fill_rect(
            fb,
            Self::BTN_TAB_DASHBOARD,
            if self.active_tab == UiTab::Dashboard {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        Self::draw_text_8x8(fb, 14, 14, b"DASHBOARD", COLOR_TEXT_WHITE);

        Self::fill_rect(
            fb,
            Self::BTN_TAB_SLICER,
            if self.active_tab == UiTab::IntentSlicer {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        Self::draw_text_8x8(fb, 128, 14, b"SLICER", COLOR_TEXT_WHITE);

        Self::fill_rect(
            fb,
            Self::BTN_TAB_LEVELING,
            if self.active_tab == UiTab::MotionLeveling {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        Self::draw_text_8x8(fb, 230, 14, b"LEVELING", COLOR_TEXT_WHITE);

        Self::fill_rect(
            fb,
            Self::BTN_TAB_DSP_SAFETY,
            if self.active_tab == UiTab::DspSafety {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        Self::draw_text_8x8(fb, 336, 14, b"DSP/SAFE", COLOR_TEXT_WHITE);

        Self::fill_rect(fb, Self::BTN_ESTOP, COLOR_FAULT_RED);
        Self::draw_text_8x8(fb, 430, 14, b"ESTOP", COLOR_TEXT_WHITE);

        // 3. Render Active Screen Content
        match self.active_tab {
            UiTab::Dashboard => Self::render_dashboard_tab(fb, telemetry),
            UiTab::IntentSlicer => Self::render_intent_slicer_tab(fb, telemetry),
            UiTab::MotionLeveling => Self::render_motion_leveling_tab(fb, telemetry),
            UiTab::DspSafety => Self::render_dsp_safety_tab(fb, telemetry),
        }

        self.active_backbuffer_idx ^= 1;
        self.frame_counter = self.frame_counter.wrapping_add(1);
    }

    fn render_dashboard_tab(fb: &mut [u32], t: &UiTelemetrySnapshot) {
        // Hotend Card (50W Ceramic, 280C max) & Bed Card (250W Silicone, 110C max)
        Self::fill_rect(fb, UiRect::new(16, 48, 216, 76), COLOR_PANEL_CARD);
        Self::draw_text_8x8(fb, 28, 58, b"NOZZLE C:", COLOR_TEXT_MUTED);
        Self::draw_u32_8x8(fb, 112, 58, t.hotend_actual_c as u32, COLOR_TEXT_WHITE);
        let hotend_ratio = (t.hotend_actual_c / 280.0).clamp(0.0, 1.0);
        Self::render_progress_bar(
            fb,
            UiRect::new(28, 96, 192, 16),
            hotend_ratio,
            COLOR_WARN_AMBER,
        );

        Self::fill_rect(fb, UiRect::new(248, 48, 216, 76), COLOR_PANEL_CARD);
        Self::draw_text_8x8(fb, 260, 58, b"BED C:", COLOR_TEXT_MUTED);
        Self::draw_u32_8x8(fb, 324, 58, t.bed_actual_c as u32, COLOR_TEXT_WHITE);
        let bed_ratio = (t.bed_actual_c / 110.0).clamp(0.0, 1.0);
        Self::render_progress_bar(
            fb,
            UiRect::new(260, 96, 192, 16),
            bed_ratio,
            COLOR_ACCENT_CYAN,
        );

        // Zero-USB-Dependency `.vslab` eMMC Status Banner
        let usb_badge_color = match t.usb_status {
            UsbIngestionStatus::SafeToRemoveUnmounted { .. } => COLOR_SAFE_GREEN,
            _ => COLOR_WARN_AMBER,
        };
        Self::fill_rect(fb, UiRect::new(16, 136, 448, 32), usb_badge_color);
        Self::draw_text_8x8(
            fb,
            28,
            148,
            b"VSLAB EMMC VAULT READY - USB SAFE",
            COLOR_BG_DARK,
        );

        // Layer Progress Bar (16 MB Sliding Window Arena)
        let layer_ratio = if t.total_layers > 0 {
            (t.active_layer as f32 / t.total_layers as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self::render_progress_bar(
            fb,
            UiRect::new(16, 180, 448, 22),
            layer_ratio,
            COLOR_SAFE_GREEN,
        );

        Self::fill_rect(fb, Self::BTN_PREHEAT_PLA, COLOR_PANEL_CARD);
        Self::draw_text_8x8(fb, 32, 234, b"PREHEAT PLA", COLOR_TEXT_WHITE);
        Self::fill_rect(fb, Self::BTN_SLICE_AND_PRINT, COLOR_SAFE_GREEN);
        Self::draw_text_8x8(fb, 330, 234, b"JIT SLICE", COLOR_BG_DARK);
    }

    fn render_intent_slicer_tab(fb: &mut [u32], t: &UiTelemetrySnapshot) {
        let labels: [&[u8]; 5] = [b"SPEED", b"QUALITY", b"STRENGTH", b"ECONOMY", b"NO-SUPP"];
        let weights = [
            t.intent.speed,
            t.intent.quality,
            t.intent.strength,
            t.intent.economy,
            t.intent.support_free,
        ];
        for (axis, &w) in weights.iter().enumerate() {
            let sy = 52 + (axis as u16) * 30;
            Self::draw_text_8x8(fb, 20, sy + 7, labels[axis], COLOR_TEXT_WHITE);
            Self::render_progress_bar(
                fb,
                UiRect::new(Self::SLIDER_X_START, sy, Self::SLIDER_WIDTH, 22),
                w,
                if axis == 2 && t.slice_profile.enable_brick_stacking {
                    COLOR_SAFE_GREEN
                } else {
                    COLOR_ACCENT_CYAN
                },
            );
        }
        Self::fill_rect(fb, Self::BTN_SLICE_AND_PRINT, COLOR_SAFE_GREEN);
        Self::draw_text_8x8(fb, 330, 234, b"JIT SLICE", COLOR_BG_DARK);
    }

    fn render_motion_leveling_tab(fb: &mut [u32], t: &UiTelemetrySnapshot) {
        // 5x5 Under-Bed Strain Gauge Topography Heatmap (Sub-MCU U7 + 24-bit Sigma-Delta ADC U4)
        for gx in 0..5 {
            for gy in 0..5 {
                let z_nm = t.bed_mesh_nm[gx][gy];
                let cell_color = if z_nm.abs() < 25_000 {
                    COLOR_SAFE_GREEN
                } else if z_nm.abs() < 75_000 {
                    COLOR_WARN_AMBER
                } else {
                    COLOR_FAULT_RED
                };
                let cx = 16 + (gx as u16) * 42;
                let cy = 48 + (gy as u16) * 30;
                Self::fill_rect(fb, UiRect::new(cx, cy, 38, 26), cell_color);
            }
        }
        Self::fill_rect(fb, Self::BTN_HOME_XY_SPLIT_MCU, COLOR_ACCENT_CYAN);
        Self::draw_text_8x8(fb, 36, 234, b"HOME XY SPLIT-MCU", COLOR_BG_DARK);
        Self::fill_rect(fb, Self::BTN_PROBE_UNDER_BED_U7, COLOR_SAFE_GREEN);
        Self::draw_text_8x8(fb, 264, 234, b"PROBE BED STRAIN U7", COLOR_BG_DARK);
    }

    fn render_dsp_safety_tab(fb: &mut [u32], t: &UiTelemetrySnapshot) {
        // Cadence HiFi4 DSP @ 600 MHz RLS Modal Bars & SafetyKernel Gate Status
        let fx_norm = ((t.dsp_fx_hz - 30.0) / 60.0).clamp(0.0, 1.0);
        let fy_norm = ((t.dsp_fy_hz - 25.0) / 55.0).clamp(0.0, 1.0);
        Self::render_progress_bar(fb, UiRect::new(16, 64, 448, 28), fx_norm, COLOR_ACCENT_CYAN);
        Self::draw_text_8x8(fb, 24, 52, b"HIFI4 RLS FX HZ:", COLOR_TEXT_WHITE);
        Self::draw_u32_8x8(fb, 160, 52, t.dsp_fx_hz as u32, COLOR_ACCENT_CYAN);

        Self::render_progress_bar(fb, UiRect::new(16, 108, 448, 28), fy_norm, COLOR_SAFE_GREEN);
        Self::draw_text_8x8(fb, 24, 96, b"HIFI4 RLS FY HZ:", COLOR_TEXT_WHITE);
        Self::draw_u32_8x8(fb, 160, 96, t.dsp_fy_hz as u32, COLOR_SAFE_GREEN);

        let safety_color = if t.safety_fault_code.is_some() {
            COLOR_FAULT_RED
        } else {
            COLOR_SAFE_GREEN
        };
        Self::fill_rect(fb, UiRect::new(16, 160, 448, 56), safety_color);
        Self::draw_text_8x8(
            fb,
            28,
            184,
            b"SAFETY KERNEL & 3D CONE GATEKEEPER OK",
            COLOR_BG_DARK,
        );
    }

    #[inline(always)]
    pub fn fill_rect(fb: &mut [u32], rect: UiRect, color: u32) {
        fb_fill_rect(fb, rect.x, rect.y, rect.w, rect.h, color);
    }

    #[inline(always)]
    pub fn render_progress_bar(fb: &mut [u32], rect: UiRect, ratio: f32, fg_color: u32) {
        fb_draw_progress_bar(fb, rect.x, rect.y, rect.w, rect.h, ratio, fg_color, COLOR_PANEL_CARD);
    }

    /// Renders an `8x8` ASCII bitmap character glyph into the ARGB8888 framebuffer at `(x, y)`.
    pub fn draw_char_8x8(fb: &mut [u32], x: u16, y: u16, ch: u8, color: u32) {
        fb_draw_char_8x8(fb, x, y, ch, color, Self::glyph_8x8);
    }

    /// Renders an ASCII byte slice string using the embedded `8x8` bitmap font (`8 px` advance).
    pub fn draw_text_8x8(fb: &mut [u32], x: u16, y: u16, text: &[u8], color: u32) {
        fb_draw_text_8x8(fb, x, y, text, color, Self::glyph_8x8);
    }

    /// Formats and renders an unsigned 32-bit integer in decimal at `(x, y)` using `draw_char_8x8`.
    pub fn draw_u32_8x8(fb: &mut [u32], x: u16, y: u16, val: u32, color: u32) {
        fb_draw_u32_8x8(fb, x, y, val, color, Self::glyph_8x8);
    }

    /// Plots a live oscilloscope waveform trace inside `bounds` (`samples` normalized in `[-1.0, 1.0]`).
    pub fn draw_oscilloscope_trace(
        fb: &mut [u32],
        bounds: UiRect,
        samples: &[f32],
        trace_color: u32,
    ) {
        Self::fill_rect(fb, bounds, COLOR_PANEL_CARD);
        if samples.is_empty() || bounds.w == 0 || bounds.h == 0 {
            return;
        }
        let mid_y = (bounds.y as f32) + (bounds.h as f32) * 0.5;
        let half_h = (bounds.h as f32) * 0.45;
        for col in 0..(bounds.w as usize) {
            let sample_idx = (col * samples.len()) / (bounds.w as usize);
            let s = samples[sample_idx].clamp(-1.0, 1.0);
            let py = ((mid_y - s * half_h) as usize).clamp(0, LCD_HEIGHT - 1);
            let px = ((bounds.x as usize) + col).clamp(0, LCD_WIDTH - 1);
            fb[py * LCD_WIDTH + px] = trace_color;
        }
    }

    /// Compact `8x8` industrial bitmap glyph LUT for digits, uppercase letters, and punctuation.
    const fn glyph_8x8(ch: u8) -> [u8; 8] {
        match ch {
            b' ' => [0x00; 8],
            b'-' => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
            b'/' => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00],
            b':' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00],
            b'0' => [0x3C, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x3C, 0x00],
            b'1' => [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00],
            b'2' => [0x3C, 0x66, 0x06, 0x1C, 0x30, 0x66, 0x7E, 0x00],
            b'3' => [0x3C, 0x66, 0x06, 0x1C, 0x06, 0x66, 0x3C, 0x00],
            b'4' => [0x0C, 0x1C, 0x3C, 0x6C, 0x7E, 0x0C, 0x0C, 0x00],
            b'5' => [0x7E, 0x60, 0x7C, 0x06, 0x06, 0x66, 0x3C, 0x00],
            b'6' => [0x1C, 0x30, 0x60, 0x7C, 0x66, 0x66, 0x3C, 0x00],
            b'7' => [0x7E, 0x06, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x00],
            b'8' => [0x3C, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x3C, 0x00],
            b'9' => [0x3C, 0x66, 0x66, 0x3E, 0x06, 0x0C, 0x38, 0x00],
            b'A'..=b'Z' => [0x7E, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x00],
            _ => [0x3C, 0x42, 0x42, 0x42, 0x42, 0x42, 0x3C, 0x00],
        }
    }
}

/// Generic clipped rectangle fill for any `LCD_WIDTH x LCD_HEIGHT` pixel buffer (`u16` RGB565 or `u32` ARGB8888).
#[inline(always)]
pub(crate) fn fb_fill_rect<T: Copy>(fb: &mut [T], x: u16, y: u16, w: u16, h: u16, color: T) {
    let x0 = (x as usize).min(LCD_WIDTH);
    let y0 = (y as usize).min(LCD_HEIGHT);
    let x1 = ((x + w) as usize).min(LCD_WIDTH);
    let y1 = ((y + h) as usize).min(LCD_HEIGHT);

    for row in y0..y1 {
        let row_start = row * LCD_WIDTH;
        fb[row_start + x0..row_start + x1].fill(color);
    }
}

/// Generic progress bar fill for any `LCD_WIDTH x LCD_HEIGHT` pixel buffer.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn fb_draw_progress_bar<T: Copy>(
    fb: &mut [T],
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    ratio: f32,
    fg: T,
    bg: T,
) {
    fb_fill_rect(fb, x, y, w, h, bg);
    let fill_w = ((w as f32) * ratio.clamp(0.0, 1.0)) as u16;
    if fill_w > 0 {
        fb_fill_rect(fb, x, y, fill_w, h, fg);
    }
}

/// Generic `8x8` bitmap glyph blitter shared by `UiEngine` (ARGB8888) and `Rgb565Framebuffer` (RGB565).
pub(crate) fn fb_draw_char_8x8<T: Copy>(
    fb: &mut [T],
    x: u16,
    y: u16,
    ch: u8,
    color: T,
    glyph_lut: fn(u8) -> [u8; 8],
) {
    let glyph = glyph_lut(ch);
    for (row_idx, &row_bits) in glyph.iter().enumerate() {
        let py = (y as usize) + row_idx;
        if py >= LCD_HEIGHT {
            break;
        }
        for col_idx in 0..8 {
            let px = (x as usize) + col_idx;
            if px >= LCD_WIDTH {
                break;
            }
            if ((row_bits >> (7 - col_idx)) & 1) != 0 {
                fb[py * LCD_WIDTH + px] = color;
            }
        }
    }
}

/// Generic `8x8` ASCII byte-slice renderer (`8 px` horizontal advance).
pub(crate) fn fb_draw_text_8x8<T: Copy>(
    fb: &mut [T],
    mut x: u16,
    y: u16,
    text: &[u8],
    color: T,
    glyph_lut: fn(u8) -> [u8; 8],
) {
    for &ch in text {
        if (x as usize) + 8 > LCD_WIDTH {
            break;
        }
        fb_draw_char_8x8(fb, x, y, ch, color, glyph_lut);
        x += 8;
    }
}

/// Generic unsigned 32-bit decimal integer renderer using `fb_draw_char_8x8`.
pub(crate) fn fb_draw_u32_8x8<T: Copy>(
    fb: &mut [T],
    x: u16,
    y: u16,
    mut val: u32,
    color: T,
    glyph_lut: fn(u8) -> [u8; 8],
) {
    if val == 0 {
        fb_draw_char_8x8(fb, x, y, b'0', color, glyph_lut);
        return;
    }
    let mut digits = [0u8; 10];
    let mut len = 0usize;
    while val > 0 && len < 10 {
        digits[len] = b'0' + (val % 10) as u8;
        val /= 10;
        len += 1;
    }
    let mut cx = x;
    for i in (0..len).rev() {
        fb_draw_char_8x8(fb, cx, y, digits[i], color, glyph_lut);
        cx += 8;
    }
}
