//! Wear-Leveled Flash Page Settings Journal for Persistent Printer Calibration.
//!
//! Provides a fault-tolerant, append-only Flash page journal across 2 physical Flash pages
//! (`2 KB` each) for storing calibrated printer parameters:
//! - Hotend & Heated Bed PID gains.
//! - Pressure Advance $K$ factor.
//! - Input Shaper resonance frequency ($f_n$) and type (MZV / EI / ZV) per axis.
//! - 5x5 Under-bed strain-gauge height mesh (`nm`) and global Z-offset (`mm`).
//!
//! Protocol Invariants:
//! - Records are tagged with magic (`0x5650_5354` = `"VPST"`), generation counter, length, payload, and Castagnoli CRC-32C.
//! - Append-only within the active page; wraps to the companion page with pre-erase upon exhaustion.
//! - Boot-time recovery scans both pages and selects the newest uncorrupted generation.
//! - Abstracted via `FlashBackend` trait enabling complete RAM mock unit testing.

use crate::flash_iap::FlashIapError;
use vectra_core::math::crc32c;

/// Magic 32-bit header identifying a valid settings journal entry (`"VPST"`).
pub const SETTINGS_RECORD_MAGIC: u32 = 0x5650_5354;

/// Serialized payload size for `PrinterSettings` (144 bytes).
pub const SETTINGS_PAYLOAD_SIZE: usize = 144;

/// Total size of a journal record: 12-byte header + 144-byte payload + 4-byte CRC = 160 bytes.
pub const JOURNAL_RECORD_SIZE: usize = 160;

/// Default high-flash base addresses for the 2 settings journal pages on the N32G455 (Pages 254 & 255).
pub const DEFAULT_JOURNAL_PAGE_0: u32 = 0x0807_F000;
pub const DEFAULT_JOURNAL_PAGE_1: u32 = 0x0807_F800;

/// Persistent calibrated printer configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrinterSettings {
    // Hotend PID gains
    pub hotend_kp: f32,
    pub hotend_ki: f32,
    pub hotend_kd: f32,

    // Heated Bed PID gains
    pub bed_kp: f32,
    pub bed_ki: f32,
    pub bed_kd: f32,

    // Pressure Advance K factor (s)
    pub pressure_advance_k: f32,

    // Input Shaper Configuration (X and Y)
    pub shaper_type_x: u8,
    pub shaper_freq_x_hz: f32,
    pub shaper_type_y: u8,
    pub shaper_freq_y_hz: f32,

    // Global probe / nozzle Z offset in millimeters
    pub z_offset_mm: f32,

    // 5x5 Under-Bed Strain Gauge leveling mesh offsets in nanometers
    pub bed_mesh_5x5_z_nm: [[i32; 5]; 5],
}

impl PrinterSettings {
    /// Constructs default factory settings matching audited AD5M hardware values.
    pub const fn new() -> Self {
        Self {
            hotend_kp: 14.2,
            hotend_ki: 0.95,
            hotend_kd: 22.0,
            bed_kp: 10.0,
            bed_ki: 0.50,
            bed_kd: 40.0,
            pressure_advance_k: 0.040,
            shaper_type_x: 2, // MZV
            shaper_freq_x_hz: 45.0,
            shaper_type_y: 2, // MZV
            shaper_freq_y_hz: 42.0,
            z_offset_mm: 0.0,
            bed_mesh_5x5_z_nm: [[0; 5]; 5],
        }
    }

    /// Serializes settings into a 144-byte little-endian binary slice.
    pub fn to_bytes(&self) -> [u8; SETTINGS_PAYLOAD_SIZE] {
        let mut out = [0u8; SETTINGS_PAYLOAD_SIZE];

        out[0..4].copy_from_slice(&self.hotend_kp.to_le_bytes());
        out[4..8].copy_from_slice(&self.hotend_ki.to_le_bytes());
        out[8..12].copy_from_slice(&self.hotend_kd.to_le_bytes());

        out[12..16].copy_from_slice(&self.bed_kp.to_le_bytes());
        out[16..20].copy_from_slice(&self.bed_ki.to_le_bytes());
        out[20..24].copy_from_slice(&self.bed_kd.to_le_bytes());

        out[24..28].copy_from_slice(&self.pressure_advance_k.to_le_bytes());

        out[28] = self.shaper_type_x;
        out[29] = self.shaper_type_y;
        out[30] = 0; // reserved padding
        out[31] = 0; // reserved padding

        out[32..36].copy_from_slice(&self.shaper_freq_x_hz.to_le_bytes());
        out[36..40].copy_from_slice(&self.shaper_freq_y_hz.to_le_bytes());

        out[40..44].copy_from_slice(&self.z_offset_mm.to_le_bytes());

        // 25 points * 4 bytes = 100 bytes (offset 44 .. 144)
        let mut idx = 44;
        for row in 0..5 {
            for col in 0..5 {
                out[idx..idx + 4].copy_from_slice(&self.bed_mesh_5x5_z_nm[row][col].to_le_bytes());
                idx += 4;
            }
        }

        out
    }

    /// Deserializes settings from a 144-byte little-endian binary slice.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < SETTINGS_PAYLOAD_SIZE {
            return None;
        }

        let hotend_kp = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let hotend_ki = f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let hotend_kd = f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);

        let bed_kp = f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let bed_ki = f32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let bed_kd = f32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);

        let pressure_advance_k = f32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);

        let shaper_type_x = bytes[28];
        let shaper_type_y = bytes[29];

        let shaper_freq_x_hz = f32::from_le_bytes([bytes[32], bytes[33], bytes[34], bytes[35]]);
        let shaper_freq_y_hz = f32::from_le_bytes([bytes[36], bytes[37], bytes[38], bytes[39]]);

        let z_offset_mm = f32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);

        let mut bed_mesh_5x5_z_nm = [[0i32; 5]; 5];
        let mut idx = 44;
        for row in 0..5 {
            for col in 0..5 {
                bed_mesh_5x5_z_nm[row][col] = i32::from_le_bytes([
                    bytes[idx],
                    bytes[idx + 1],
                    bytes[idx + 2],
                    bytes[idx + 3],
                ]);
                idx += 4;
            }
        }

        Some(Self {
            hotend_kp,
            hotend_ki,
            hotend_kd,
            bed_kp,
            bed_ki,
            bed_kd,
            pressure_advance_k,
            shaper_type_x,
            shaper_freq_x_hz,
            shaper_type_y,
            shaper_freq_y_hz,
            z_offset_mm,
            bed_mesh_5x5_z_nm,
        })
    }
}

impl Default for PrinterSettings {
    fn default() -> Self {
        Self::new()
    }
}

/// Hardware abstraction trait decoupling Flash IAP physical registers from storage logic.
pub trait FlashBackend {
    /// Returns the sector/page size in bytes (normally 2048).
    fn page_size(&self) -> usize;
    /// Reads a slice of bytes from physical address `addr`.
    fn read_bytes(&self, addr: u32, buf: &mut [u8]) -> Result<(), FlashIapError>;
    /// Erases a 2 KB Flash page starting at `page_addr`.
    fn erase_page(&mut self, page_addr: u32) -> Result<(), FlashIapError>;
    /// Programs a 32-bit word at `addr`.
    fn program_word(&mut self, addr: u32, word: u32) -> Result<(), FlashIapError>;

    /// Programs an arbitrary byte slice by writing 32-bit words.
    fn program_bytes(&mut self, addr: u32, data: &[u8]) -> Result<(), FlashIapError> {
        let mut offset = 0;
        while offset < data.len() {
            let mut chunk = [0xFFu8; 4];
            let len = (data.len() - offset).min(4);
            chunk[..len].copy_from_slice(&data[offset..offset + len]);
            let word = u32::from_le_bytes(chunk);
            self.program_word(addr + offset as u32, word)?;
            offset += 4;
        }
        Ok(())
    }
}

/// In-memory RAM mock backend for deterministic `no_std` host unit testing.
pub struct MockFlashBackend<const N: usize> {
    pub base_addr: u32,
    pub page_size: usize,
    pub memory: [u8; N],
    pub page_erase_counts: [u32; 8],
    pub word_write_counts: u32,
}

impl<const N: usize> MockFlashBackend<N> {
    pub const fn new(base_addr: u32, page_size: usize) -> Self {
        Self {
            base_addr,
            page_size,
            memory: [0xFF; N],
            page_erase_counts: [0; 8],
            word_write_counts: 0,
        }
    }
}

impl<const N: usize> FlashBackend for MockFlashBackend<N> {
    fn page_size(&self) -> usize {
        self.page_size
    }

    fn read_bytes(&self, addr: u32, buf: &mut [u8]) -> Result<(), FlashIapError> {
        if addr < self.base_addr || (addr as usize + buf.len()) > (self.base_addr as usize + N) {
            return Err(FlashIapError::InvalidAddress(addr));
        }
        let offset = (addr - self.base_addr) as usize;
        buf.copy_from_slice(&self.memory[offset..offset + buf.len()]);
        Ok(())
    }

    fn erase_page(&mut self, page_addr: u32) -> Result<(), FlashIapError> {
        if page_addr < self.base_addr
            || (page_addr as usize + self.page_size) > (self.base_addr as usize + N)
        {
            return Err(FlashIapError::InvalidAddress(page_addr));
        }
        let offset = (page_addr - self.base_addr) as usize;
        let page_idx = offset / self.page_size;
        for i in 0..self.page_size {
            self.memory[offset + i] = 0xFF;
        }
        if page_idx < self.page_erase_counts.len() {
            self.page_erase_counts[page_idx] += 1;
        }
        Ok(())
    }

    fn program_word(&mut self, addr: u32, word: u32) -> Result<(), FlashIapError> {
        if addr < self.base_addr || (addr as usize + 4) > (self.base_addr as usize + N) {
            return Err(FlashIapError::InvalidAddress(addr));
        }
        if (addr & 0x03) != 0 {
            return Err(FlashIapError::UnalignedAddress(addr));
        }
        let offset = (addr - self.base_addr) as usize;
        let wb = word.to_le_bytes();
        // Emulate NOR flash bit clearing: new_bits = old_bits & write_bits
        for i in 0..4 {
            self.memory[offset + i] &= wb[i];
        }
        self.word_write_counts += 1;
        Ok(())
    }
}

/// Wear-Leveled Dual-Page Settings Journal.
pub struct SettingsJournal<B: FlashBackend> {
    pub backend: B,
    pub page_0_addr: u32,
    pub page_1_addr: u32,
    pub active_page_idx: u8,
    pub next_write_offset: usize,
    pub current_generation: u32,
    pub cached_settings: PrinterSettings,
}

impl<B: FlashBackend> SettingsJournal<B> {
    /// Creates a settings journal over two physical Flash pages.
    pub fn new(backend: B, page_0_addr: u32, page_1_addr: u32) -> Self {
        Self {
            backend,
            page_0_addr,
            page_1_addr,
            active_page_idx: 0,
            next_write_offset: 0,
            current_generation: 0,
            cached_settings: PrinterSettings::default(),
        }
    }

    /// Initializes and recovers persisted settings from Flash at boot.
    ///
    /// Scans both pages for records with valid magic and CRC32C, selecting the
    /// record with the highest generation counter. If no valid record exists,
    /// populates factory defaults.
    pub fn recover_or_default(&mut self) -> Result<PrinterSettings, FlashIapError> {
        let page_size = self.backend.page_size();
        let mut best_gen: u32 = 0;
        let mut best_settings: Option<PrinterSettings> = None;
        let mut best_page: u8 = 0;
        let mut best_offset: usize = 0;

        let pages = [self.page_0_addr, self.page_1_addr];

        for (p_idx, &page_base) in pages.iter().enumerate() {
            let mut offset = 0;
            while offset + JOURNAL_RECORD_SIZE <= page_size {
                let addr = page_base + offset as u32;
                let mut record_buf = [0u8; JOURNAL_RECORD_SIZE];
                self.backend.read_bytes(addr, &mut record_buf)?;

                let magic = u32::from_le_bytes([
                    record_buf[0],
                    record_buf[1],
                    record_buf[2],
                    record_buf[3],
                ]);
                // 0xFFFFFFFF means unwritten erased flash
                if magic == 0xFFFF_FFFF {
                    break;
                }

                if magic == SETTINGS_RECORD_MAGIC {
                    let gen = u32::from_le_bytes([
                        record_buf[4],
                        record_buf[5],
                        record_buf[6],
                        record_buf[7],
                    ]);
                    let len = u16::from_le_bytes([record_buf[8], record_buf[9]]) as usize;
                    let stored_crc = u32::from_le_bytes([
                        record_buf[156],
                        record_buf[157],
                        record_buf[158],
                        record_buf[159],
                    ]);

                    if len == SETTINGS_PAYLOAD_SIZE {
                        // Verify CRC32C over the first 156 bytes
                        let computed_crc = crc32c(&record_buf[0..156]);
                        if computed_crc == stored_crc {
                            if gen >= best_gen {
                                best_gen = gen;
                                if let Some(st) = PrinterSettings::from_bytes(&record_buf[12..156])
                                {
                                    best_settings = Some(st);
                                    best_page = p_idx as u8;
                                    best_offset = offset + JOURNAL_RECORD_SIZE;
                                }
                            }
                        }
                    }
                }

                offset += JOURNAL_RECORD_SIZE;
            }
        }

        if let Some(settings) = best_settings {
            self.cached_settings = settings;
            self.current_generation = best_gen;
            self.active_page_idx = best_page;
            self.next_write_offset = best_offset;
        } else {
            // No valid record found: initialize default settings
            self.cached_settings = PrinterSettings::default();
            self.current_generation = 0;
            self.active_page_idx = 0;
            self.next_write_offset = 0;
        }

        Ok(self.cached_settings)
    }

    /// Persists settings to the wear-leveled journal.
    ///
    /// Appends to the active page, or erases and wraps to the alternate page if full.
    pub fn save_settings(&mut self, settings: &PrinterSettings) -> Result<u32, FlashIapError> {
        let page_size = self.backend.page_size();
        let next_gen = self.current_generation.wrapping_add(1);

        // Check if active page has room for another 160-byte record
        if self.next_write_offset + JOURNAL_RECORD_SIZE > page_size {
            // Page full: wrap to the alternate page
            let new_page_idx = 1 - self.active_page_idx;
            let target_page_addr = if new_page_idx == 0 {
                self.page_0_addr
            } else {
                self.page_1_addr
            };

            // Pre-erase destination page
            self.backend.erase_page(target_page_addr)?;
            self.active_page_idx = new_page_idx;
            self.next_write_offset = 0;
        }

        let active_base = if self.active_page_idx == 0 {
            self.page_0_addr
        } else {
            self.page_1_addr
        };
        let write_addr = active_base + self.next_write_offset as u32;

        // Build 160-byte record
        let mut record = [0u8; JOURNAL_RECORD_SIZE];
        record[0..4].copy_from_slice(&SETTINGS_RECORD_MAGIC.to_le_bytes());
        record[4..8].copy_from_slice(&next_gen.to_le_bytes());
        record[8..10].copy_from_slice(&(SETTINGS_PAYLOAD_SIZE as u16).to_le_bytes());
        record[10..12].copy_from_slice(&0u16.to_le_bytes()); // padding

        let payload = settings.to_bytes();
        record[12..156].copy_from_slice(&payload);

        let digest = crc32c(&record[0..156]);
        record[156..160].copy_from_slice(&digest.to_le_bytes());

        // Program record to Flash
        self.backend.program_bytes(write_addr, &record)?;

        self.next_write_offset += JOURNAL_RECORD_SIZE;
        self.current_generation = next_gen;
        self.cached_settings = *settings;

        Ok(next_gen)
    }

    /// Resets settings to factory defaults and writes a new generation.
    pub fn reset_to_defaults(&mut self) -> Result<PrinterSettings, FlashIapError> {
        let defaults = PrinterSettings::default();
        self.save_settings(&defaults)?;
        Ok(defaults)
    }
}
