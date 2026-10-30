//! Mainboard Motion MCU (`N32G455VEL7`) Real-Time UART5 Protocol Executive & NTC 3950 ADC Converter.
//!
//! Coordinates all real-time peripherals on the Mainboard MCU:
//! - `UART5` (`230,400 baud`) frame decoding from Host Core 1:
//!   - `0xAA, 0x55`: Split-MCU Emergency Homing Halt -> flushes `TIM1` `GPIOA/GPIOC->PBSC` DMA buffers.
//!   - `0xB1`: $4\text{ kHz}$ ($250\ \mu\text{s}$) CoreXY + Z delta-step frame -> populates `DMA_A_BUF` & `DMA_C_BUF`.
//!   - `0xB2`: Under-bed strain gauge (`Sub-MCU U7: STS8G1K08A`) `H1` tare & `!PB4` probe latch.
//!   - `0xB3`: Heated bed target temperature (`PB9` PWM, $110^\circ\text{C}$ ceiling) & driver fan (`PB7`).

use crate::bed_leveling::UnderBedStrainLevelingController;
use crate::step_dma::{
    encode_subtick_pbsc_masks, flush_dma_buffers_for_homing_halt, GPIOA_STEP_CLEAR_MASK,
    GPIOC_STEP_CLEAR_MASK,
};
use crate::thermal_fans::MainboardThermalFanController;
use crate::tmc2209::{Tmc2209AxisChannel, Tmc2209InitSequence};
use vectra_core::hardware_map::n32g455_mainboard::SUBTICKS_PER_FRAME;
use vectra_core::math::crc8_tmc2209;

/// Converts a 12-bit ADC reading (`0..=4095`, $4.7\text{ k}\Omega$ pull-up) from a
/// $100\text{ k}\Omega$ NTC 3950 thermistor (`PC3` / `ADC1_IN13` on Mainboard or `eboard:PA0` on Toolhead)
/// into degrees Celsius ($^\circ\text{C}$) using a calibrated piecewise-linear lookup table.
pub fn ntc3950_adc12_to_celsius(adc_raw: u16) -> f32 {
    // Sorted (adc_12bit, temp_celsius) calibration table for 100k NTC 3950 with 4.7k pullup
    const LUT: [(u16, f32); 13] = [
        (35, 300.0),
        (52, 280.0),
        (80, 250.0),
        (131, 220.0),
        (195, 195.0),
        (308, 165.0),
        (535, 130.0),
        (815, 105.0),
        (1310, 80.0),
        (1960, 58.0),
        (2680, 40.0),
        (3310, 25.0),
        (3890, 5.0),
    ];

    let clamped = adc_raw.clamp(LUT[0].0, LUT[LUT.len() - 1].0);
    for pair in LUT.windows(2) {
        let (a0, t0) = pair[0];
        let (a1, t1) = pair[1];
        if clamped >= a0 && clamped <= a1 {
            let frac = (clamped - a0) as f32 / ((a1 - a0).max(1) as f32);
            return t0 + frac * (t1 - t0);
        }
    }
    25.0
}

/// Complete Mainboard Motion MCU (`N32G455VEL7`) Executive State.
pub struct MainboardMcuExecutive {
    pub dma_gpioa_subticks: [u32; SUBTICKS_PER_FRAME],
    pub dma_gpioc_subticks: [u32; SUBTICKS_PER_FRAME],
    pub pos_steps_a: i64,
    pub pos_steps_b: i64,
    pub pos_steps_z: i64,
    pub steppers_enabled: bool,
    pub emergency_halted: bool,
    pub bed_leveling: UnderBedStrainLevelingController,
    pub thermal_fans: MainboardThermalFanController,
}

impl MainboardMcuExecutive {
    pub const fn new() -> Self {
        Self {
            dma_gpioa_subticks: [GPIOA_STEP_CLEAR_MASK; SUBTICKS_PER_FRAME],
            dma_gpioc_subticks: [GPIOC_STEP_CLEAR_MASK; SUBTICKS_PER_FRAME],
            pos_steps_a: 0,
            pos_steps_b: 0,
            pos_steps_z: 0,
            steppers_enabled: false,
            emergency_halted: false,
            bed_leveling: UnderBedStrainLevelingController::new(),
            thermal_fans: MainboardThermalFanController::new(),
        }
    }

    /// Generates the startup TMC2209 single-wire UART configuration sequences for
    /// Mainboard X (`PC2`), Y (`PA4`), and Z (`PC5`).
    pub const fn startup_tmc2209_sequences(&self) -> [Tmc2209InitSequence; 3] {
        [
            Tmc2209InitSequence::for_axis(Tmc2209AxisChannel::XAxisPc2),
            Tmc2209InitSequence::for_axis(Tmc2209AxisChannel::YAxisPa4),
            Tmc2209InitSequence::for_axis(Tmc2209AxisChannel::ZAxisPc5),
        ]
    }

    /// Processes a 5-byte `UART5` frame `[cmd, b1, b2, b3, crc8]` or 4-byte emergency halt
    /// frame `[0xAA, 0x55, switch_id, 0xFF]` dispatched from Host Core 1.
    pub fn process_uart5_frame(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        if frame.len() >= 4 && frame[0] == 0xAA && frame[1] == 0x55 && frame[3] == 0xFF {
            // Split-MCU Homing Emergency Halt!
            self.emergency_halted = true;
            flush_dma_buffers_for_homing_halt(
                &mut self.dma_gpioa_subticks,
                &mut self.dma_gpioc_subticks,
            );
            return Ok(());
        }

        if frame.len() < 5 {
            return Err("Frame too short");
        }
        let expected_crc = crc8_tmc2209(&frame[..4]);
        if frame[4] != expected_crc {
            return Err("UART5 frame CRC8 mismatch");
        }

        match frame[0] {
            0xB1 => {
                // 4 kHz Synchronous Delta-Step Frame: [0xB1, da_steps, db_steps, dz_steps, crc8]
                let da = frame[1] as i8;
                let db = frame[2] as i8;
                let dz = frame[3] as i8;
                self.emergency_halted = false;
                self.steppers_enabled = true;
                self.pos_steps_a += da as i64;
                self.pos_steps_b += db as i64;
                self.pos_steps_z += dz as i64;
                encode_subtick_pbsc_masks(
                    da,
                    db,
                    dz,
                    &mut self.dma_gpioa_subticks,
                    &mut self.dma_gpioc_subticks,
                );
                Ok(())
            }
            0xB2 => {
                // Bed Leveling Probe Point Frame: [0xB2, grid_x, grid_y, 0, crc8]
                let grid_x = frame[1] as usize;
                let grid_y = frame[2] as usize;
                if grid_x >= crate::bed_leveling::MESH_GRID_DIM
                    || grid_y >= crate::bed_leveling::MESH_GRID_DIM
                {
                    return Err("Bed mesh probe grid coordinate out of bounds");
                }
                let mut u7_tx_buf = [0u8; 8];
                let _ = self
                    .bed_leveling
                    .begin_probe_point(grid_x, grid_y, &mut u7_tx_buf);
                Ok(())
            }
            0xB3 => {
                // Heated Bed Target Temperature Frame: [0xB3, temp_c_u8, enable_steppers, 0, crc8]
                let target_c = frame[1] as f32;
                self.steppers_enabled = frame[2] != 0;
                self.thermal_fans.set_bed_target_temp(target_c)
            }
            0xB4 => {
                // Dynamic Bed PWM Throttle Frame: [0xB4, max_bed_pwm_duty, 0, 0, crc8]
                let max_duty = frame[1];
                self.thermal_fans.set_max_bed_pwm_duty(max_duty);
                Ok(())
            }
            _ => Err("Unknown UART5 command opcode"),
        }
    }

    /// Serializes the latest 100 Hz under-bed strain gauge telemetry sample as a 5-byte UART5 frame:
    /// `[0xB5, weight_h, weight_l, status, crc8]` back to Host Core 1.
    pub fn emit_bed_telemetry_frame(&self, out_frame: &mut [u8; 5]) {
        self.bed_leveling.serialize_uart5_telemetry_frame(out_frame);
    }
}

impl Default for MainboardMcuExecutive {
    fn default() -> Self {
        Self::new()
    }
}
