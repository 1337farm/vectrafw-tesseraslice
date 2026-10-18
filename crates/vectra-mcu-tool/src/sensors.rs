//! Toolhead Breakout Module Sensor Suite & Fan Health Diagnostics.
//!
//! Audited Sensor Mapping:
//! - Hotend Thermistor: $100\text{ k}\Omega$ NTC ($B = 4267\text{ K}$, rated up to $300.0^\circ\text{C}$) on `PA4`/`PA0`
//!   12-bit ADC with $4.7\text{ k}\Omega$ pull-up to $3.3\text{V}$, 16-sample boxcar DMA oversampling,
//!   and 4-sample open/short fault debouncing.
//! - Heatsink Cooling Fan (`PB4`): 24V DC fan with RPM tachometer feedback and current-sense shunt.
//! - Part Cooling Centrifugal Blower (`PB5`): 24V PWM high-RPM blower with tachometer and current-sense shunt.

/// Hardware fault condition for the hotend thermistor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotendThermistorFault {
    /// Thermistor disconnected or open circuit (`raw_12bit >= 4085`, reading $\le -15^\circ\text{C}$).
    OpenCircuitDisconnected,
    /// Thermistor shorted to ground (`raw_12bit <= 10`, reading $\ge 300^\circ\text{C}$).
    ShortCircuitToGnd,
}

/// Fault conditions for toolhead cooling fans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanFault {
    /// Commanded ON but measured RPM is below stall threshold or zero (rotor locked or tach disconnected).
    StalledOrDisconnected,
    /// Current draw exceeds certified hardware ceiling (overload or electrical short).
    OvercurrentShortCircuit,
    /// Commanded ON but current draw is below minimum threshold (open-circuit / disconnected plug).
    UndercurrentOpenCircuit,
}

/// Boxcar moving-average buffer capacity for hotend oversampling.
pub const HOTEND_BOXCAR_SIZE: usize = 16;
/// Number of consecutive fault samples required to latch a thermistor fault.
pub const HOTEND_FAULT_DEBOUNCE_LIMIT: u8 = 4;
/// ADC threshold above which an open circuit is flagged.
pub const HOTEND_OPEN_CIRCUIT_ADC: u16 = 4085;
/// ADC threshold below which a short circuit to GND is flagged.
pub const HOTEND_SHORT_CIRCUIT_ADC: u16 = 10;

/// Reference pull-up resistor in Ohms ($4.7\text{ k}\Omega$).
pub const HOTEND_PULLUP_OHMS: f32 = 4700.0;
/// Nominal thermistor resistance at $25.0^\circ\text{C}$ ($100\text{ k}\Omega$).
pub const HOTEND_R25_OHMS: f32 = 100_000.0;
/// Certified Beta parameter $B_{25/85}$ for high-temp hotend NTC ($4267\text{ K}$).
pub const HOTEND_BETA_K: f32 = 4267.0;
/// Reference temperature $T_0$ in Kelvin ($25^\circ\text{C} = 298.15\text{ K}$).
pub const T0_KELVIN: f32 = 298.15;
/// Absolute zero offset in Celsius ($273.15$).
pub const CELSIUS_OFFSET: f32 = 273.15;

/// Pure `no_std` IEEE-754 natural logarithm approximation (`f32`).
#[inline(always)]
pub fn fast_ln_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return f32::NEG_INFINITY;
    }
    let bits = x.to_bits();
    let mut exp = (((bits >> 23) & 0xFF) as i32) - 127;
    let mant_bits = (bits & 0x007F_FFFF) | 0x3F80_0000;
    let mut m = f32::from_bits(mant_bits);

    if m > 1.41421356 {
        m *= 0.5;
        exp += 1;
    }

    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    let poly = s * (2.0
        + s2 * (0.666666667
            + s2 * (0.400000000 + s2 * (0.285714286 + s2 * 0.222222222))));
    const LN2: f32 = 0.69314718056;
    poly + (exp as f32) * LN2
}

/// Converts a 12-bit ADC reading (`1..=4094`) to Celsius degrees ($^\circ\text{C}$)
/// using the Beta equation with $B = 4267\text{ K}$ and $4.7\text{ k}\Omega$ pull-up.
pub fn hotend_adc12_to_celsius_b4267(adc: f32) -> f32 {
    let clamped_adc = adc.clamp(1.0, 4094.0);
    let r_thermistor = HOTEND_PULLUP_OHMS * clamped_adc / (4095.0 - clamped_adc);
    let ratio = r_thermistor / HOTEND_R25_OHMS;
    let ln_ratio = fast_ln_f32(ratio);

    let inv_t = (1.0 / T0_KELVIN) + (1.0 / HOTEND_BETA_K) * ln_ratio;
    if inv_t <= 0.0 {
        return 300.0;
    }
    (1.0 / inv_t) - CELSIUS_OFFSET
}

/// Health and telemetry monitor for a single cooling fan channel (`PB4` or `PB5`).
#[derive(Clone, Copy, Debug)]
pub struct FanHealthMonitor {
    pub commanded_pwm: u8,
    pub measured_rpm: u16,
    pub measured_current_ma: u16,
    pub min_operational_rpm: u16,
    pub min_operating_current_ma: u16,
    pub max_operating_current_ma: u16,
    pub stall_debounce: u8,
    pub overcurrent_debounce: u8,
    pub undercurrent_debounce: u8,
    pub active_fault: Option<FanFault>,
}

impl FanHealthMonitor {
    /// Creates a fan monitor with specified operational boundaries.
    pub const fn new(
        min_operational_rpm: u16,
        min_operating_current_ma: u16,
        max_operating_current_ma: u16,
    ) -> Self {
        Self {
            commanded_pwm: 0,
            measured_rpm: 0,
            measured_current_ma: 0,
            min_operational_rpm,
            min_operating_current_ma,
            max_operating_current_ma,
            stall_debounce: 0,
            overcurrent_debounce: 0,
            undercurrent_debounce: 0,
            active_fault: None,
        }
    }

    /// Evaluates RPM and current-sense health against commanded PWM.
    ///
    /// Requires 3 consecutive samples out of tolerance before latching a fault.
    pub fn update_health(
        &mut self,
        commanded_pwm: u8,
        rpm: u16,
        current_ma: u16,
    ) -> Result<(), FanFault> {
        self.commanded_pwm = commanded_pwm;
        self.measured_rpm = rpm;
        self.measured_current_ma = current_ma;

        // If fan is commanded OFF, reset debouncers and clear fault
        if commanded_pwm < 32 {
            self.stall_debounce = 0;
            self.overcurrent_debounce = 0;
            self.undercurrent_debounce = 0;
            self.active_fault = None;
            return Ok(());
        }

        // 1. Overcurrent check (electrical short or stalled rotor drawing excessive current)
        if current_ma > self.max_operating_current_ma {
            self.overcurrent_debounce = self.overcurrent_debounce.saturating_add(1);
            if self.overcurrent_debounce >= 3 {
                let fault = FanFault::OvercurrentShortCircuit;
                self.active_fault = Some(fault);
                return Err(fault);
            }
        } else {
            self.overcurrent_debounce = 0;
        }

        // 2. Undercurrent check (fan wire broken / disconnected plug)
        if current_ma < self.min_operating_current_ma {
            self.undercurrent_debounce = self.undercurrent_debounce.saturating_add(1);
            if self.undercurrent_debounce >= 3 {
                let fault = FanFault::UndercurrentOpenCircuit;
                self.active_fault = Some(fault);
                return Err(fault);
            }
        } else {
            self.undercurrent_debounce = 0;
        }

        // 3. Stalled rotor check (commanded running at >= 25% PWM but RPM < min)
        if commanded_pwm >= 64 && rpm < self.min_operational_rpm {
            self.stall_debounce = self.stall_debounce.saturating_add(1);
            if self.stall_debounce >= 3 {
                let fault = FanFault::StalledOrDisconnected;
                self.active_fault = Some(fault);
                return Err(fault);
            }
        } else {
            self.stall_debounce = 0;
        }

        self.active_fault = None;
        Ok(())
    }

    /// Returns true if the fan is operating normally without faults.
    #[inline(always)]
    pub fn is_healthy(&self) -> bool {
        self.active_fault.is_none()
    }
}

/// Comprehensive Toolhead Sensor & Diagnostics Suite.
#[derive(Clone, Copy, Debug)]
pub struct ToolheadSensorSuite {
    // Hotend thermistor state
    pub thermistor_samples: [u16; HOTEND_BOXCAR_SIZE],
    pub thermistor_write_idx: usize,
    pub thermistor_count: usize,
    pub thermistor_sum: u32,
    pub open_circuit_debounce: u8,
    pub short_circuit_debounce: u8,
    pub hotend_temperature_c: f32,
    pub hotend_fault: Option<HotendThermistorFault>,

    // Cooling fan monitors
    pub heatsink_fan_pb4: FanHealthMonitor,
    pub part_blower_pb5: FanHealthMonitor,
}

impl ToolheadSensorSuite {
    /// Creates a new sensor suite with default factory thresholds.
    pub const fn new() -> Self {
        Self {
            thermistor_samples: [0; HOTEND_BOXCAR_SIZE],
            thermistor_write_idx: 0,
            thermistor_count: 0,
            thermistor_sum: 0,
            open_circuit_debounce: 0,
            short_circuit_debounce: 0,
            hotend_temperature_c: 25.0,
            hotend_fault: None,
            // Heatsink Fan PB4: rated >= 2500 RPM, 30 mA to 180 mA
            heatsink_fan_pb4: FanHealthMonitor::new(2500, 30, 220),
            // Part Blower PB5: rated >= 2000 RPM, 40 mA to 350 mA
            part_blower_pb5: FanHealthMonitor::new(2000, 40, 400),
        }
    }

    /// Pushes a raw 12-bit ADC reading from the hotend thermistor channel.
    ///
    /// Updates the 16-sample boxcar filter, performs 4-sample fault debouncing,
    /// and converts valid counts to degrees Celsius ($^\circ\text{C}$).
    pub fn push_hotend_adc_sample(
        &mut self,
        raw_12bit: u16,
    ) -> Result<f32, HotendThermistorFault> {
        // 1. Open/short fault debouncer
        if raw_12bit >= HOTEND_OPEN_CIRCUIT_ADC {
            self.open_circuit_debounce = self.open_circuit_debounce.saturating_add(1);
            self.short_circuit_debounce = 0;
            if self.open_circuit_debounce >= HOTEND_FAULT_DEBOUNCE_LIMIT {
                let fault = HotendThermistorFault::OpenCircuitDisconnected;
                self.hotend_fault = Some(fault);
                return Err(fault);
            }
        } else if raw_12bit <= HOTEND_SHORT_CIRCUIT_ADC {
            self.short_circuit_debounce = self.short_circuit_debounce.saturating_add(1);
            self.open_circuit_debounce = 0;
            if self.short_circuit_debounce >= HOTEND_FAULT_DEBOUNCE_LIMIT {
                let fault = HotendThermistorFault::ShortCircuitToGnd;
                self.hotend_fault = Some(fault);
                return Err(fault);
            }
        } else {
            self.open_circuit_debounce = 0;
            self.short_circuit_debounce = 0;
            self.hotend_fault = None;
        }

        // 2. 16-sample boxcar filter
        if self.thermistor_count < HOTEND_BOXCAR_SIZE {
            self.thermistor_samples[self.thermistor_write_idx] = raw_12bit;
            self.thermistor_sum += raw_12bit as u32;
            self.thermistor_write_idx = (self.thermistor_write_idx + 1) % HOTEND_BOXCAR_SIZE;
            self.thermistor_count += 1;
        } else {
            self.thermistor_sum -= self.thermistor_samples[self.thermistor_write_idx] as u32;
            self.thermistor_samples[self.thermistor_write_idx] = raw_12bit;
            self.thermistor_sum += raw_12bit as u32;
            self.thermistor_write_idx = (self.thermistor_write_idx + 1) % HOTEND_BOXCAR_SIZE;
        }

        let filtered_adc = (self.thermistor_sum as f32) / (self.thermistor_count.max(1) as f32);
        let temp_c = hotend_adc12_to_celsius_b4267(filtered_adc);
        self.hotend_temperature_c = temp_c;
        Ok(temp_c)
    }

    /// Updates health status for the `PB4` heatsink cooling fan.
    pub fn update_heatsink_fan(
        &mut self,
        commanded_on: bool,
        rpm: u16,
        current_ma: u16,
    ) -> Result<(), FanFault> {
        let pwm = if commanded_on { 255 } else { 0 };
        self.heatsink_fan_pb4.update_health(pwm, rpm, current_ma)
    }

    /// Updates health status for the `PB5` part cooling blower.
    pub fn update_part_blower(
        &mut self,
        commanded_pwm: u8,
        rpm: u16,
        current_ma: u16,
    ) -> Result<(), FanFault> {
        self.part_blower_pb5.update_health(commanded_pwm, rpm, current_ma)
    }

    /// Returns true if all toolhead sensors and fans are operating normally.
    #[inline(always)]
    pub fn is_healthy(&self) -> bool {
        self.hotend_fault.is_none()
            && self.heatsink_fan_pb4.is_healthy()
            && self.part_blower_pb5.is_healthy()
    }
}

impl Default for ToolheadSensorSuite {
    fn default() -> Self {
        Self::new()
    }
}
