//! Under-Bed 4-Point Strain Gauge Leveling & Snag Telemetry Protocol
//! (`Sub-MCU U7: STS8G1K08A` + 24-Bit $\Sigma-\Delta$ ADC `U4`).
//!
//! Hardware Audit Invariant: The AD5M hotend has ZERO load cells or nozzle force sensors.
//! All contact force detection occurs via the 4-point strain gauge bridge suspended beneath
//! the $220 \times 220\text{ mm}$ heated bed carrier:
//! - `H1` Command: Zero-Point Tare prior to probing each grid point.
//! - `H2 / H3` Commands: $500\text{ g}$ reference scale slope calibration.
//! - `H7` Command: $100\text{ Hz}$ real-time bed weight telemetry during active printing to detect
//!   nozzle snags, Z-axis mechanical binding, or part collision.
//! - `!PB4` Interrupt: Active-low hardware trigger at $200\text{ g} - 216\text{ g}$ ($\approx 2.0\text{ N}$).

use vectra_core::hardware_map::n32g455_mainboard::{
    PROBE_TRIGGER_MAX_GRAMS, PROBE_TRIGGER_MIN_GRAMS,
};
use vectra_core::math::crc8_tmc2209;
use vectra_core::vectra_ir::UnderBedLoadCellCommand;

/// Dimension of the standard $5 \times 5$ automated bed leveling mesh across the $220 \times 220\text{ mm}$ plate.
pub const MESH_GRID_DIM: usize = 5;
/// Maximum allowable transient downward/upward bed force (grams) during active printing before
/// `H7` telemetry triggers a nozzle snag / collision halt.
pub const ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS: i16 = 650;
/// Threshold for sustained nozzle snag force (grams) during active printing.
pub const ACTIVE_PRINT_SNAG_SUSTAINED_THRESHOLD_GRAMS: i16 = 300;
/// Time window (in milliseconds) of sustained force before triggering a snag fault.
pub const ACTIVE_PRINT_SNAG_SUSTAINED_WINDOW_MS: u32 = 250;
/// Sample period of Sub-MCU U7 H7 telemetry in milliseconds (100 Hz = 10 ms).
pub const H7_TELEMETRY_PERIOD_MS: u32 = 10;

/// State machine for the Under-Bed 4-Point Strain Gauge Probing Controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BedProbingState {
    Idle,
    /// Dispatched `H1` command to Sub-MCU U7; waiting for tare stabilization before descending Z.
    AwaitingH1TareAck {
        grid_x: usize,
        grid_y: usize,
    },
    /// Descending Z lead screw until `!PB4` active-low interrupt fires at $200\text{ g} - 216\text{ g}$.
    DescendingForContact {
        grid_x: usize,
        grid_y: usize,
        current_z_nm: i64,
    },
    /// `!PB4` interrupt latched exact Z coordinate for `(grid_x, grid_y)`.
    ContactLatched {
        grid_x: usize,
        grid_y: usize,
        latched_z_nm: i64,
    },
    /// Active printing with `H7` $100\text{ Hz}$ real-time weight monitoring enabled.
    MonitoringActivePrintH7 {
        latest_weight_grams: i16,
    },
    /// Fault state if force exceeds safe threshold without trigger or mid-print nozzle snag occurs.
    FaultOverload {
        measured_grams: u16,
    },
}

/// Under-Bed Strain Gauge Leveling, `H7` Snag Monitor & Bilinear Mesh Compensation Engine.
pub struct UnderBedStrainLevelingController {
    pub state: BedProbingState,
    /// Measured Z height offsets in nanometers ($1\text{ nm}$ resolution) across the $5 \times 5$ grid.
    pub mesh_z_offsets_nm: [[i64; MESH_GRID_DIM]; MESH_GRID_DIM],
    pub tare_count: u32,
    pub last_h7_weight_grams: i16,
    pub sustained_snag_samples: u32,
}

impl UnderBedStrainLevelingController {
    pub const fn new() -> Self {
        Self {
            state: BedProbingState::Idle,
            mesh_z_offsets_nm: [[0; MESH_GRID_DIM]; MESH_GRID_DIM],
            tare_count: 0,
            last_h7_weight_grams: 0,
            sustained_snag_samples: 0,
        }
    }

    /// Initiates probing at mesh point `(grid_x, grid_y)` by issuing an `H1` Tare command
    /// to Sub-MCU U7 (`STS8G1K08A`) to zero out thermal expansion drift.
    pub fn begin_probe_point(
        &mut self,
        grid_x: usize,
        grid_y: usize,
        uart_tx_buf: &mut [u8; 8],
    ) -> usize {
        self.state = BedProbingState::AwaitingH1TareAck { grid_x, grid_y };
        self.tare_count += 1;
        UnderBedLoadCellCommand::H1TareZeroReset.encode_frame(uart_tx_buf)
    }

    /// Transitions from `AwaitingH1TareAck` to Z descent once Sub-MCU U7 confirms zero-point tare.
    pub fn on_h1_tare_acknowledged(&mut self, start_z_nm: i64) {
        if let BedProbingState::AwaitingH1TareAck { grid_x, grid_y } = self.state {
            self.state = BedProbingState::DescendingForContact {
                grid_x,
                grid_y,
                current_z_nm: start_z_nm,
            };
        }
    }

    /// Enables `H7` $100\text{ Hz}$ real-time bed force streaming for active-print nozzle snag detection.
    pub fn start_h7_active_print_monitoring(&mut self, uart_tx_buf: &mut [u8; 8]) -> usize {
        self.sustained_snag_samples = 0;
        self.state = BedProbingState::MonitoringActivePrintH7 {
            latest_weight_grams: 0,
        };
        UnderBedLoadCellCommand::H7StreamTelemetry { enable: true }.encode_frame(uart_tx_buf)
    }

    /// Processes a $100\text{ Hz}$ `H7` weight telemetry reading (`weight_grams`) from Sub-MCU U7.
    /// Returns `Err` and enters `FaultOverload` if instantaneous force exceeds `ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS`
    /// or if sustained force exceeds `ACTIVE_PRINT_SNAG_SUSTAINED_THRESHOLD_GRAMS` for longer than `ACTIVE_PRINT_SNAG_SUSTAINED_WINDOW_MS`.
    #[inline(always)]
    pub fn on_h7_telemetry_sample(&mut self, weight_grams: i16) -> Result<(), &'static str> {
        self.last_h7_weight_grams = weight_grams;
        let abs_weight = weight_grams.unsigned_abs();

        if abs_weight >= ACTIVE_PRINT_SNAG_THRESHOLD_GRAMS as u16 {
            self.sustained_snag_samples = 0;
            self.state = BedProbingState::FaultOverload {
                measured_grams: abs_weight,
            };
            return Err(
                "H7 Under-Bed Strain Telemetry: Nozzle snag or mechanical binding detected",
            );
        }

        if abs_weight > ACTIVE_PRINT_SNAG_SUSTAINED_THRESHOLD_GRAMS as u16 {
            self.sustained_snag_samples += 1;
            if self.sustained_snag_samples * H7_TELEMETRY_PERIOD_MS
                > ACTIVE_PRINT_SNAG_SUSTAINED_WINDOW_MS
            {
                self.state = BedProbingState::FaultOverload {
                    measured_grams: abs_weight,
                };
                return Err(
                    "H7 Under-Bed Strain Telemetry: Sustained nozzle snag detected (>250ms)",
                );
            }
        } else {
            self.sustained_snag_samples = 0;
        }

        if matches!(self.state, BedProbingState::MonitoringActivePrintH7 { .. }) {
            self.state = BedProbingState::MonitoringActivePrintH7 {
                latest_weight_grams: weight_grams,
            };
        }
        Ok(())
    }

    /// Hardware fast-interrupt handler invoked when Mainboard pin `!PB4` goes low
    /// ($200\text{ g} \le F \le 216\text{ g}$, $\approx 2.0\text{ N}$).
    #[inline(always)]
    pub fn on_pb4_active_low_interrupt(&mut self, latched_z_nm: i64, measured_grams: u16) -> bool {
        if measured_grams > 450 {
            self.state = BedProbingState::FaultOverload { measured_grams };
            return false;
        }
        if let BedProbingState::DescendingForContact { grid_x, grid_y, .. } = self.state {
            if (PROBE_TRIGGER_MIN_GRAMS..=PROBE_TRIGGER_MAX_GRAMS).contains(&measured_grams) {
                self.mesh_z_offsets_nm[grid_x.min(MESH_GRID_DIM - 1)]
                    [grid_y.min(MESH_GRID_DIM - 1)] = latched_z_nm;
                self.state = BedProbingState::ContactLatched {
                    grid_x,
                    grid_y,
                    latched_z_nm,
                };
                return true;
            }
        }
        false
    }

    /// Serializes the latest 100 Hz strain gauge telemetry reading as a 5-byte UART5 frame:
    /// `[0xB5, weight_h, weight_l, status, crc8]`
    /// back to Host Core 1:
    /// - `weight_h, weight_l`: Signed 16-bit weight in grams (big-endian).
    /// - `status`: bitfield where bit 0 indicates contact latched, bit 1 indicates snag/overload fault.
    /// - `crc8`: CRC-8-ATM checksum over the 4-byte payload.
    pub fn serialize_uart5_telemetry_frame(&self, out_frame: &mut [u8; 5]) {
        let w_bytes = self.last_h7_weight_grams.to_be_bytes();
        let mut status: u8 = 0;
        if matches!(self.state, BedProbingState::ContactLatched { .. }) {
            status |= 0x01;
        }
        if matches!(self.state, BedProbingState::FaultOverload { .. }) {
            status |= 0x02;
        }
        out_frame[0] = 0xB5;
        out_frame[1] = w_bytes[0];
        out_frame[2] = w_bytes[1];
        out_frame[3] = status;
        out_frame[4] = crc8_tmc2209(&out_frame[..4]);
    }

    /// Evaluates bilinear Z topography compensation (in nanometers) at `(x_mm, y_mm)` across the
    /// $220 \times 220\text{ mm}$ build surface.
    pub fn sample_bilinear_z_compensation_nm(&self, x_mm: f32, y_mm: f32) -> i64 {
        let gx_f = ((x_mm / 220.0).clamp(0.0, 1.0)) * ((MESH_GRID_DIM - 1) as f32);
        let gy_f = ((y_mm / 220.0).clamp(0.0, 1.0)) * ((MESH_GRID_DIM - 1) as f32);

        let ix = (gx_f as usize).min(MESH_GRID_DIM - 2);
        let iy = (gy_f as usize).min(MESH_GRID_DIM - 2);
        let tx = gx_f - (ix as f32);
        let ty = gy_f - (iy as f32);

        let z00 = self.mesh_z_offsets_nm[ix][iy] as f32;
        let z10 = self.mesh_z_offsets_nm[ix + 1][iy] as f32;
        let z01 = self.mesh_z_offsets_nm[ix][iy + 1] as f32;
        let z11 = self.mesh_z_offsets_nm[ix + 1][iy + 1] as f32;

        let z0 = z00 + tx * (z10 - z00);
        let z1 = z01 + tx * (z11 - z01);
        (z0 + ty * (z1 - z0)) as i64
    }
}

impl Default for UnderBedStrainLevelingController {
    fn default() -> Self {
        Self::new()
    }
}
