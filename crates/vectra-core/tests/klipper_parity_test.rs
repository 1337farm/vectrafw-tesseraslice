//! Pragmatic Automated Parity Verification Test:
//! Compares the authoritative Flashforge Adventurer 5M community Klipper configuration
//! (`printer.base.cfg` from xblax/flashforge_ad5m_klipper_mod) against the audited hardware
//! definitions in `vectra_core::hardware_map`.

use std::collections::BTreeMap;
use vectra_core::hardware_map::{n32g455_mainboard, t113_s3, tmc2209_profiles, toolhead_eboard};

const KLIPPER_BASE_CFG: &str = include_str!("fixtures/ad5m_klipper_base.cfg");

/// Parsed representation of a hardware pin reference from Klipper format.
#[derive(Debug, PartialEq, Eq)]
struct ParsedPin {
    pub is_toolhead: bool,
    pub is_inverted: bool,
    pub port: char,
    pub pin_index: u8,
}

impl ParsedPin {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        let (is_inverted, rem) = if let Some(stripped) = trimmed.strip_prefix('!') {
            (true, stripped)
        } else {
            (false, trimmed)
        };

        let (is_toolhead, pin_part) = if let Some(stripped) = rem.strip_prefix("eboard:") {
            (true, stripped.trim())
        } else {
            (false, rem.trim())
        };

        let port = pin_part
            .chars()
            .nth(1)
            .expect("Expected port character after 'P'");
        let index_str: String = pin_part.chars().skip(2).collect();
        let pin_index: u8 = index_str
            .parse()
            .unwrap_or_else(|_| panic!("Failed to parse pin index from '{pin_part}'"));

        ParsedPin {
            is_toolhead,
            is_inverted,
            port,
            pin_index,
        }
    }
}

/// Lightweight parser for Klipper INI-style configuration blocks.
fn parse_klipper_cfg(content: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut sections = BTreeMap::new();
    let mut current_section = String::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            current_section = trimmed[1..trimmed.len() - 1].trim().to_string();
            sections
                .entry(current_section.clone())
                .or_insert_with(BTreeMap::new);
            continue;
        }

        if let Some((key, val)) = trimmed.split_once(':') {
            let key = key.trim().to_string();
            let val = val.trim().to_string();
            if !current_section.is_empty() {
                sections
                    .entry(current_section.clone())
                    .or_default()
                    .insert(key, val);
            }
        }
    }

    sections
}

#[test]
fn test_klipper_parity_host_mcu_serial_ports_and_bauds() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);

    // 1. Toolhead MCU serial bridge
    let mcu_eboard = cfg.get("mcu eboard").expect("Missing [mcu eboard] section");
    assert_eq!(mcu_eboard.get("serial").unwrap(), "/dev/ttyS1");
    assert_eq!(
        mcu_eboard.get("baud").unwrap().parse::<u32>().unwrap(),
        t113_s3::UART_TARGET_BAUD
    );

    // 2. Mainboard MCU serial bridge
    let mcu_main = cfg.get("mcu").expect("Missing [mcu] section");
    assert_eq!(mcu_main.get("serial").unwrap(), "/dev/ttyS5");
    assert_eq!(
        mcu_main.get("baud").unwrap().parse::<u32>().unwrap(),
        t113_s3::UART_TARGET_BAUD
    );
}

#[test]
fn test_klipper_parity_stepper_x_pins_and_tmc2209() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);
    let st_x = cfg.get("stepper_x").expect("Missing [stepper_x]");

    let step = ParsedPin::parse(st_x.get("step_pin").unwrap());
    assert!(!step.is_toolhead);
    assert_eq!(step.port, 'C');
    assert_eq!(step.pin_index, n32g455_mainboard::X_STEP_PIN);

    let dir = ParsedPin::parse(st_x.get("dir_pin").unwrap());
    assert!(!dir.is_toolhead);
    assert_eq!(dir.port, 'C');
    assert_eq!(dir.pin_index, n32g455_mainboard::X_DIR_PIN);

    let en = ParsedPin::parse(st_x.get("enable_pin").unwrap());
    assert!(en.is_inverted);
    assert_eq!(en.port, 'A');
    assert_eq!(en.pin_index, n32g455_mainboard::X_EN_PIN_ACTIVE_LOW);

    let endstop = ParsedPin::parse(st_x.get("endstop_pin").unwrap());
    assert!(endstop.is_toolhead);
    assert!(endstop.is_inverted);
    assert_eq!(endstop.port, 'A');
    assert_eq!(
        endstop.pin_index,
        toolhead_eboard::X_ENDSTOP_PIN_PA15_ACTIVE_LOW
    );

    let tmc = cfg
        .get("tmc2209 stepper_x")
        .expect("Missing [tmc2209 stepper_x]");
    let uart = ParsedPin::parse(tmc.get("uart_pin").unwrap());
    assert_eq!(uart.port, 'C');
    assert_eq!(uart.pin_index, n32g455_mainboard::X_UART_PIN);
    assert_eq!(
        tmc.get("run_current").unwrap().parse::<f32>().unwrap(),
        0.90
    );
    assert_eq!(
        tmc.get("sense_resistor").unwrap().parse::<f32>().unwrap(),
        tmc2209_profiles::R_SENSE_OHM
    );
}

#[test]
fn test_klipper_parity_stepper_y_pins_and_tmc2209() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);
    let st_y = cfg.get("stepper_y").expect("Missing [stepper_y]");

    let step = ParsedPin::parse(st_y.get("step_pin").unwrap());
    assert!(!step.is_toolhead);
    assert_eq!(step.port, 'A');
    assert_eq!(step.pin_index, n32g455_mainboard::Y_STEP_PIN);

    let dir = ParsedPin::parse(st_y.get("dir_pin").unwrap());
    assert!(!dir.is_toolhead);
    assert_eq!(dir.port, 'A');
    assert_eq!(dir.pin_index, n32g455_mainboard::Y_DIR_PIN);

    let en = ParsedPin::parse(st_y.get("enable_pin").unwrap());
    assert!(en.is_inverted);
    assert_eq!(en.port, 'A');
    assert_eq!(en.pin_index, n32g455_mainboard::Y_EN_PIN_ACTIVE_LOW);

    let endstop = ParsedPin::parse(st_y.get("endstop_pin").unwrap());
    assert!(endstop.is_toolhead);
    assert!(endstop.is_inverted);
    assert_eq!(endstop.port, 'B');
    assert_eq!(
        endstop.pin_index,
        toolhead_eboard::Y_ENDSTOP_PIN_PB11_ACTIVE_LOW
    );

    let tmc = cfg
        .get("tmc2209 stepper_y")
        .expect("Missing [tmc2209 stepper_y]");
    let uart = ParsedPin::parse(tmc.get("uart_pin").unwrap());
    assert_eq!(uart.port, 'A');
    assert_eq!(uart.pin_index, n32g455_mainboard::Y_UART_PIN);
    assert_eq!(
        tmc.get("run_current").unwrap().parse::<f32>().unwrap(),
        0.90
    );
    assert_eq!(
        tmc.get("sense_resistor").unwrap().parse::<f32>().unwrap(),
        tmc2209_profiles::R_SENSE_OHM
    );
}

#[test]
fn test_klipper_parity_stepper_z_pins_and_tmc2209() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);
    let st_z = cfg.get("stepper_z").expect("Missing [stepper_z]");

    let step = ParsedPin::parse(st_z.get("step_pin").unwrap());
    assert!(!step.is_toolhead);
    assert_eq!(step.port, 'C');
    assert_eq!(step.pin_index, n32g455_mainboard::Z_STEP_PIN);

    let dir = ParsedPin::parse(st_z.get("dir_pin").unwrap());
    assert!(!dir.is_toolhead);
    assert_eq!(dir.port, 'A');
    assert_eq!(dir.pin_index, n32g455_mainboard::Z_DIR_PIN);

    let en = ParsedPin::parse(st_z.get("enable_pin").unwrap());
    assert!(en.is_inverted);
    assert_eq!(en.port, 'B');
    assert_eq!(en.pin_index, n32g455_mainboard::Z_EN_PIN_ACTIVE_LOW);

    let endstop = ParsedPin::parse(st_z.get("endstop_pin").unwrap());
    assert!(!endstop.is_toolhead);
    assert_eq!(endstop.port, 'B');
    assert_eq!(endstop.pin_index, n32g455_mainboard::Z_ENDSTOP_PIN_PB15);

    let tmc = cfg
        .get("tmc2209 stepper_z")
        .expect("Missing [tmc2209 stepper_z]");
    let uart = ParsedPin::parse(tmc.get("uart_pin").unwrap());
    assert_eq!(uart.port, 'C');
    assert_eq!(uart.pin_index, n32g455_mainboard::Z_UART_PIN);
    assert_eq!(
        tmc.get("run_current").unwrap().parse::<f32>().unwrap(),
        0.60
    );
    assert_eq!(
        tmc.get("sense_resistor").unwrap().parse::<f32>().unwrap(),
        tmc2209_profiles::R_SENSE_OHM
    );
}

#[test]
fn test_klipper_parity_extruder_pins_and_tmc2209() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);
    let ext = cfg.get("extruder").expect("Missing [extruder]");

    let step = ParsedPin::parse(ext.get("step_pin").unwrap());
    assert!(step.is_toolhead);
    assert_eq!(step.port, 'B');
    assert_eq!(step.pin_index, toolhead_eboard::E_STEP_PIN_PB14);

    let dir = ParsedPin::parse(ext.get("dir_pin").unwrap());
    assert!(dir.is_toolhead);
    assert!(dir.is_inverted);
    assert_eq!(dir.port, 'B');
    assert_eq!(dir.pin_index, toolhead_eboard::E_DIR_PIN_PB15_INVERTED);

    let en = ParsedPin::parse(ext.get("enable_pin").unwrap());
    assert!(en.is_toolhead);
    assert!(en.is_inverted);
    assert_eq!(en.port, 'B');
    assert_eq!(en.pin_index, toolhead_eboard::E_EN_PIN_PB12_ACTIVE_LOW);

    let heater = ParsedPin::parse(ext.get("heater_pin").unwrap());
    assert!(heater.is_toolhead);
    assert_eq!(heater.port, 'A');
    assert_eq!(heater.pin_index, toolhead_eboard::HOTEND_PWM_PIN_PA8);

    let sensor = ParsedPin::parse(ext.get("sensor_pin").unwrap());
    assert!(sensor.is_toolhead);
    assert_eq!(sensor.port, 'A');
    assert_eq!(
        sensor.pin_index,
        toolhead_eboard::HOTEND_THERMISTOR_ADC_PIN_PA0
    );

    // Hotend power gate
    let gate = cfg
        .get("output_pin extruder_heater")
        .expect("Missing [output_pin extruder_heater]");
    let gate_pin = ParsedPin::parse(gate.get("pin").unwrap());
    assert!(gate_pin.is_toolhead);
    assert_eq!(gate_pin.port, 'B');
    assert_eq!(
        gate_pin.pin_index,
        toolhead_eboard::HOTEND_POWER_GATE_PIN_PB7
    );

    // TMC2209 Extruder
    let tmc = cfg
        .get("tmc2209 extruder")
        .expect("Missing [tmc2209 extruder]");
    let uart = ParsedPin::parse(tmc.get("uart_pin").unwrap());
    assert!(uart.is_toolhead);
    assert_eq!(uart.port, 'B');
    assert_eq!(uart.pin_index, toolhead_eboard::E_UART_PIN_PB10);
    assert_eq!(
        tmc.get("run_current").unwrap().parse::<f32>().unwrap(),
        0.80
    );
    assert_eq!(
        tmc.get("sense_resistor").unwrap().parse::<f32>().unwrap(),
        tmc2209_profiles::R_SENSE_OHM
    );
}

#[test]
fn test_klipper_parity_heated_bed_and_under_bed_probe() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);
    let bed = cfg.get("heater_bed").expect("Missing [heater_bed]");

    let heater = ParsedPin::parse(bed.get("heater_pin").unwrap());
    assert!(!heater.is_toolhead);
    assert_eq!(heater.port, 'B');
    assert_eq!(heater.pin_index, n32g455_mainboard::BED_HEATER_PWM_PIN_PB9);

    let sensor = ParsedPin::parse(bed.get("sensor_pin").unwrap());
    assert!(!sensor.is_toolhead);
    assert_eq!(sensor.port, 'C');
    assert_eq!(
        sensor.pin_index,
        n32g455_mainboard::BED_THERMISTOR_ADC_PIN_PC3
    );
    assert_eq!(
        bed.get("pullup_resistor").unwrap().parse::<u32>().unwrap(),
        4700
    );

    let probe = cfg.get("probe").expect("Missing [probe]");
    let probe_pin = ParsedPin::parse(probe.get("pin").unwrap());
    assert!(!probe_pin.is_toolhead);
    assert!(probe_pin.is_inverted);
    assert_eq!(probe_pin.port, 'B');
    assert_eq!(
        probe_pin.pin_index,
        n32g455_mainboard::PROBE_TRIGGER_PIN_PB4_ACTIVE_LOW
    );
}

#[test]
fn test_klipper_parity_cooling_fans_led_and_runout_sensor() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);

    // Heatbreak fan on toolhead carriage
    let hotend_fan = cfg
        .get("heater_fan hotend_fan")
        .expect("Missing [heater_fan hotend_fan]");
    let hf_pin = ParsedPin::parse(hotend_fan.get("pin").unwrap());
    assert!(hf_pin.is_toolhead);
    assert_eq!(hf_pin.port, 'B');
    assert_eq!(hf_pin.pin_index, toolhead_eboard::HEATBREAK_FAN_PIN_PB4);
    assert_eq!(
        hotend_fan
            .get("heater_temp")
            .unwrap()
            .parse::<f32>()
            .unwrap(),
        toolhead_eboard::HEATBREAK_FAN_AUTO_TEMP_C
    );

    // Part cooling fan on toolhead carriage
    let part_fan = cfg.get("fan").expect("Missing [fan]");
    let pf_pin = ParsedPin::parse(part_fan.get("pin").unwrap());
    assert!(pf_pin.is_toolhead);
    assert_eq!(pf_pin.port, 'B');
    assert_eq!(
        pf_pin.pin_index,
        toolhead_eboard::PART_COOLING_BLOWER_PIN_PB5
    );

    // Stepper driver heatsink fan on mainboard
    let driver_fan = cfg
        .get("controller_fan stepper_driver_fan")
        .expect("Missing [controller_fan stepper_driver_fan]");
    let df_pin = ParsedPin::parse(driver_fan.get("pin").unwrap());
    assert!(!df_pin.is_toolhead);
    assert_eq!(df_pin.port, 'B');
    assert_eq!(
        df_pin.pin_index,
        n32g455_mainboard::STEPPER_DRIVER_FAN_PIN_PB7
    );

    // Chassis aux fans
    let int_fan = cfg
        .get("fan_generic internal_fan")
        .expect("Missing internal_fan");
    let int_pin = ParsedPin::parse(int_fan.get("pin").unwrap());
    assert_eq!(int_pin.port, 'B');
    assert_eq!(
        int_pin.pin_index,
        n32g455_mainboard::CHASSIS_AUX_FAN_1_PIN_PB6
    );

    let ext_fan = cfg
        .get("fan_generic external_fan")
        .expect("Missing external_fan");
    let ext_pin = ParsedPin::parse(ext_fan.get("pin").unwrap());
    assert_eq!(ext_pin.port, 'B');
    assert_eq!(
        ext_pin.pin_index,
        n32g455_mainboard::CHASSIS_AUX_FAN_2_PIN_PB8
    );

    // Filament runout sensor
    let runout = cfg
        .get("filament_switch_sensor runout_sensor")
        .expect("Missing runout_sensor");
    let runout_pin = ParsedPin::parse(runout.get("switch_pin").unwrap());
    assert!(!runout_pin.is_toolhead);
    assert!(runout_pin.is_inverted);
    assert_eq!(runout_pin.port, 'B');
    assert_eq!(
        runout_pin.pin_index,
        n32g455_mainboard::FILAMENT_RUNOUT_PIN_PB14_ACTIVE_LOW
    );

    // Chamber LED
    let led = cfg.get("led chamber_led").expect("Missing chamber_led");
    let led_pin = ParsedPin::parse(led.get("white_pin").unwrap());
    assert_eq!(led_pin.port, 'A');
    assert_eq!(led_pin.pin_index, n32g455_mainboard::CHAMBER_LED_PIN_PA8);

    // Soft power management pins
    let pwr_btn = cfg
        .get("gcode_button btn_power")
        .expect("Missing btn_power");
    let btn_pin = ParsedPin::parse(pwr_btn.get("pin").unwrap());
    assert!(btn_pin.is_inverted);
    assert_eq!(btn_pin.port, 'C');
    assert_eq!(btn_pin.pin_index, n32g455_mainboard::POWER_BUTTON_PIN_PC15);

    let pwr_off = cfg
        .get("output_pin _power_off")
        .expect("Missing _power_off");
    let off_pin = ParsedPin::parse(pwr_off.get("pin").unwrap());
    assert_eq!(off_pin.port, 'C');
    assert_eq!(
        off_pin.pin_index,
        n32g455_mainboard::POWER_OFF_CONTROL_PIN_PC14
    );
}

#[test]
fn test_klipper_parity_toolhead_accelerometer_spi1_pins() {
    let cfg = parse_klipper_cfg(KLIPPER_BASE_CFG);
    let adxl = cfg.get("adxl345").expect("Missing [adxl345]");

    let cs = ParsedPin::parse(adxl.get("cs_pin").unwrap());
    assert!(cs.is_toolhead);
    assert_eq!(cs.port, 'A');
    assert_eq!(cs.pin_index, toolhead_eboard::ACCEL_SPI1_CS_PIN_PA4);

    let sclk = ParsedPin::parse(adxl.get("spi_software_sclk_pin").unwrap());
    assert!(sclk.is_toolhead);
    assert_eq!(sclk.port, 'A');
    assert_eq!(sclk.pin_index, toolhead_eboard::ACCEL_SPI1_SCK_PIN_PA5);

    let miso = ParsedPin::parse(adxl.get("spi_software_miso_pin").unwrap());
    assert!(miso.is_toolhead);
    assert_eq!(miso.port, 'A');
    assert_eq!(miso.pin_index, toolhead_eboard::ACCEL_SPI1_MISO_PIN_PA6);

    let mosi = ParsedPin::parse(adxl.get("spi_software_mosi_pin").unwrap());
    assert!(mosi.is_toolhead);
    assert_eq!(mosi.port, 'A');
    assert_eq!(mosi.pin_index, toolhead_eboard::ACCEL_SPI1_MOSI_PIN_PA7);
}
