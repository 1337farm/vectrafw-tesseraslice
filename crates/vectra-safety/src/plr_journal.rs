//! Power-Loss Recovery (PLR) Non-Volatile Journaling & Safe State Resumption.
//!
//! Maintains a 64-byte cyclic eMMC/FRAM journal snapshot record with Castagnoli CRC-32C
//! verification, and generates deterministic collision-free 8-step recovery execution plans.

use vectra_core::math::crc32c;
use vectra_core::vectra_ir::{VirLayerIndexEntry64, VirSegmentPacket128};

/// Stride in bytes of each full 3D quintic packet in the `.vir` stream.
pub const VIR_SEGMENT_STRIDE_BYTES: u64 = 128;

/// Magic header identifier (`"VPLR"` = `0x5650_4C52`).
pub const PLR_MAGIC: u32 = 0x5650_4C52;

/// Fixed snapshot record size in bytes.
pub const PLR_RECORD_SIZE: usize = 64;

/// 64-byte aligned non-volatile Power-Loss Recovery snapshot record.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C, align(4))]
pub struct PlrSnapshotRecord {
    pub magic: u32,
    pub sequence: u32,
    pub active_spline_id: u32,
    pub u_norm_q32: u32,
    pub x_nm: i64,
    pub y_nm: i64,
    pub z_nm: i64,
    pub e_nm: i64,
    pub hotend_target_deci_c: u16,
    pub bed_target_deci_c: u16,
    pub fan_pwm: u8,
    pub flags: u8,
    pub layer_index: u16,
    pub reserved: u32,
    pub crc32c: u32,
}

impl Default for PlrSnapshotRecord {
    fn default() -> Self {
        Self {
            magic: PLR_MAGIC,
            sequence: 0,
            active_spline_id: 0,
            u_norm_q32: 0,
            x_nm: 0,
            y_nm: 0,
            z_nm: 0,
            e_nm: 0,
            hotend_target_deci_c: 2150, // 215.0 C
            bed_target_deci_c: 600,     // 60.0 C
            fan_pwm: 0,
            flags: 0,
            layer_index: 0,
            reserved: 0,
            crc32c: 0,
        }
    }
}

/// Discrete atomic operation in the safe post-blackout recovery sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RecoveryOperation {
    /// Heat print bed to target temperature before touching part.
    HeatBed { target_temp_c: f32 },
    /// Heat nozzle to extrusion melt temperature to prevent mechanical snag.
    HeatNozzle { target_temp_c: f32 },
    /// Lift Z axis relative by +2.0 mm to clear print surface.
    LiftZRelativeMm { delta_z_mm: f32 },
    /// Home X and Y axes only (preserving undisturbed Z height).
    HomeXYOnly,
    /// Prime and unretract filament by +3.0 mm.
    PrimeExtruderRelativeMm { delta_e_mm: f32 },
    /// Travel at safe clearance elevation to interrupted XY coordinate.
    MoveToXYAbsoluteMm { x_mm: f32, y_mm: f32 },
    /// Lower Z axis to exact interrupted print horizon.
    LowerZAbsoluteMm { z_mm: f32 },
    /// Re-engage real-time motion engine at exact active spline ID and normalized parameter $u$.
    ResumeSpline { spline_id: u32, u_norm_q32: u32 },
}

/// Total sequential steps in a full power-loss recovery plan.
pub const RECOVERY_PLAN_STEPS: usize = 8;

/// Ordered recovery plan executing the 8-stage safe resumption sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecoveryPlan {
    pub steps: [RecoveryOperation; RECOVERY_PLAN_STEPS],
}

/// Power-Loss Recovery Journal serializer, parser, and resumption planner.
pub struct PowerLossRecoveryJournal;

impl PowerLossRecoveryJournal {
    /// Serializes a snapshot into a 64-byte buffer, computing and updating its CRC-32C digest.
    pub fn serialize_snapshot(record: &mut PlrSnapshotRecord, out: &mut [u8; PLR_RECORD_SIZE]) {
        record.magic = PLR_MAGIC;

        out[0..4].copy_from_slice(&record.magic.to_le_bytes());
        out[4..8].copy_from_slice(&record.sequence.to_le_bytes());
        out[8..12].copy_from_slice(&record.active_spline_id.to_le_bytes());
        out[12..16].copy_from_slice(&record.u_norm_q32.to_le_bytes());
        out[16..24].copy_from_slice(&record.x_nm.to_le_bytes());
        out[24..32].copy_from_slice(&record.y_nm.to_le_bytes());
        out[32..40].copy_from_slice(&record.z_nm.to_le_bytes());
        out[40..48].copy_from_slice(&record.e_nm.to_le_bytes());
        out[48..50].copy_from_slice(&record.hotend_target_deci_c.to_le_bytes());
        out[50..52].copy_from_slice(&record.bed_target_deci_c.to_le_bytes());
        out[52] = record.fan_pwm;
        out[53] = record.flags;
        out[54..56].copy_from_slice(&record.layer_index.to_le_bytes());
        out[56..60].copy_from_slice(&record.reserved.to_le_bytes());

        let checksum = crc32c(&out[..60]);
        record.crc32c = checksum;
        out[60..64].copy_from_slice(&checksum.to_le_bytes());
    }

    /// Deserializes and validates a 64-byte snapshot record against its magic header and CRC-32C.
    pub fn deserialize_and_verify(bytes: &[u8; PLR_RECORD_SIZE]) -> Option<PlrSnapshotRecord> {
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if magic != PLR_MAGIC {
            return None;
        }

        let expected_crc = u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]);
        let computed_crc = crc32c(&bytes[..60]);
        if expected_crc != computed_crc {
            return None;
        }

        Some(PlrSnapshotRecord {
            magic,
            sequence: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            active_spline_id: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            u_norm_q32: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            x_nm: i64::from_le_bytes([
                bytes[16], bytes[17], bytes[18], bytes[19], bytes[20], bytes[21], bytes[22],
                bytes[23],
            ]),
            y_nm: i64::from_le_bytes([
                bytes[24], bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30],
                bytes[31],
            ]),
            z_nm: i64::from_le_bytes([
                bytes[32], bytes[33], bytes[34], bytes[35], bytes[36], bytes[37], bytes[38],
                bytes[39],
            ]),
            e_nm: i64::from_le_bytes([
                bytes[40], bytes[41], bytes[42], bytes[43], bytes[44], bytes[45], bytes[46],
                bytes[47],
            ]),
            hotend_target_deci_c: u16::from_le_bytes([bytes[48], bytes[49]]),
            bed_target_deci_c: u16::from_le_bytes([bytes[50], bytes[51]]),
            fan_pwm: bytes[52],
            flags: bytes[53],
            layer_index: u16::from_le_bytes([bytes[54], bytes[55]]),
            reserved: u32::from_le_bytes([bytes[56], bytes[57], bytes[58], bytes[59]]),
            crc32c: expected_crc,
        })
    }

    /// Constructs the deterministic 8-step collision-free recovery plan from the verified snapshot:
    /// 1. Heat bed to target temperature.
    /// 2. Heat nozzle to target temperature.
    /// 3. Lift Z axis by +2.0 mm relative.
    /// 4. Home X and Y axes only (preserving calibrated Z).
    /// 5. Prime extruder by +3.0 mm.
    /// 6. Rapid travel to interrupted XY coordinate.
    /// 7. Lower Z axis to exact interrupted print horizon `z_nm`.
    /// 8. Resume active spline packet execution.
    pub fn build_recovery_plan(record: &PlrSnapshotRecord) -> RecoveryPlan {
        let bed_temp = record.bed_target_deci_c as f32 * 0.1;
        let hotend_temp = record.hotend_target_deci_c as f32 * 0.1;
        let x_mm = (record.x_nm as f64 / 1_000_000.0) as f32;
        let y_mm = (record.y_nm as f64 / 1_000_000.0) as f32;
        let z_mm = (record.z_nm as f64 / 1_000_000.0) as f32;

        RecoveryPlan {
            steps: [
                RecoveryOperation::HeatBed {
                    target_temp_c: bed_temp,
                },
                RecoveryOperation::HeatNozzle {
                    target_temp_c: hotend_temp,
                },
                RecoveryOperation::LiftZRelativeMm { delta_z_mm: 2.0 },
                RecoveryOperation::HomeXYOnly,
                RecoveryOperation::PrimeExtruderRelativeMm { delta_e_mm: 3.0 },
                RecoveryOperation::MoveToXYAbsoluteMm { x_mm, y_mm },
                RecoveryOperation::LowerZAbsoluteMm { z_mm },
                RecoveryOperation::ResumeSpline {
                    spline_id: record.active_spline_id,
                    u_norm_q32: record.u_norm_q32,
                },
            ],
        }
    }

    /// Computes the exact file byte offset for resuming print execution at `segment_id`
    /// from `VirLayerIndexEntry64` in $O(1)$ time complexity:
    /// $$\text{offset} = \text{byte\_offset} + (\text{segment\_id} - \text{first\_segment\_id}) \times 128$$
    #[inline(always)]
    pub fn compute_o1_plr_seek_offset(layer_entry: &VirLayerIndexEntry64, segment_id: u32) -> u64 {
        layer_entry.seek_segment_offset(segment_id, VIR_SEGMENT_STRIDE_BYTES)
    }

    /// Verifies that the restored 128-byte `VirSegmentPacket128` matches the expected `segment_id`
    /// and passes Castagnoli CRC-32C verification.
    #[inline(always)]
    pub fn verify_restored_spline_packet(
        packet: &VirSegmentPacket128,
        expected_segment_id: u32,
    ) -> bool {
        packet.segment_id == expected_segment_id && packet.verify()
    }
}
