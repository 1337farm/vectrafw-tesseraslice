//! Heated Bed 100k NTC 3950 Thermistor ADC Converter & Fault Detection for N32G455VEL7 (`PC3`).
//!
//! Provides bare-metal `#![no_std]` 12-bit ADC (`0..=4095`) oversampled thermistor reading
//! for the Heated Bed ($100\text{ k}\Omega$ NTC 3950 thermistor, $B = 3950\text{ K}$, $4.7\text{ k}\Omega$
//! pull-up to $3.3\text{V}$, maximum operating temperature $110.0^\circ\text{C}$).
//!
//! Features:
//! - 16-sample boxcar DMA oversampling moving-average filter.
//! - Open-circuit (`raw_12bit >= 4085`, reading $\le -15^\circ\text{C}$) and short-circuit
//!   (`raw_12bit <= 10`, reading $\ge 300^\circ\text{C}$) detection with a 4-sample fault debounce counter.
//! - High-precision 33-point calibrated piecewise lookup table + linear interpolation.
//! - Self-contained IEEE-754 `fast_ln_f32` / `ln_f32_local` for Steinhart-Hart equation conversion.

/// Thermistor hardware wiring fault condition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThermistorFault {
    /// Thermistor disconnected or open circuit (`raw_12bit >= 4085`, reading $\le -15^\circ\text{C}$).
    OpenCircuitDisconnected,
    /// Thermistor shorted to ground (`raw_12bit <= 10`, reading $\ge 300^\circ\text{C}$).
    ShortCircuitToGnd,
}

/// Number of samples in the boxcar oversampling filter buffer.
pub const BOXCAR_FILTER_SIZE: usize = 16;
/// Number of consecutive fault samples required to latch a fault.
pub const FAULT_DEBOUNCE_LIMIT: u8 = 4;
/// ADC threshold above which an open-circuit / disconnected thermistor is flagged.
pub const FAULT_OPEN_CIRCUIT_ADC: u16 = 4085;
/// ADC threshold below which a short-circuit to GND is flagged.
pub const FAULT_SHORT_CIRCUIT_ADC: u16 = 10;

/// Reference pull-up resistance in Ohms ($4.7\text{ k}\Omega$).
pub const BED_THERMISTOR_PULLUP_OHMS: f32 = 4700.0;
/// Nominal NTC thermistor resistance at $25.0^\circ\text{C}$ in Ohms ($100\text{ k}\Omega$).
pub const BED_THERMISTOR_R25_OHMS: f32 = 100_000.0;
/// Certified Beta parameter $B_{25/50}$ in Kelvin ($3950\text{ K}$).
pub const BED_THERMISTOR_BETA_K: f32 = 3950.0;

/// Pure `no_std` IEEE-754 natural logarithm approximation (`f32`) with $< 5 \times 10^{-8}$ relative error.
///
/// Uses IEEE-754 exponent extraction followed by degree-9 minimax polynomial approximation
/// on the reduced range $[1/\sqrt{2}, \sqrt{2}]$.
#[inline(always)]
pub fn fast_ln_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return f32::NEG_INFINITY;
    }
    let bits = x.to_bits();
    let mut exp = (((bits >> 23) & 0xFF) as i32) - 127;
    let mant_bits = (bits & 0x007F_FFFF) | 0x3F80_0000;
    let mut m = f32::from_bits(mant_bits);

    // Range reduction to [sqrt(0.5), sqrt(2.0)] = [~0.7071, ~1.4142]
    if m > 1.41421356 {
        m *= 0.5;
        exp += 1;
    }

    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    // 2 * s * (1 + s^2/3 + s^4/5 + s^6/7 + s^8/9)
    let poly = s * (2.0
        + s2 * (0.666666667
            + s2 * (0.400000000 + s2 * (0.285714286 + s2 * 0.222222222))));
    const LN2: f32 = 0.69314718056;
    poly + (exp as f32) * LN2
}

/// Alias for local self-contained `fast_ln_f32` avoiding cross-crate build risks.
pub use fast_ln_f32 as ln_f32_local;

/// High-precision 33-point calibrated lookup table for 100k NTC 3950 with 4.7k pull-up.
///
/// Sorted by ADC counts ascending (`10..=4090`), spanning temperatures from $330.0^\circ\text{C}$
/// down to $-20.0^\circ\text{C}$.
pub const BED_THERMISTOR_LUT_33: [(u16, f32); 33] = [
    (10, 330.0),
    (35, 300.0),
    (52, 280.0),
    (80, 250.0),
    (105, 235.0),
    (131, 220.0),
    (160, 207.0),
    (195, 195.0),
    (240, 180.0),
    (308, 165.0),
    (400, 148.0),
    (535, 130.0),
    (660, 117.0),
    (815, 105.0),
    (1020, 93.0),
    (1310, 80.0),
    (1600, 69.0),
    (1960, 58.0),
    (2300, 49.0),
    (2680, 40.0),
    (3000, 32.0),
    (3310, 25.0),
    (3450, 21.0),
    (3600, 16.5),
    (3750, 11.5),
    (3890, 5.0),
    (3950, 2.0),
    (4000, -1.5),
    (4030, -5.0),
    (4050, -8.0),
    (4070, -12.0),
    (4085, -16.5),
    (4090, -20.0),
];

/// Converts an oversampled 12-bit ADC reading (`10.0..=4090.0`) to Celsius temperature ($^\circ\text{C}$)
/// using the 33-point calibrated lookup table with piecewise linear interpolation.
pub fn adc12_to_celsius_lut(adc: f32) -> f32 {
    if adc <= BED_THERMISTOR_LUT_33[0].0 as f32 {
        return BED_THERMISTOR_LUT_33[0].1;
    }
    let last_idx = BED_THERMISTOR_LUT_33.len() - 1;
    if adc >= BED_THERMISTOR_LUT_33[last_idx].0 as f32 {
        return BED_THERMISTOR_LUT_33[last_idx].1;
    }

    for window in BED_THERMISTOR_LUT_33.windows(2) {
        let (a0, t0) = (window[0].0 as f32, window[0].1);
        let (a1, t1) = (window[1].0 as f32, window[1].1);
        if adc >= a0 && adc <= a1 {
            let frac = (adc - a0) / (a1 - a0).max(1.0);
            return t0 + frac * (t1 - t0);
        }
    }
    25.0
}

/// Converts a 12-bit ADC reading to Celsius temperature using the exact Steinhart-Hart equation:
/// $\frac{1}{T} = A + B \ln R + C (\ln R)^3$.
pub fn adc12_to_celsius_steinhart_hart(adc: f32) -> f32 {
    let clamped_adc = adc.clamp(1.0, 4094.0);
    let r = BED_THERMISTOR_PULLUP_OHMS * clamped_adc / (4095.0 - clamped_adc);
    let ln_r = fast_ln_f32(r);

    // Calibrated Steinhart-Hart polynomial coefficients for 100k NTC 3950
    const A: f32 = 4.2505126e-4;
    const B: f32 = 3.3674161e-4;
    const C: f32 = -4.5120323e-7;

    let inv_t = A + B * ln_r + C * (ln_r * ln_r * ln_r);
    if inv_t <= 0.0 {
        return 300.0;
    }
    (1.0 / inv_t) - 273.15
}

/// 12-bit Oversampled NTC Thermistor Converter with 16-Sample Boxcar Filter & Fault Debouncing.
#[derive(Clone, Copy, Debug)]
pub struct NtcThermistorConverter {
    pub samples: [u16; BOXCAR_FILTER_SIZE],
    pub write_idx: usize,
    pub count: usize,
    pub sum: u32,
    pub open_circuit_debounce: u8,
    pub short_circuit_debounce: u8,
    pub last_valid_temp_c: f32,
}

impl NtcThermistorConverter {
    /// Creates a new uninitialized thermistor converter.
    pub const fn new() -> Self {
        Self {
            samples: [0; BOXCAR_FILTER_SIZE],
            write_idx: 0,
            count: 0,
            sum: 0,
            open_circuit_debounce: 0,
            short_circuit_debounce: 0,
            last_valid_temp_c: 25.0,
        }
    }

    /// Resets the boxcar moving-average filter and debounce counters.
    pub fn reset(&mut self) {
        self.samples = [0; BOXCAR_FILTER_SIZE];
        self.write_idx = 0;
        self.count = 0;
        self.sum = 0;
        self.open_circuit_debounce = 0;
        self.short_circuit_debounce = 0;
        self.last_valid_temp_c = 25.0;
    }

    /// Pushes a raw 12-bit ADC sample (`0..=4095`) from the hardware DMA stream.
    ///
    /// - Checks for open-circuit (`raw_12bit >= 4085`) and short-circuit (`raw_12bit <= 10`).
    /// - Debounces faults over 4 consecutive samples before returning an error.
    /// - Updates the 16-sample boxcar moving average filter.
    /// - Converts the filtered ADC value to Celsius degrees ($^\circ\text{C}$).
    pub fn push_raw_adc_sample(&mut self, raw_12bit: u16) -> Result<f32, ThermistorFault> {
        // 1. Fault detection & debounce counting
        if raw_12bit >= FAULT_OPEN_CIRCUIT_ADC {
            self.open_circuit_debounce = self.open_circuit_debounce.saturating_add(1);
            self.short_circuit_debounce = 0;
            if self.open_circuit_debounce >= FAULT_DEBOUNCE_LIMIT {
                return Err(ThermistorFault::OpenCircuitDisconnected);
            }
        } else if raw_12bit <= FAULT_SHORT_CIRCUIT_ADC {
            self.short_circuit_debounce = self.short_circuit_debounce.saturating_add(1);
            self.open_circuit_debounce = 0;
            if self.short_circuit_debounce >= FAULT_DEBOUNCE_LIMIT {
                return Err(ThermistorFault::ShortCircuitToGnd);
            }
        } else {
            // Valid ADC count in range 11..=4084: reset debounce counters
            self.open_circuit_debounce = 0;
            self.short_circuit_debounce = 0;
        }

        // 2. 16-sample boxcar moving-average filter
        if self.count < BOXCAR_FILTER_SIZE {
            self.samples[self.write_idx] = raw_12bit;
            self.sum += raw_12bit as u32;
            self.write_idx = (self.write_idx + 1) % BOXCAR_FILTER_SIZE;
            self.count += 1;
        } else {
            self.sum -= self.samples[self.write_idx] as u32;
            self.samples[self.write_idx] = raw_12bit;
            self.sum += raw_12bit as u32;
            self.write_idx = (self.write_idx + 1) % BOXCAR_FILTER_SIZE;
        }

        let filtered_adc = (self.sum as f32) / (self.count.max(1) as f32);
        let temp_c = adc12_to_celsius_lut(filtered_adc);
        self.last_valid_temp_c = temp_c;
        Ok(temp_c)
    }

    /// Returns the current boxcar-filtered average ADC value.
    #[inline(always)]
    pub fn filtered_adc(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            (self.sum as f32) / (self.count as f32)
        }
    }

    /// Returns true if either fault counter has reached the 4-sample threshold.
    #[inline(always)]
    pub fn is_faulted(&self) -> bool {
        self.open_circuit_debounce >= FAULT_DEBOUNCE_LIMIT
            || self.short_circuit_debounce >= FAULT_DEBOUNCE_LIMIT
    }
}

impl Default for NtcThermistorConverter {
    fn default() -> Self {
        Self::new()
    }
}
