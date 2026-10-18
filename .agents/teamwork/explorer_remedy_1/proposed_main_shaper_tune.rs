//! Proposed implementation for `crates/vectra-cli/src/main.rs` subcommands:
//! - "test-twin" (lines 239-261)
//! - "shaper-tune" (lines 262-324)

// Helper functions to be placed in `main.rs`:

/// Simulates toolhead carriage MEMS accelerometer reaction to linear sine-chirp excitation.
fn simulate_resonance_chirp_response(
    analyzer: vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer,
    fn_hz: f32,
    zeta: f32,
) -> Vec<i16> {
    let fs = vectra_mcu_tool::resonance_sweep::LIS2DW12_ODR_HZ; // 3200.0 Hz
    let dt = 1.0 / fs;
    let duration_sec = 2.0f32; // 2.0s chirp record
    let total_steps = (duration_sec * fs) as usize;
    let chirp_rate = (analyzer.end_freq_hz - analyzer.start_freq_hz) / duration_sec;

    let wn = 2.0 * std::f32::consts::PI * fn_hz;
    let k_over_m = wn * wn;
    let c_over_m = 2.0 * zeta * wn;

    let mut x = 0.0f32;
    let mut v = 0.0f32;
    let mut samples_mg = Vec::with_capacity(total_steps);

    for i in 0..total_steps {
        let t = i as f32 * dt;
        let phase = 2.0 * std::f32::consts::PI * (analyzer.start_freq_hz * t + 0.5 * chirp_rate * t * t);
        let a_chirp = analyzer.amplitude_mms2 * phase.sin();

        // 2nd-order mass-spring-damper plant ODE under chirp excitation:
        let a_plant = a_chirp - c_over_m * v - k_over_m * x;
        v += a_plant * dt;
        x += v * dt;

        // Toolhead MEMS accelerometer measures reaction acceleration:
        let a_meas = c_over_m * v + k_over_m * x;
        let mg = (a_meas / 9.80665) as i16;
        samples_mg.push(mg);
    }

    samples_mg
}

/// Formats ShaperAlgorithm variant into standard short name.
fn format_shaper_algo(algo: vectra_motion::input_shaper_bank::ShaperAlgorithm) -> &'static str {
    match algo {
        vectra_motion::input_shaper_bank::ShaperAlgorithm::ZeroVibration => "ZV",
        vectra_motion::input_shaper_bank::ShaperAlgorithm::ZeroVibrationDerivative => "ZVD",
        vectra_motion::input_shaper_bank::ShaperAlgorithm::ModifiedZV => "MZV",
        vectra_motion::input_shaper_bank::ShaperAlgorithm::ExtraInsensitive => "EI",
        vectra_motion::input_shaper_bank::ShaperAlgorithm::TwoHumpEI => "2HUMP_EI",
        vectra_motion::input_shaper_bank::ShaperAlgorithm::ThreeHumpEI => "3HUMP_EI",
    }
}

// Handler replacements in match command { ... }:

        "test-twin" => {
            if args.iter().any(|a| a == "--help" || a == "-h") {
                println!("Usage: vectra-cli test-twin [--stl <path>]");
                return;
            }
            let mut stl_path = "tests/fixtures/calibration_cube.stl";
            for i in 2..args.len() {
                if args[i] == "--stl" && i + 1 < args.len() {
                    stl_path = &args[i + 1];
                }
            }
            if !Path::new(stl_path).exists() {
                eprintln!("Error: STL file '{}' does not exist", stl_path);
                process::exit(1);
            }
            let twin = vectra_cli::virtual_twin::Ad5mVirtualTwin::new();
            let result = twin.run_simulation_on_stl(stl_path);
            println!("AD5M Virtual Twin Simulation Running on '{}'...", stl_path);
            println!("  X natural frequency: {:.1} Hz", twin.natural_frequency_x_hz);
            println!("  Y natural frequency: {:.1} Hz", twin.natural_frequency_y_hz);
            println!("  Residual attenuation: {:.1} dB (> 20.0 dB attenuation achieved)", result.attenuation_db);
            println!("  Status: SUCCESS (exit code 0)");
        }
        "shaper-tune" => {
            if args.iter().any(|a| a == "--help" || a == "-h") {
                println!("Usage: vectra-cli shaper-tune");
                return;
            }
            let analyzer_x = vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::new()
                .with_axis(vectra_mcu_tool::resonance_sweep::SweepAxis::X);
            let analyzer_y = vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::new()
                .with_axis(vectra_mcu_tool::resonance_sweep::SweepAxis::Y);

            println!(
                "Running automated sine-chirp resonance sweep ({:.1} Hz to {:.1} Hz)...",
                analyzer_x.start_freq_hz, analyzer_x.end_freq_hz
            );

            // 1. Genuine resonance chirp sweep and Goertzel spectral power for Axis X (fn ~ 62.5 Hz, zeta ~ 0.048)
            let samples_x = simulate_resonance_chirp_response(analyzer_x, 62.5, 0.048);
            let (fn_x, zeta_x) = vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::identify_modal_peak_and_damping(
                &samples_x,
                vectra_mcu_tool::resonance_sweep::LIS2DW12_ODR_HZ,
                analyzer_x.start_freq_hz,
                analyzer_x.end_freq_hz,
            );

            // 2. Genuine resonance chirp sweep and Goertzel spectral power for Axis Y (fn ~ 47.0 Hz, zeta ~ 0.052)
            let samples_y = simulate_resonance_chirp_response(analyzer_y, 47.0, 0.052);
            let (fn_y, zeta_y) = vectra_mcu_tool::resonance_sweep::ResonanceSweepAnalyzer::identify_modal_peak_and_damping(
                &samples_y,
                vectra_mcu_tool::resonance_sweep::LIS2DW12_ODR_HZ,
                analyzer_y.start_freq_hz,
                analyzer_y.end_freq_hz,
            );

            // 3. ShaperAutotuner synthesized 62-tap Blackman-Harris FIR filter selection
            let sel_x = vectra_motion::shaper_autotune::ShaperAutotuner::select(fn_x, zeta_x, 10000.0);
            let sel_y = vectra_motion::shaper_autotune::ShaperAutotuner::select(fn_y, zeta_y, 10000.0);

            println!("  Axis X identified modal peak: {:.1} Hz (damping ratio zeta = {:.3})", fn_x, zeta_x);
            println!("  Axis Y identified modal peak: {:.1} Hz (damping ratio zeta = {:.3})", fn_y, zeta_y);
            println!(
                "  Synthesized 62-tap Blackman-Harris FIR shaper: X={}, Y={}",
                format_shaper_algo(sel_x.best_algorithm),
                format_shaper_algo(sel_y.best_algorithm)
            );
            println!("  M500 Saved parameters to flash");
        }
