//! 7-Screen Interactive Touchscreen UI Router for $480 \times 272$ RGB565 Panel (`ui_screens.rs`).
//!
//! Controls the 4.3-inch parallel RGB TTL display on the Allwinner T113-S3:
//! - 7 Dedicated Industrial Touch Screens:
//!   1. `Dashboard`: Live nozzle/bed thermals, layer progress, CoreXY position, and print state.
//!   2. `FileBrowser`: eMMC / USB storage browser for `.STL` and `.VSLAB` files.
//!   3. `MotionJog`: Manual CoreXY / Z jogging with configurable step sizes (`0.1`, `1.0`, `10.0` mm).
//!   4. `Calibration`: 5x5 under-bed strain gauge topography heatmap and tare routines.
//!   5. `SlicerIntent`: Interactive Strength, Speed, and Accuracy sliders for on-printer JIT slicing.
//!   6. `NetworkSettings`: Wi-Fi & Ethernet configuration, IP display, and TCP :8899 status.
//!   7. `EmergencyFault`: Latched safety kernel shutdown banner, fault code readout, and reset button.
//! - Bottom navigation bar: 6 tabs (`80 px` wide, `y >= 240`).
//! - Binary PPM export (`P6 480 272 255`) for headless test verification and UI snapshot capture.

extern crate alloc;
use crate::peripherals::Gt911TouchPoint;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub const LCD_WIDTH: usize = 480;
pub const LCD_HEIGHT: usize = 272;
pub const TOTAL_PIXELS: usize = LCD_WIDTH * LCD_HEIGHT;

/// RGB565 Color Palette Constants for the Vectra Industrial Dark-Mode GUI.
pub const COLOR_BG_DARK: u16 = rgb565(14, 19, 26);
pub const COLOR_PANEL_CARD: u16 = rgb565(24, 34, 47);
pub const COLOR_PANEL_CARD_LIGHT: u16 = rgb565(36, 50, 68);
pub const COLOR_ACCENT_CYAN: u16 = rgb565(0, 212, 255);
pub const COLOR_SAFE_GREEN: u16 = rgb565(0, 230, 118);
pub const COLOR_WARN_AMBER: u16 = rgb565(255, 179, 0);
pub const COLOR_FAULT_RED: u16 = rgb565(255, 61, 0);
pub const COLOR_TEXT_WHITE: u16 = rgb565(244, 247, 250);
pub const COLOR_TEXT_MUTED: u16 = rgb565(138, 153, 173);
pub const COLOR_BUTTON_HIGHLIGHT: u16 = rgb565(0, 180, 216);

/// Packs 24-bit RGB888 into a 16-bit RGB565 word (`RRRR RGGG GGGB BBBB`).
#[inline(always)]
pub const fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 & 0xF8) << 8) | ((g as u16 & 0xFC) << 3) | ((b as u16) >> 3)
}

#[inline(always)]
fn float_diff_abs(a: f32, b: f32) -> f32 {
    let diff = a - b;
    if diff < 0.0 {
        -diff
    } else {
        diff
    }
}

/// 7 Top-Level Touchscreen Screens on the Flashforge Adventurer 5M.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiScreenId {
    Dashboard,
    FileBrowser,
    MotionJog,
    Calibration,
    SlicerIntent,
    NetworkSettings,
    EmergencyFault,
}

/// Snapshot of machine telemetry for rendering the active screen.
#[derive(Clone, Debug)]
pub struct UiDashboardState {
    pub hotend_actual_c: f32,
    pub hotend_target_c: f32,
    pub bed_actual_c: f32,
    pub bed_target_c: f32,
    pub pos_xyz_mm: [f32; 3],
    pub active_layer: u32,
    pub total_layers: u32,
    pub print_progress_pct: f32,
    pub is_printing: bool,
    pub active_filename: String,
    pub ip_address: [u8; 4],
    pub wifi_connected: bool,
    pub ethernet_connected: bool,
    pub port_8899_active: bool,
    pub bed_mesh_nm: [[i64; 5]; 5],
    pub has_fault: bool,
    pub fault_code: u16,
    pub fault_desc: String,
}

impl Default for UiDashboardState {
    fn default() -> Self {
        Self {
            hotend_actual_c: 215.0,
            hotend_target_c: 215.0,
            bed_actual_c: 60.0,
            bed_target_c: 60.0,
            pos_xyz_mm: [110.0, 110.0, 0.20],
            active_layer: 12,
            total_layers: 240,
            print_progress_pct: 5.0,
            is_printing: true,
            active_filename: String::from("BENCHY.STL"),
            ip_address: [192, 168, 1, 100],
            wifi_connected: true,
            ethernet_connected: false,
            port_8899_active: true,
            bed_mesh_nm: [[0; 5]; 5],
            has_fault: false,
            fault_code: 0,
            fault_desc: String::from("NO ACTIVE FAULTS"),
        }
    }
}

/// $480 \times 272$ RGB565 Double-Buffer Framebuffer.
pub struct FramebufferRgb565 {
    pub pixels: Vec<u16>,
}

impl Default for FramebufferRgb565 {
    fn default() -> Self {
        Self::new()
    }
}

/// Progress-bar geometry and colours.
#[derive(Clone, Copy, Debug)]
pub struct ProgressBarSpec {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub ratio: f32,
    pub fg: u16,
    pub bg: u16,
}

impl FramebufferRgb565 {
    pub fn new() -> Self {
        Self {
            pixels: vec![COLOR_BG_DARK; TOTAL_PIXELS],
        }
    }

    /// Clears the entire framebuffer with `color`.
    #[inline(always)]
    pub fn clear(&mut self, color: u16) {
        self.pixels.fill(color);
    }

    /// Sets pixel at `(x, y)` to `color` with bounds checking.
    #[inline(always)]
    pub fn set_pixel(&mut self, x: usize, y: usize, color: u16) {
        if x < LCD_WIDTH && y < LCD_HEIGHT {
            self.pixels[y * LCD_WIDTH + x] = color;
        }
    }

    /// Fills a rectangular region `(x, y, w, h)` with `color`.
    pub fn fill_rect(&mut self, x: u16, y: u16, w: u16, h: u16, color: u16) {
        let x0 = (x as usize).min(LCD_WIDTH);
        let y0 = (y as usize).min(LCD_HEIGHT);
        let x1 = ((x + w) as usize).min(LCD_WIDTH);
        let y1 = ((y + h) as usize).min(LCD_HEIGHT);

        for row in y0..y1 {
            let row_offset = row * LCD_WIDTH;
            self.pixels[row_offset + x0..row_offset + x1].fill(color);
        }
    }

    /// Draws a progress bar within `(x, y, w, h)`.
    pub fn draw_progress_bar(&mut self, bar: ProgressBarSpec) {
        let ProgressBarSpec {
            x,
            y,
            w,
            h,
            ratio,
            fg,
            bg,
        } = bar;
        self.fill_rect(x, y, w, h, bg);
        let clamped = ratio.clamp(0.0, 1.0);
        let filled_w = ((w as f32) * clamped) as u16;
        if filled_w > 0 {
            self.fill_rect(x, y, filled_w, h, fg);
        }
    }

    /// Renders an 8x8 ASCII bitmap character at `(x, y)`.
    pub fn draw_char_8x8(&mut self, x: u16, y: u16, ch: u8, color: u16) {
        let glyph = glyph_8x8(ch);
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
                    self.pixels[py * LCD_WIDTH + px] = color;
                }
            }
        }
    }

    /// Renders an ASCII text byte slice using the 8x8 bitmap font.
    pub fn draw_text_8x8(&mut self, mut x: u16, y: u16, text: &[u8], color: u16) {
        for &ch in text {
            if (x as usize) + 8 > LCD_WIDTH {
                break;
            }
            self.draw_char_8x8(x, y, ch, color);
            x += 8;
        }
    }

    /// Formats and renders an unsigned decimal integer at `(x, y)`.
    pub fn draw_u32_8x8(&mut self, x: u16, y: u16, mut val: u32, color: u16) {
        if val == 0 {
            self.draw_char_8x8(x, y, b'0', color);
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
            self.draw_char_8x8(cx, y, digits[i], color);
            cx += 8;
        }
    }
}

/// Compact 8x8 bitmap font glyph LUT.
const fn glyph_8x8(ch: u8) -> [u8; 8] {
    match ch {
        b' ' => [0x00; 8],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
        b',' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30],
        b'-' => [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00],
        b'+' => [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00],
        b'/' => [0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x00],
        b':' => [0x00, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00],
        b'%' => [0x62, 0x64, 0x08, 0x10, 0x26, 0x46, 0x00, 0x00],
        b'>' => [0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00],
        b'<' => [0x06, 0x0C, 0x18, 0x30, 0x18, 0x0C, 0x06, 0x00],
        b'[' => [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00],
        b']' => [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00],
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
        b'a'..=b'z' => [0x00, 0x3C, 0x06, 0x3E, 0x66, 0x66, 0x3E, 0x00],
        _ => [0x3C, 0x42, 0x42, 0x42, 0x42, 0x42, 0x3C, 0x00],
    }
}

/// 7-Screen Interactive Touchscreen UI Router & State Engine.
pub struct UiScreenRouter {
    pub active_screen: UiScreenId,
    pub selected_file_index: usize,
    pub jog_step_mm: f32,
    pub w_strength_pct: u8,
    pub w_speed_pct: u8,
    pub w_accuracy_pct: u8,
    pub fault_banner: String,
    pub file_list: Vec<String>,
}

impl Default for UiScreenRouter {
    fn default() -> Self {
        Self::new()
    }
}

impl UiScreenRouter {
    /// Initializes the router on the `Dashboard` screen with factory defaults.
    pub fn new() -> Self {
        Self {
            active_screen: UiScreenId::Dashboard,
            selected_file_index: 0,
            jog_step_mm: 1.0,
            w_strength_pct: 75,
            w_speed_pct: 60,
            w_accuracy_pct: 85,
            fault_banner: String::from("NO ACTIVE FAULTS"),
            file_list: vec![
                String::from("BENCHY.STL"),
                String::from("CALI_CAT.STL"),
                String::from("VORON_CUBE.VSLAB"),
                String::from("GEAR_BEARING.STL"),
            ],
        }
    }

    /// Handles a capacitive touch point from the Goodix GT911 (`pt.x in 0..480, pt.y in 0..272`).
    ///
    /// Evaluates:
    /// 1. Top E-STOP button (`x >= 420, y <= 32`).
    /// 2. Bottom navigation bar (`y >= 240`, 6 tabs of width `80 px` across `480 px`).
    /// 3. Active screen interactive controls (sliders, jog steps, file selection, calibration).
    pub fn handle_touch_point(&mut self, pt: &Gt911TouchPoint) -> Option<UiScreenId> {
        let x = pt.x.min((LCD_WIDTH - 1) as u16);
        let y = pt.y.min((LCD_HEIGHT - 1) as u16);

        // 1. Top Emergency Stop Button (active globally across all screens)
        if x >= 420 && y <= 32 {
            self.active_screen = UiScreenId::EmergencyFault;
            self.fault_banner = String::from("EMERGENCY STOP TRIGGERED BY OPERATOR");
            return Some(UiScreenId::EmergencyFault);
        }

        // 2. Bottom Navigation Bar (`y >= 240`, 6 tabs of width 80 px)
        if y >= 240 {
            let tab_idx = (x / 80).min(5);
            let target_screen = match tab_idx {
                0 => UiScreenId::Dashboard,
                1 => UiScreenId::FileBrowser,
                2 => UiScreenId::MotionJog,
                3 => UiScreenId::Calibration,
                4 => UiScreenId::SlicerIntent,
                5 => UiScreenId::NetworkSettings,
                _ => UiScreenId::Dashboard,
            };
            self.active_screen = target_screen;
            return Some(target_screen);
        }

        // 3. Screen-Specific Interactive Widgets
        match self.active_screen {
            UiScreenId::Dashboard => {
                // Preheat PLA button (16, 185, 130, 42)
                if (16..=146).contains(&x) && (185..=227).contains(&y) {
                    return Some(UiScreenId::Dashboard);
                }
                // Quick Slice button (330, 185, 130, 42)
                if (330..=460).contains(&x) && (185..=227).contains(&y) {
                    self.active_screen = UiScreenId::SlicerIntent;
                    return Some(UiScreenId::SlicerIntent);
                }
            }
            UiScreenId::FileBrowser => {
                // File list selection rows (Y = 44..176)
                if (44..=176).contains(&y) && !self.file_list.is_empty() {
                    let row = ((y - 44) / 32) as usize;
                    if row < self.file_list.len() {
                        self.selected_file_index = row;
                        return Some(UiScreenId::FileBrowser);
                    }
                }
                // Prev button (20..100, 190..230)
                if (20..=100).contains(&x) && (190..=230).contains(&y) {
                    self.selected_file_index = self.selected_file_index.saturating_sub(1);
                    return Some(UiScreenId::FileBrowser);
                }
                // Next button (120..200, 190..230)
                if (120..=200).contains(&x) && (190..=230).contains(&y) {
                    if !self.file_list.is_empty() {
                        self.selected_file_index =
                            (self.selected_file_index + 1).min(self.file_list.len() - 1);
                    }
                    return Some(UiScreenId::FileBrowser);
                }
                // Slice & Print selected file (240..460, 190..230)
                if (240..=460).contains(&x) && (190..=230).contains(&y) {
                    self.active_screen = UiScreenId::SlicerIntent;
                    return Some(UiScreenId::SlicerIntent);
                }
            }
            UiScreenId::MotionJog => {
                // Step size buttons: 0.1mm (20..90), 1.0mm (100..170), 10.0mm (180..260) at Y=190..230
                if (190..=230).contains(&y) {
                    if (20..=90).contains(&x) {
                        self.jog_step_mm = 0.1;
                        return Some(UiScreenId::MotionJog);
                    } else if (100..=170).contains(&x) {
                        self.jog_step_mm = 1.0;
                        return Some(UiScreenId::MotionJog);
                    } else if (180..=260).contains(&x) {
                        self.jog_step_mm = 10.0;
                        return Some(UiScreenId::MotionJog);
                    }
                }
                // Home All button (330..450, 190..230)
                if (330..=450).contains(&x) && (190..=230).contains(&y) {
                    return Some(UiScreenId::MotionJog);
                }
            }
            UiScreenId::Calibration => {
                // Probe Bed 5x5 (260..450, 60..100)
                if (260..=450).contains(&x) && (60..=100).contains(&y) {
                    return Some(UiScreenId::Calibration);
                }
                // Tare Strain U7 (260..450, 115..155)
                if (260..=450).contains(&x) && (115..=155).contains(&y) {
                    return Some(UiScreenId::Calibration);
                }
            }
            UiScreenId::SlicerIntent => {
                // Sliders across X=130..430
                if (130..=430).contains(&x) {
                    let pct = (((x - 130) as u32 * 100) / 300).min(100) as u8;
                    // Strength Slider (Y = 60..86)
                    if (60..=86).contains(&y) {
                        self.w_strength_pct = pct;
                        return Some(UiScreenId::SlicerIntent);
                    }
                    // Speed Slider (Y = 100..126)
                    if (100..=126).contains(&y) {
                        self.w_speed_pct = pct;
                        return Some(UiScreenId::SlicerIntent);
                    }
                    // Accuracy Slider (Y = 140..166)
                    if (140..=166).contains(&y) {
                        self.w_accuracy_pct = pct;
                        return Some(UiScreenId::SlicerIntent);
                    }
                }
                // JIT Slice & Print button (140..340, 190..230)
                if (140..=340).contains(&x) && (190..=230).contains(&y) {
                    self.active_screen = UiScreenId::Dashboard;
                    return Some(UiScreenId::Dashboard);
                }
            }
            UiScreenId::NetworkSettings => {
                // Reconnect / Toggle Wi-Fi (20..220, 190..230)
                if (20..=220).contains(&x) && (190..=230).contains(&y) {
                    return Some(UiScreenId::NetworkSettings);
                }
            }
            UiScreenId::EmergencyFault => {
                // Reset / Clear Fault button (140..340, 185..230)
                if (140..=340).contains(&x) && (185..=230).contains(&y) {
                    self.active_screen = UiScreenId::Dashboard;
                    self.fault_banner = String::from("NO ACTIVE FAULTS");
                    return Some(UiScreenId::Dashboard);
                }
            }
        }

        None
    }

    /// Renders the complete $480 \times 272$ RGB565 UI for `self.active_screen`.
    pub fn render_active_screen(&self, fb: &mut FramebufferRgb565, state: &UiDashboardState) {
        fb.clear(COLOR_BG_DARK);

        // 1. Global Header Bar (height 36 px)
        fb.fill_rect(0, 0, LCD_WIDTH as u16, 36, COLOR_PANEL_CARD);
        let header_title: &[u8] = match self.active_screen {
            UiScreenId::Dashboard => b"DASHBOARD // AD5M TELEMETRY",
            UiScreenId::FileBrowser => b"FILE BROWSER // EMMC & USB",
            UiScreenId::MotionJog => b"MOTION JOG // COREXY KINEMATICS",
            UiScreenId::Calibration => b"CALIBRATION // 5X5 STRAIN MESH",
            UiScreenId::SlicerIntent => b"SLICER INTENT // PARETO TUNING",
            UiScreenId::NetworkSettings => b"NETWORK // TCP :8899 & WIFI",
            UiScreenId::EmergencyFault => b"SAFETY KERNEL FAULT BANNER",
        };
        fb.draw_text_8x8(16, 14, header_title, COLOR_TEXT_WHITE);

        // Top right E-STOP button
        fb.fill_rect(420, 3, 54, 30, COLOR_FAULT_RED);
        fb.draw_text_8x8(428, 14, b"ESTOP", COLOR_TEXT_WHITE);

        // 2. Active Screen Content
        match self.active_screen {
            UiScreenId::Dashboard => self.render_dashboard(fb, state),
            UiScreenId::FileBrowser => self.render_file_browser(fb),
            UiScreenId::MotionJog => self.render_motion_jog(fb, state),
            UiScreenId::Calibration => self.render_calibration(fb, state),
            UiScreenId::SlicerIntent => self.render_slicer_intent(fb),
            UiScreenId::NetworkSettings => self.render_network_settings(fb, state),
            UiScreenId::EmergencyFault => self.render_emergency_fault(fb, state),
        }

        // 3. Bottom Navigation Bar (height 32 px at y = 240..272, 6 tabs of width 80 px)
        self.render_bottom_nav_bar(fb);
    }

    fn render_bottom_nav_bar(&self, fb: &mut FramebufferRgb565) {
        let tabs = [
            (UiScreenId::Dashboard, &b"DASH"[..]),
            (UiScreenId::FileBrowser, &b"FILES"[..]),
            (UiScreenId::MotionJog, &b"JOG"[..]),
            (UiScreenId::Calibration, &b"CALIB"[..]),
            (UiScreenId::SlicerIntent, &b"INTENT"[..]),
            (UiScreenId::NetworkSettings, &b"NET"[..]),
        ];

        for (idx, (scr_id, label)) in tabs.iter().enumerate() {
            let x = (idx as u16) * 80;
            let is_active = self.active_screen == *scr_id;
            let bg = if is_active {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            };
            let fg = if is_active {
                COLOR_BG_DARK
            } else {
                COLOR_TEXT_WHITE
            };

            fb.fill_rect(x, 240, 79, 32, bg);
            let tx = x + (40 - (label.len() as u16 * 4));
            fb.draw_text_8x8(tx, 252, label, fg);
        }
    }

    fn render_dashboard(&self, fb: &mut FramebufferRgb565, state: &UiDashboardState) {
        // Hotend Card (16, 46, 216, 68)
        fb.fill_rect(16, 46, 216, 68, COLOR_PANEL_CARD);
        fb.draw_text_8x8(26, 54, b"HOTEND:", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(90, 54, state.hotend_actual_c as u32, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(120, 54, b"/", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(130, 54, state.hotend_target_c as u32, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(160, 54, b"C", COLOR_TEXT_MUTED);
        let hotend_ratio = state.hotend_actual_c / 280.0;
        fb.draw_progress_bar(ProgressBarSpec {
            x: 26,
            y: 88,
            w: 196,
            h: 14,
            ratio: hotend_ratio,
            fg: COLOR_WARN_AMBER,
            bg: COLOR_PANEL_CARD_LIGHT,
        });

        // Bed Card (248, 46, 216, 68)
        fb.fill_rect(248, 46, 216, 68, COLOR_PANEL_CARD);
        fb.draw_text_8x8(258, 54, b"BED:", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(300, 54, state.bed_actual_c as u32, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(330, 54, b"/", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(340, 54, state.bed_target_c as u32, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(370, 54, b"C", COLOR_TEXT_MUTED);
        let bed_ratio = state.bed_actual_c / 110.0;
        fb.draw_progress_bar(ProgressBarSpec {
            x: 258,
            y: 88,
            w: 196,
            h: 14,
            ratio: bed_ratio,
            fg: COLOR_ACCENT_CYAN,
            bg: COLOR_PANEL_CARD_LIGHT,
        });

        // Printing Progress Card (16, 122, 448, 54)
        fb.fill_rect(16, 122, 448, 54, COLOR_PANEL_CARD);
        fb.draw_text_8x8(26, 130, b"JOB:", COLOR_TEXT_MUTED);
        fb.draw_text_8x8(66, 130, state.active_filename.as_bytes(), COLOR_TEXT_WHITE);
        fb.draw_text_8x8(260, 130, b"LAYER:", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(316, 130, state.active_layer, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(344, 130, b"/", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(356, 130, state.total_layers, COLOR_TEXT_WHITE);

        let prog = if state.total_layers > 0 {
            state.active_layer as f32 / state.total_layers as f32
        } else {
            0.0
        };
        fb.draw_progress_bar(ProgressBarSpec {
            x: 26,
            y: 152,
            w: 428,
            h: 14,
            ratio: prog,
            fg: COLOR_SAFE_GREEN,
            bg: COLOR_PANEL_CARD_LIGHT,
        });

        // Action Buttons
        fb.fill_rect(16, 186, 130, 42, COLOR_PANEL_CARD);
        fb.draw_text_8x8(34, 202, b"PREHEAT PLA", COLOR_TEXT_WHITE);

        fb.fill_rect(330, 186, 130, 42, COLOR_SAFE_GREEN);
        fb.draw_text_8x8(354, 202, b"QUICK SLICE", COLOR_BG_DARK);
    }

    fn render_file_browser(&self, fb: &mut FramebufferRgb565) {
        fb.fill_rect(16, 44, 448, 136, COLOR_PANEL_CARD);

        for (idx, file) in self.file_list.iter().take(4).enumerate() {
            let y = 48 + (idx as u16) * 32;
            let is_sel = idx == self.selected_file_index;
            if is_sel {
                fb.fill_rect(20, y, 440, 28, COLOR_PANEL_CARD_LIGHT);
                fb.draw_text_8x8(24, y + 10, b">", COLOR_ACCENT_CYAN);
            }
            let color = if is_sel {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_TEXT_WHITE
            };
            fb.draw_text_8x8(40, y + 10, file.as_bytes(), color);
        }

        // Action Buttons: Prev, Next, Slice & Print
        fb.fill_rect(20, 190, 80, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(36, 206, b"PREV", COLOR_TEXT_WHITE);

        fb.fill_rect(120, 190, 80, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(136, 206, b"NEXT", COLOR_TEXT_WHITE);

        fb.fill_rect(240, 190, 220, 40, COLOR_ACCENT_CYAN);
        fb.draw_text_8x8(280, 206, b"SELECT & SLICE", COLOR_BG_DARK);
    }

    fn render_motion_jog(&self, fb: &mut FramebufferRgb565, state: &UiDashboardState) {
        // Readout Card (16, 44, 448, 36)
        fb.fill_rect(16, 44, 448, 36, COLOR_PANEL_CARD);
        fb.draw_text_8x8(26, 58, b"POS X:", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(80, 58, state.pos_xyz_mm[0] as u32, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(140, 58, b"Y:", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(164, 58, state.pos_xyz_mm[1] as u32, COLOR_TEXT_WHITE);
        fb.draw_text_8x8(224, 58, b"Z:", COLOR_TEXT_MUTED);
        fb.draw_u32_8x8(248, 58, state.pos_xyz_mm[2] as u32, COLOR_TEXT_WHITE);

        // CoreXY Jog Direction Buttons
        fb.fill_rect(30, 90, 50, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(46, 106, b"-X", COLOR_TEXT_WHITE);
        fb.fill_rect(130, 90, 50, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(146, 106, b"+X", COLOR_TEXT_WHITE);

        fb.fill_rect(80, 85, 46, 24, COLOR_PANEL_CARD);
        fb.draw_text_8x8(94, 93, b"+Y", COLOR_TEXT_WHITE);
        fb.fill_rect(80, 112, 46, 24, COLOR_PANEL_CARD);
        fb.draw_text_8x8(94, 120, b"-Y", COLOR_TEXT_WHITE);

        // Z Jog Buttons
        fb.fill_rect(220, 90, 50, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(236, 106, b"-Z", COLOR_TEXT_WHITE);
        fb.fill_rect(280, 90, 50, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(296, 106, b"+Z", COLOR_TEXT_WHITE);

        // Home All
        fb.fill_rect(350, 90, 110, 40, COLOR_BUTTON_HIGHLIGHT);
        fb.draw_text_8x8(366, 106, b"HOME ALL", COLOR_BG_DARK);

        // Step Size Buttons
        fb.draw_text_8x8(20, 168, b"JOG STEP SIZE:", COLOR_TEXT_MUTED);
        let s01 = float_diff_abs(self.jog_step_mm, 0.1) < 0.05;
        let s10 = float_diff_abs(self.jog_step_mm, 1.0) < 0.05;
        let s100 = float_diff_abs(self.jog_step_mm, 10.0) < 0.05;

        fb.fill_rect(
            20,
            186,
            70,
            38,
            if s01 {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        fb.draw_text_8x8(
            32,
            202,
            b"0.1MM",
            if s01 { COLOR_BG_DARK } else { COLOR_TEXT_WHITE },
        );

        fb.fill_rect(
            100,
            186,
            70,
            38,
            if s10 {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        fb.draw_text_8x8(
            112,
            202,
            b"1.0MM",
            if s10 { COLOR_BG_DARK } else { COLOR_TEXT_WHITE },
        );

        fb.fill_rect(
            180,
            186,
            80,
            38,
            if s100 {
                COLOR_ACCENT_CYAN
            } else {
                COLOR_PANEL_CARD
            },
        );
        fb.draw_text_8x8(
            190,
            202,
            b"10.0MM",
            if s100 {
                COLOR_BG_DARK
            } else {
                COLOR_TEXT_WHITE
            },
        );
    }

    fn render_calibration(&self, fb: &mut FramebufferRgb565, state: &UiDashboardState) {
        // 5x5 Under-Bed Strain Gauge Topography Grid
        for gx in 0..5 {
            for gy in 0..5 {
                let z_nm = state.bed_mesh_nm[gx][gy];
                let z_mag = if z_nm < 0 { -z_nm } else { z_nm };
                let cell_color = if z_mag < 25_000 {
                    COLOR_SAFE_GREEN
                } else if z_mag < 75_000 {
                    COLOR_WARN_AMBER
                } else {
                    COLOR_FAULT_RED
                };
                let cx = 20 + (gx as u16) * 42;
                let cy = 48 + (gy as u16) * 34;
                fb.fill_rect(cx, cy, 38, 30, cell_color);
            }
        }

        // Action Buttons
        fb.fill_rect(260, 60, 190, 40, COLOR_SAFE_GREEN);
        fb.draw_text_8x8(280, 76, b"PROBE BED 5X5", COLOR_BG_DARK);

        fb.fill_rect(260, 115, 190, 40, COLOR_ACCENT_CYAN);
        fb.draw_text_8x8(280, 131, b"TARE STRAIN U7", COLOR_BG_DARK);

        fb.fill_rect(260, 170, 190, 40, COLOR_PANEL_CARD);
        fb.draw_text_8x8(280, 186, b"CALIBRATE PID", COLOR_TEXT_WHITE);
    }

    fn render_slicer_intent(&self, fb: &mut FramebufferRgb565) {
        // 1. Strength Slider (Y = 60..86)
        fb.draw_text_8x8(20, 68, b"STRENGTH:", COLOR_TEXT_WHITE);
        fb.draw_u32_8x8(100, 68, self.w_strength_pct as u32, COLOR_ACCENT_CYAN);
        let str_ratio = (self.w_strength_pct as f32) / 100.0;
        fb.draw_progress_bar(ProgressBarSpec {
            x: 130,
            y: 64,
            w: 300,
            h: 22,
            ratio: str_ratio,
            fg: COLOR_ACCENT_CYAN,
            bg: COLOR_PANEL_CARD,
        });

        // 2. Speed Slider (Y = 100..126)
        fb.draw_text_8x8(20, 108, b"SPEED:", COLOR_TEXT_WHITE);
        fb.draw_u32_8x8(100, 108, self.w_speed_pct as u32, COLOR_SAFE_GREEN);
        let spd_ratio = (self.w_speed_pct as f32) / 100.0;
        fb.draw_progress_bar(ProgressBarSpec {
            x: 130,
            y: 104,
            w: 300,
            h: 22,
            ratio: spd_ratio,
            fg: COLOR_SAFE_GREEN,
            bg: COLOR_PANEL_CARD,
        });

        // 3. Accuracy Slider (Y = 140..166)
        fb.draw_text_8x8(20, 148, b"ACCURACY:", COLOR_TEXT_WHITE);
        fb.draw_u32_8x8(100, 148, self.w_accuracy_pct as u32, COLOR_WARN_AMBER);
        let acc_ratio = (self.w_accuracy_pct as f32) / 100.0;
        fb.draw_progress_bar(ProgressBarSpec {
            x: 130,
            y: 144,
            w: 300,
            h: 22,
            ratio: acc_ratio,
            fg: COLOR_WARN_AMBER,
            bg: COLOR_PANEL_CARD,
        });

        // Action Button: JIT Slice & Print
        fb.fill_rect(140, 186, 200, 42, COLOR_SAFE_GREEN);
        fb.draw_text_8x8(174, 202, b"JIT SLICE & PRINT", COLOR_BG_DARK);
    }

    fn render_network_settings(&self, fb: &mut FramebufferRgb565, state: &UiDashboardState) {
        fb.fill_rect(16, 46, 448, 126, COLOR_PANEL_CARD);

        fb.draw_text_8x8(26, 58, b"IP ADDR:", COLOR_TEXT_MUTED);
        let ip_str = format!(
            "{}.{}.{}.{}",
            state.ip_address[0], state.ip_address[1], state.ip_address[2], state.ip_address[3]
        );
        fb.draw_text_8x8(96, 58, ip_str.as_bytes(), COLOR_TEXT_WHITE);

        fb.draw_text_8x8(26, 82, b"WIFI 2.4G:", COLOR_TEXT_MUTED);
        if state.wifi_connected {
            fb.draw_text_8x8(112, 82, b"CONNECTED [SMHC1 SDIO]", COLOR_SAFE_GREEN);
        } else {
            fb.draw_text_8x8(112, 82, b"DISCONNECTED", COLOR_FAULT_RED);
        }

        fb.draw_text_8x8(26, 106, b"PORT 8899:", COLOR_TEXT_MUTED);
        if state.port_8899_active {
            fb.draw_text_8x8(112, 106, b"LISTENING (ORCASLICER READY)", COLOR_ACCENT_CYAN);
        } else {
            fb.draw_text_8x8(112, 106, b"INACTIVE", COLOR_WARN_AMBER);
        }

        fb.draw_text_8x8(26, 130, b"EMAC 100M:", COLOR_TEXT_MUTED);
        fb.draw_text_8x8(112, 130, b"LINK STANDBY (RMII)", COLOR_TEXT_WHITE);

        // Action: Reconnect Wi-Fi
        fb.fill_rect(20, 186, 200, 42, COLOR_PANEL_CARD);
        fb.draw_text_8x8(48, 202, b"RECONNECT WIFI", COLOR_TEXT_WHITE);
    }

    fn render_emergency_fault(&self, fb: &mut FramebufferRgb565, state: &UiDashboardState) {
        // Red Emergency Banner (16, 46, 448, 126)
        fb.fill_rect(16, 46, 448, 126, COLOR_FAULT_RED);
        fb.draw_text_8x8(
            32,
            60,
            b"*** SAFETY KERNEL EMERGENCY SHUTDOWN ***",
            COLOR_TEXT_WHITE,
        );

        fb.draw_text_8x8(32, 84, b"FAULT CODE:", COLOR_TEXT_WHITE);
        fb.draw_u32_8x8(130, 84, state.fault_code as u32, COLOR_TEXT_WHITE);

        fb.draw_text_8x8(32, 108, b"MSG:", COLOR_TEXT_WHITE);
        fb.draw_text_8x8(70, 108, self.fault_banner.as_bytes(), COLOR_TEXT_WHITE);

        fb.draw_text_8x8(
            32,
            132,
            b"ALL POWER GATES & STEP-DMA FORCED OFF",
            COLOR_TEXT_WHITE,
        );

        // Reset Button
        fb.fill_rect(140, 186, 200, 42, COLOR_PANEL_CARD);
        fb.draw_text_8x8(170, 202, b"CLEAR FAULT & REBOOT", COLOR_TEXT_WHITE);
    }
}

/// Serializes the $480 \times 272$ RGB565 framebuffer into a standard binary PPM image (`P6`).
///
/// Output format:
/// `P6\n480 272\n255\n` followed by $480 \times 272 \times 3 = 391,680$ binary RGB888 bytes.
pub fn export_rgb565_to_ppm(fb: &FramebufferRgb565, out_ppm: &mut Vec<u8>) {
    let header = b"P6\n480 272\n255\n";
    out_ppm.clear();
    out_ppm.reserve(header.len() + TOTAL_PIXELS * 3);
    out_ppm.extend_from_slice(header);

    for &px in &fb.pixels {
        let r5 = ((px >> 11) & 0x1F) as u8;
        let g6 = ((px >> 5) & 0x3F) as u8;
        let b5 = (px & 0x1F) as u8;

        // Unpack 5-bit / 6-bit color channels to standard 8-bit RGB888
        let r8 = (r5 << 3) | (r5 >> 2);
        let g8 = (g6 << 2) | (g6 >> 4);
        let b8 = (b5 << 3) | (b5 >> 2);

        out_ppm.push(r8);
        out_ppm.push(g8);
        out_ppm.push(b8);
    }
}
