//! Fixed-Size Ring Event & Crash Log with eMMC Flush Support (`event_log.rs`).
//!
//! Maintains a non-volatile 32-byte structured event record stream across hardware faults,
//! brownouts, watchdog triggers, and filament runout events:
//! - 32-byte fixed-size binary records stamped with Castagnoli CRC-32C checksums.
//! - Ring buffer with const-generic capacity `CAP`.
//! - Filtering by `EventSeverity` (Debug, Info, Warning, Error, Critical).
//! - Direct serialisation into 512-byte eMMC sectors for crash-dump persistence.
//! - Dedicated hook helpers for Watchdog, Brownout, Thermal Runaway, and Filament Runout.

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::math::crc32c;

/// Magic 2-byte record header (`0x45, 0x56` = "EV").
pub const EVENT_RECORD_MAGIC: u16 = 0x4556;
/// Record size in bytes.
pub const EVENT_RECORD_SIZE: usize = 32;

/// Well-known hardware event codes.
pub const EVENT_CODE_SYSTEM_BOOT: u16 = 0x0001;
pub const EVENT_CODE_SYSTEM_SHUTDOWN: u16 = 0x0002;
pub const EVENT_CODE_WATCHDOG_TIMEOUT: u16 = 0x0010;
pub const EVENT_CODE_BROWNOUT: u16 = 0x0020;
pub const EVENT_CODE_THERMAL_FAULT: u16 = 0x0030;
pub const EVENT_CODE_FILAMENT_FAULT: u16 = 0x0040;
pub const EVENT_CODE_SAFETY_GATE_REJECT: u16 = 0x0050;
pub const EVENT_CODE_EMERGENCY_STOP: u16 = 0x00FF;

/// Severity classification for system events.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum EventSeverity {
    Debug = 0,
    Info = 1,
    Warning = 2,
    Error = 3,
    Critical = 4,
}

impl EventSeverity {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Debug,
            1 => Self::Info,
            2 => Self::Warning,
            3 => Self::Error,
            _ => Self::Critical,
        }
    }
}

/// Errors during record parsing and validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventLogError {
    InvalidMagic,
    CrcMismatch { expected: u32, actual: u32 },
    BufferTooSmall,
}

/// 32-byte binary event record layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct EventRecord {
    pub ts_us: u64,
    pub code: u16,
    pub severity: EventSeverity,
    pub arg: u64,
    pub crc32c: u32,
}

impl Default for EventRecord {
    fn default() -> Self {
        Self {
            ts_us: 0,
            code: 0,
            severity: EventSeverity::Debug,
            arg: 0,
            crc32c: 0,
        }
    }
}

impl EventRecord {
    /// Constructs a new `EventRecord` and calculates its CRC-32C digest.
    pub fn new(ts_us: u64, code: u16, severity: EventSeverity, arg: u64) -> Self {
        let mut rec = Self {
            ts_us,
            code,
            severity,
            arg,
            crc32c: 0,
        };
        let bytes = rec.to_bytes_without_crc();
        rec.crc32c = crc32c(&bytes[..28]);
        rec
    }

    fn to_bytes_without_crc(&self) -> [u8; EVENT_RECORD_SIZE] {
        let mut buf = [0u8; EVENT_RECORD_SIZE];
        buf[0..2].copy_from_slice(&EVENT_RECORD_MAGIC.to_le_bytes());
        buf[2..4].copy_from_slice(&self.code.to_le_bytes());
        buf[4] = self.severity as u8;
        buf[5] = 0; // reserved
        buf[6..8].copy_from_slice(&0u16.to_le_bytes()); // reserved
        buf[8..16].copy_from_slice(&self.ts_us.to_le_bytes());
        buf[16..24].copy_from_slice(&self.arg.to_le_bytes());
        buf[24..28].copy_from_slice(&0u32.to_le_bytes()); // extra
        buf[28..32].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    /// Serializes the record into exactly 32 bytes including its CRC-32C digest.
    pub fn to_bytes(&self) -> [u8; EVENT_RECORD_SIZE] {
        let mut buf = self.to_bytes_without_crc();
        let computed = crc32c(&buf[..28]);
        buf[28..32].copy_from_slice(&computed.to_le_bytes());
        buf
    }

    /// Parses a 32-byte slice and verifies the record magic and CRC-32C digest.
    pub fn from_bytes(bytes: &[u8; EVENT_RECORD_SIZE]) -> Result<Self, EventLogError> {
        let magic = u16::from_le_bytes([bytes[0], bytes[1]]);
        if magic != EVENT_RECORD_MAGIC {
            return Err(EventLogError::InvalidMagic);
        }

        let expected_crc = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
        let actual_crc = crc32c(&bytes[..28]);
        if actual_crc != expected_crc {
            return Err(EventLogError::CrcMismatch {
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        let code = u16::from_le_bytes([bytes[2], bytes[3]]);
        let severity = EventSeverity::from_u8(bytes[4]);
        let ts_us = u64::from_le_bytes([
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ]);
        let arg = u64::from_le_bytes([
            bytes[16], bytes[17], bytes[18], bytes[19], bytes[20], bytes[21], bytes[22], bytes[23],
        ]);

        Ok(Self {
            ts_us,
            code,
            severity,
            arg,
            crc32c: expected_crc,
        })
    }
}

/// Fixed-capacity circular event log for real-time `#![no_std]` crash journaling.
pub struct EventLog<const CAP: usize> {
    records: [EventRecord; CAP],
    head: usize,
    count: usize,
    total_logged: u64,
}

impl<const CAP: usize> Default for EventLog<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> EventLog<CAP> {
    pub const fn new() -> Self {
        Self {
            records: [EventRecord {
                ts_us: 0,
                code: 0,
                severity: EventSeverity::Debug,
                arg: 0,
                crc32c: 0,
            }; CAP],
            head: 0,
            count: 0,
            total_logged: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn capacity(&self) -> usize {
        CAP
    }

    pub fn total_logged(&self) -> u64 {
        self.total_logged
    }

    /// Appends an `EventRecord` into the circular ring buffer.
    pub fn push(&mut self, record: EventRecord) {
        if CAP == 0 {
            return;
        }
        self.records[self.head] = record;
        self.head = (self.head + 1) % CAP;
        if self.count < CAP {
            self.count += 1;
        }
        self.total_logged = self.total_logged.wrapping_add(1);
    }

    /// Queries logged records filtered by minimum severity level in chronological order.
    pub fn query_by_severity(&self, min_severity: EventSeverity) -> Vec<EventRecord> {
        let mut results = Vec::new();
        if self.count == 0 || CAP == 0 {
            return results;
        }

        let start = if self.count < CAP {
            0
        } else {
            self.head
        };

        for i in 0..self.count {
            let idx = (start + i) % CAP;
            let rec = self.records[idx];
            if rec.severity >= min_severity {
                results.push(rec);
            }
        }

        results
    }

    /// Serializes all currently held event records into a contiguous byte buffer for eMMC flushing.
    ///
    /// Writes 32 bytes per record and returns the total bytes written.
    pub fn serialize_for_emmc(&self, out: &mut [u8]) -> usize {
        if self.count == 0 || CAP == 0 {
            return 0;
        }

        let required = self.count * EVENT_RECORD_SIZE;
        if out.len() < required {
            return 0;
        }

        let start = if self.count < CAP {
            0
        } else {
            self.head
        };

        let mut offset = 0;
        for i in 0..self.count {
            let idx = (start + i) % CAP;
            let bytes = self.records[idx].to_bytes();
            out[offset..offset + EVENT_RECORD_SIZE].copy_from_slice(&bytes);
            offset += EVENT_RECORD_SIZE;
        }

        offset
    }

    /// Deserializes records from eMMC storage into this log.
    pub fn deserialize_from_emmc(&mut self, data: &[u8]) -> usize {
        let mut count = 0;
        for chunk in data.chunks_exact(EVENT_RECORD_SIZE) {
            let mut arr = [0u8; EVENT_RECORD_SIZE];
            arr.copy_from_slice(chunk);
            if let Ok(rec) = EventRecord::from_bytes(&arr) {
                self.push(rec);
                count += 1;
            }
        }
        count
    }

    // --- Hook Helpers ---

    /// Helper hook recording a hardware watchdog trigger event.
    pub fn record_watchdog_timeout(&mut self, ts_us: u64, core_id: u8, timeout_ms: u32) {
        let arg = ((core_id as u64) << 32) | (timeout_ms as u64);
        self.push(EventRecord::new(
            ts_us,
            EVENT_CODE_WATCHDOG_TIMEOUT,
            EventSeverity::Critical,
            arg,
        ));
    }

    /// Helper hook recording a power rail sag or brownout event.
    pub fn record_brownout(&mut self, ts_us: u64, voltage_mv: u32) {
        self.push(EventRecord::new(
            ts_us,
            EVENT_CODE_BROWNOUT,
            EventSeverity::Critical,
            voltage_mv as u64,
        ));
    }

    /// Helper hook recording a thermal runaway / heater sensor decouple fault.
    pub fn record_thermal_fault(&mut self, ts_us: u64, fault_code: u16, temp_deci_c: i32) {
        let arg = ((fault_code as u64) << 32) | (temp_deci_c as u32 as u64);
        self.push(EventRecord::new(
            ts_us,
            EVENT_CODE_THERMAL_FAULT,
            EventSeverity::Critical,
            arg,
        ));
    }

    /// Helper hook recording a filament runout or extruder stall event.
    pub fn record_filament_fault(&mut self, ts_us: u64, status_code: u16) {
        self.push(EventRecord::new(
            ts_us,
            EVENT_CODE_FILAMENT_FAULT,
            EventSeverity::Warning,
            status_code as u64,
        ));
    }
}
