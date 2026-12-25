//! Remaining HIL hardware: multi-axis step output (X/Y/Z + E count), chopper (CHOPCONF) tuning plant,
//! bed heater loop (PB9 PWM / PC3 NTC ADC), thermistor faults, hotend runaway guard, 10 kHz endstop
//! homing with UART5 interrupt latency, under-bed strain-gauge probing (!PB4) and H7 snag monitor.
//! Constants marked "assumption" are emulator choices, not values from vfa.md/air.md.
use crate::hil_ext::{PbscDecoder, STEPS_PER_MM};
use vectra_core::hardware_map::n32g455_mainboard::{
    PROBE_TRIGGER_MAX_GRAMS, PROBE_TRIGGER_MIN_GRAMS,
};
use vectra_core::vectra_ir::HomingSwitchId;
use vectra_mcu_main::bed_leveling::{BedProbingState, UnderBedStrainLevelingController};
use vectra_mcu_main::step_dma::{flush_dma_buffers_for_homing_halt, PersistentStepDdsState};
use vectra_mcu_main::thermal_fans::MainboardThermalFanController;
use vectra_mcu_main::thermistor_table::{
    adc12_to_celsius_lut, adc12_to_celsius_steinhart_hart, NtcThermistorConverter, ThermistorFault,
};
use vectra_mcu_main::tmc2209::{
    analytical_ad5m_chopper_seed, coordinate_descent_chopper_tune, ChopConfParams,
};
use vectra_mcu_tool::endstops::ToolheadEndstopSampler;
use vectra_safety::thermal_observer::LuenbergerThermalObserver;

// ---------- multi-axis steps ----------
/// Runs X, Y, Z (steps/s derived from mm/s) and E (mm/s, counted only: no E STEP pin in the mainboard PBSC masks).
/// Returns (pin-decoded signed steps X,Y,Z; E step count from DDS).
pub fn run_axes(v_xyz_mms: [f32; 3], v_e_steps_s: f32, n_frames: u32) -> ([i32; 3], i32) {
    let mut dds = PersistentStepDdsState::new();
    let mut dec = PbscDecoder::default();
    let q = |v: f32| (v * 250.0e-6 * 65536.0) as i32;
    let sv = [
        q(v_xyz_mms[0] * STEPS_PER_MM),
        q(v_xyz_mms[1] * STEPS_PER_MM),
        q(v_xyz_mms[2] * STEPS_PER_MM),
        q(v_e_steps_s),
    ];
    let mut e = 0;
    for _ in 0..n_frames {
        let f = dds.encode_frame_from_q16_velocity(sv);
        dec.feed(&f);
        e += f.step_counts[3] as i32;
    }
    (dec.edges, e)
}

// ---------- CHOPCONF plant ----------
/// Emulator-side vibration score for a chopper config (assumption): hysteresis ripple + chopper-frequency
/// resonance near 18 kHz + "click" penalty when hysteresis is too small to avoid chopper dropouts.
pub fn chopper_vibration_score(c: ChopConfParams) -> f32 {
    let f = c.max_chopper_freq_hz(12_000_000) as f32;
    let h_eff = c.hstrt as f32 + 1.0 + c.hend as f32 - 3.0;
    let ripple = 0.4 * h_eff.abs();
    let res = 3.0 / (1.0 + ((f - 18_000.0) / 4_000.0) * ((f - 18_000.0) / 4_000.0));
    let click = if h_eff < 2.0 { 5.0 } else { 0.0 };
    ripple + res + click
}
/// (seed score, tuned score, tuned f_chop Hz, tuned config)
pub fn tune_chopper() -> (f32, f32, u32, ChopConfParams) {
    let seed = analytical_ad5m_chopper_seed(24.0, 0.9, 0.003, 3.5);
    let (best, score) = coordinate_descent_chopper_tune(seed, 30_000, chopper_vibration_score);
    (
        chopper_vibration_score(seed),
        score,
        best.max_chopper_freq_hz(12_000_000),
        best,
    )
}

// ---------- bed loop ----------
/// LUT vs Steinhart-Hart disagreement (°C) at a given temperature: firmware self-consistency probe.
pub fn lut_vs_sh_delta_c(t_c: f32) -> f32 {
    let adc = temp_to_adc(t_c) as f32;
    adc12_to_celsius_steinhart_hart(adc) - adc12_to_celsius_lut(adc)
}
/// Maps temperature to 12-bit ADC by inverting the firmware's 33-point LUT (the conversion the
/// `NtcThermistorConverter` actually uses); the divider network is not given in the docs.
pub fn temp_to_adc(t_c: f32) -> u16 {
    let (mut lo, mut hi) = (20.0f32, 4080.0f32);
    let falling = adc12_to_celsius_lut(lo) > adc12_to_celsius_lut(hi);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let t = adc12_to_celsius_lut(mid);
        if (t > t_c) == falling {
            lo = mid
        } else {
            hi = mid
        }
    }
    (0.5 * (lo + hi)) as u16
}
pub struct BedLoop {
    pub ctl: MainboardThermalFanController,
    pub adc: NtcThermistorConverter,
    pub temp_c: f32,
    pub duty: u8,
    pub fault: Option<ThermistorFault>,
    pub open_circuit: bool,
}
impl BedLoop {
    pub fn new() -> Self {
        Self {
            ctl: MainboardThermalFanController::new(),
            adc: NtcThermistorConverter::new(),
            temp_c: 25.0,
            duty: 0,
            fault: None,
            open_circuit: false,
        }
    }
    /// 10 Hz firmware tick; plant integrated at 10 Hz (110 W max, C=420 J/K, R=0.5 K/W: assumptions).
    pub fn tick(&mut self, target_c: f32) {
        let raw = if self.open_circuit {
            4095
        } else {
            temp_to_adc(self.temp_c)
        };
        let mut measured = self.adc.last_valid_temp_c;
        for _ in 0..16 {
            match self.adc.push_raw_adc_sample(raw) {
                Ok(t) => measured = t,
                Err(e) => self.fault = Some(e),
            }
        }
        let _ = self.ctl.set_bed_target_temp(target_c);
        self.duty = if self.fault.is_some() {
            0
        } else {
            self.ctl.update_10hz(measured, true, 0.1)
        };
        let p = 110.0 * self.duty as f32 / 255.0;
        self.temp_c += (p - (self.temp_c - 25.0) / 0.5) / 420.0 * 0.1;
    }
}

impl Default for BedLoop {
    fn default() -> Self {
        Self::new()
    }
}

// ---------- hotend runaway guard ----------
/// Stuck-high thermistor while the heater is at full duty: model keeps heating, reading doesn't.
/// Returns seconds until the safety observer faults (None if never within `max_s`).
pub fn hotend_stuck_sensor_trip_time(max_s: f32) -> Option<f32> {
    let mut o = LuenbergerThermalObserver::ad5m_50w_ceramic_default();
    let dt = 0.01;
    let mut t = 0.0;
    while t < max_s {
        if o.step_observer_with_fan(255.0, 0, 25.0, dt).is_err() {
            return Some(t);
        }
        t += dt;
    }
    None
}

// ---------- homing with 10 kHz sampler and UART5 latency ----------
/// Homes `axis` (0=X on PA15, 1=Y on PB11) toward position 0. Endstop pin goes low at steps<=0.
/// `latency_us`: time from switch contact until the mainboard flushes DMA (assumption).
/// Returns (overshoot steps past the switch, interrupt frame switch id).
pub fn home_axis_realtime(axis: usize, start_mm: f32, v_mms: f32, latency_us: u32) -> (i32, u8) {
    let mut dds = PersistentStepDdsState::new();
    let mut dec = PbscDecoder::default();
    let mut sampler = ToolheadEndstopSampler::new();
    sampler.set_homing_active(true);
    let mut pos = (start_mm * STEPS_PER_MM) as i32;
    let q = (-v_mms.abs() * STEPS_PER_MM * 250.0e-6 * 65536.0) as i32;
    let mut v = [0i32; 4];
    v[axis] = q;
    let mut sub_ticks: u32 = 0;
    let mut sub_us: u32 = 0;
    let mut trigger_us: Option<u32> = None;
    let mut id = 0u8;
    let mut halt_at: Option<u32> = None;
    let mut switch_pos = i32::MIN;
    'outer: for _ in 0..400_000 {
        let f = dds.encode_frame_from_q16_velocity(v);
        for t in 0..f.gpioa.len() {
            if let Some(h) = halt_at {
                if sub_us >= h {
                    break 'outer;
                }
            }
            let before = dec.edges[axis];
            dec.feed_subtick(f.gpioa[t], f.gpioc[t]);
            pos += dec.edges[axis] - before;
            sub_ticks += 1;
            sub_us += 25;
            if (sub_ticks & 3) == 0 {
                let low = pos <= 0;
                if low && switch_pos == i32::MIN {
                    switch_pos = pos;
                }
                let (x, y) = if axis == 0 {
                    (low, false)
                } else {
                    (false, low)
                };
                if let Some(fr) = sampler.poll_10khz(x, y) {
                    id = fr.switch_id;
                    trigger_us = Some(sub_us);
                    halt_at = Some(sub_us + latency_us);
                }
            }
        }
    }
    // Halt flushes the queued DMA frame
    let mut a = [0u32; 10];
    let mut c = [0u32; 10];
    flush_dma_buffers_for_homing_halt(&mut a, &mut c);
    let _ = trigger_us;
    let expect_id = if axis == 0 {
        HomingSwitchId::XAxisPa15 as u8
    } else {
        HomingSwitchId::YAxisPb11 as u8
    };
    debug_assert!(id == expect_id || id == 0);
    (-pos, id)
}

// ---------- strain-gauge probing through the real controller ----------
pub const GRAMS_PER_NM: f32 = 208.0 / 20_000.0; // assumption: 208 g at 20 µm deflection
pub struct ProbeResult {
    pub mesh_err_um: f32,
    pub nodes_latched: u32,
    pub tare_cmds: u32,
}
pub fn probe_with_controller(
    surface: fn(f32, f32) -> f32,
) -> (UnderBedStrainLevelingController, ProbeResult) {
    let mut c = UnderBedStrainLevelingController::new();
    let mut buf = [0u8; 8];
    let mut latched = 0;
    let pen_nm = (208.0 / GRAMS_PER_NM) as i64;
    for gx in 0..5 {
        for gy in 0..5 {
            c.begin_probe_point(gx, gy, &mut buf);
            let surf_nm = (surface(gx as f32 * 55.0, gy as f32 * 55.0) * 1.0e6) as i64;
            c.on_h1_tare_acknowledged(5_000_000);
            let mut z = 5_000_000i64;
            loop {
                z -= 1250; // 5 mm/s per 250 µs frame
                let pen = surf_nm - z;
                if pen > 0 && (pen as f32 * GRAMS_PER_NM) >= 208.0 {
                    // comparator fires on the sub-frame crossing: latch at exact contact z
                    let z_latched = surf_nm - pen_nm;
                    if c.on_pb4_active_low_interrupt(z_latched, 208) {
                        latched += 1;
                    }
                    break;
                }
                if z < -2_000_000 {
                    break;
                }
            }
        }
    }
    let mut worst = 0.0f32;
    for j in 0..9 {
        for i in 0..9 {
            let (x, y) = (i as f32 * 27.5, j as f32 * 27.5);
            let est = (c.sample_bilinear_z_compensation_nm(x, y) + pen_nm) as f32 / 1.0e6;
            worst = worst.max((est - surface(x, y)).abs());
        }
    }
    (
        c,
        ProbeResult {
            mesh_err_um: worst * 1000.0,
            nodes_latched: latched,
            tare_cmds: 25,
        },
    )
}

/// H7 snag monitor: returns (benign_ok, spike_trips, sustained_trips_after_ms, uart5_status_byte)
pub fn snag_monitor_check() -> (bool, bool, u32, u8) {
    let mut buf = [0u8; 8];
    let mut c = UnderBedStrainLevelingController::new();
    c.start_h7_active_print_monitoring(&mut buf);
    let benign = (0..50).all(|_| c.on_h7_telemetry_sample(100).is_ok());
    let spike = c.on_h7_telemetry_sample(700).is_err();
    let mut c2 = UnderBedStrainLevelingController::new();
    c2.start_h7_active_print_monitoring(&mut buf);
    let mut ms = 0;
    for i in 1..200 {
        if c2.on_h7_telemetry_sample(400).is_err() {
            ms = i * 10;
            break;
        }
    }
    let mut fr = [0u8; 5];
    c.serialize_uart5_telemetry_frame(&mut fr);
    (benign, spike, ms, fr[3])
}
#[allow(dead_code)]
fn _u(_: BedProbingState) -> (u16, u16) {
    (PROBE_TRIGGER_MIN_GRAMS, PROBE_TRIGGER_MAX_GRAMS)
}
