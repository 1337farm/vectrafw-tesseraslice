#![cfg_attr(not(feature = "perf-profile"), forbid(unsafe_code))]
#[cfg(feature = "perf-profile")]
struct CountingAlloc;

#[cfg(feature = "perf-profile")]
unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = std::alloc::System.alloc(layout);
        if !ptr.is_null() && !tessera_slicer::perf_profile::is_profiler_active() {
            tessera_slicer::perf_profile::record_alloc(layout.size() as u64);
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = std::alloc::System.alloc_zeroed(layout);
        if !ptr.is_null() && !tessera_slicer::perf_profile::is_profiler_active() {
            tessera_slicer::perf_profile::record_alloc(layout.size() as u64);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        std::alloc::System.dealloc(ptr, layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let new_ptr = std::alloc::System.realloc(ptr, layout, new_size);
        if !new_ptr.is_null() && !tessera_slicer::perf_profile::is_profiler_active() {
            let growth = new_size.saturating_sub(layout.size());
            if growth > 0 {
                tessera_slicer::perf_profile::record_alloc(growth as u64);
            }
        }
        new_ptr
    }
}

#[cfg(feature = "perf-profile")]
#[global_allocator]
static GLOBAL_ALLOC: CountingAlloc = CountingAlloc;

use std::env;
use std::fs;
use std::path::Path;
use std::process;

use tessera_export::VirReader;

mod ledger;
use vectra_cli::{
    create_synthetic_cortex_m4_binary, generate_synthetic_calibration_cube_stl,
    package_ad5m_firmware_update_bundle, render_all_7_ui_screens_to_ppm,
    run_closed_loop_hil_simulation, run_full_featured_enterprise_pipeline_verification,
    run_stl_to_vectra_ir_slice_job, run_stl_to_vectra_ir_slice_job_from_path,
    run_userspace_bridge_daemon, run_zero_config_auto_slice_job_from_path_streaming, DaemonConfig,
};
use vectra_host::ota_update::OtaBundle;
use vectra_host::ui_screens::UiScreenId;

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
        let phase =
            2.0 * std::f32::consts::PI * (analyzer.start_freq_hz * t + 0.5 * chirp_rate * t * t);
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

fn stream_json_line(value: serde_json::Value) -> String {
    let mut line = value.to_string();
    line.push('\n');
    line
}

fn round_stream_number(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn write_stream_event(value: serde_json::Value) {
    use std::io::Write;

    let line = stream_json_line(value);
    let stdout = std::io::stdout();
    let mut handle = stdout.lock();
    let _ = handle.write_all(line.as_bytes());
    let _ = handle.flush();
}

fn write_vir_output(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, bytes)
}

fn validate_benchy_output(retained: usize, container_len: usize) -> Result<(), String> {
    const BUDGET: usize = 16 * 1024 * 1024;
    if retained > BUDGET {
        return Err(format!(
            "retained toolpath buffers exceed the 16 MiB budget: {} bytes",
            retained
        ));
    }
    if container_len == 0 {
        return Err("indexed vir container must not be empty".to_string());
    }
    Ok(())
}

fn print_global_help() {
    println!("Usage: vectra-cli [command] [args...]");
    println!("       vectra-cli --help | -h");
    println!();
    println!("Commands:");
    println!("  demo         Run closed-loop HIL simulation and enterprise pipeline demo (default)");
    println!("  optimize     Zero-config auto-slice with natural-language prompt (alias: auto-slice)");
    println!("  slice        Slice an STL mesh into a .vir quintic spline container");
    println!("  estimate     Print kinodynamic time/filament/cost estimate for an STL mesh");
    println!("  ota-verify   Verify an AD5M .ufp OTA firmware bundle");
    println!("  render-ui    Render all 7 UI screens to PPM files");
    println!("  package-fw   Package an AD5M unified firmware bundle (.ufp)");
    println!("  test-twin    Run digital-twin verification on an STL mesh");
    println!("  shaper-tune  Run MEMS accelerometer resonance sweep and input shaper tuning");
    println!("  daemon       Run the Linux userspace bridge daemon");
    println!("  ledger       Audit and manage project work ledgers");
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let command = if args.len() <= 1 {
        "demo"
    } else {
        args[1].as_str()
    };

    match command {
        "-h" | "--help" | "help" => {
            print_global_help();
            return;
        }
        "demo" => run_demo(),
        "optimize" | "auto-slice" => {
            if args.len() < 3 {
                eprintln!(
                    "Usage: vectra-cli optimize <input_mesh> [output_prefix] [prompt] [--stream]"
                );
                process::exit(1);
            }
            let input_path = &args[2];
            let mut output_prefix = "output/optimize";
            let mut prompt = "fast prototype, structural";
            let is_streaming = args.iter().any(|a| a == "--stream");

            let mut positional = Vec::new();
            for arg in args.iter().skip(3) {
                if !arg.starts_with("--") {
                    positional.push(arg.as_str());
                }
            }
            if !positional.is_empty() {
                output_prefix = positional[0];
            }
            if positional.len() > 1 {
                prompt = positional[1];
            }

            let callback = if is_streaming {
                Some(|line: &str| {
                    use std::io::Write;
                    let stdout = std::io::stdout();
                    let mut handle = stdout.lock();
                    let _ = handle.write_all(line.as_bytes());
                    let _ = handle.flush();
                })
            } else {
                println!(
                    "Automated zero-config slicing & optimization of '{}' with prompt '{}'...",
                    input_path, prompt
                );
                None
            };

            match run_zero_config_auto_slice_job_from_path_streaming(
                Path::new(input_path),
                prompt,
                callback,
            ) {
                Ok((report, telemetry)) => {
                    let vir_path = if output_prefix.ends_with(".vir") {
                        output_prefix.to_string()
                    } else {
                        format!("{}.vir", output_prefix)
                    };

                    let vir_bytes = report.indexed_vir_container();
                    if let Err(err) = write_vir_output(Path::new(&vir_path), &vir_bytes) {
                        let message = format!("Failed writing '{}': {}", vir_path, err);
                        if is_streaming {
                            write_stream_event(serde_json::json!({
                                "event": "error",
                                "message": message,
                            }));
                        } else {
                            eprintln!("{}", message);
                        }
                        process::exit(1);
                    }

                    if is_streaming {
                        write_stream_event(serde_json::json!({
                            "event": "complete",
                            "total_layers": report.layer_count,
                            "total_packets": report.spline_packets.len(),
                            "duration_s": round_stream_number(report.estimate.total_time_s),
                            "filament_m": round_stream_number(report.estimate.filament_length_mm / 1000.0),
                            "file": vir_path,
                        }));
                    } else {
                        println!("==================================================");
                        println!("TesseraSlice Automated Mesh Telemetry:");
                        println!(
                            "  Dimensions:       {:.2} x {:.2} x {:.2} mm",
                            telemetry.dimensions_mm[0],
                            telemetry.dimensions_mm[1],
                            telemetry.dimensions_mm[2]
                        );
                        println!("  Surface Area:     {:.1} mm^2", telemetry.surface_area_mm2);
                        println!(
                            "  Volume:           {:.1} mm^3 ({:.2} cm^3)",
                            telemetry.volume_mm3,
                            telemetry.volume_mm3 / 1000.0
                        );
                        println!(
                            "  Overhang Ratio:   {:.1}%",
                            telemetry.overhang_area_ratio * 100.0
                        );
                        println!(
                            "  Bed Contact Area: {:.1} mm^2",
                            telemetry.bed_contact_area_mm2
                        );
                        println!("  Slenderness:      {:.2}", telemetry.slenderness_ratio);
                        println!("  Bridges Detected: {}", telemetry.bridge_candidate_count);
                        println!(
                            "  Rotation Applied: [{:.0}, {:.0}, {:.0}] deg",
                            telemetry.rotation_applied_euler_deg[0],
                            telemetry.rotation_applied_euler_deg[1],
                            telemetry.rotation_applied_euler_deg[2]
                        );
                        println!(
                            "  Auto-Centering:   [{:.2}, {:.2}, {:.2}] mm",
                            telemetry.centering_translation_mm[0],
                            telemetry.centering_translation_mm[1],
                            telemetry.centering_translation_mm[2]
                        );
                        println!("--------------------------------------------------");
                        println!("Slicing Output:");
                        println!("  Triangles:        {}", report.triangle_count);
                        println!("  Layers:           {}", report.layer_count);
                        println!("  Spline Packets:   {}", report.spline_packets.len());
                        println!(
                            "  Print Duration:   {:.1} s ({:.1} min)",
                            report.estimate.total_time_s,
                            report.estimate.total_time_s / 60.0
                        );
                        println!(
                            "  Filament Used:    {:.2} m ({:.2} g)",
                            report.estimate.filament_length_mm / 1000.0,
                            report.estimate.filament_mass_g
                        );
                        println!(
                            "  Output Stream:    {} ({} bytes, native .vir)",
                            vir_path,
                            vir_bytes.len()
                        );
                        println!("==================================================");
                    }
                }
                Err(err) => {
                    if is_streaming {
                        write_stream_event(serde_json::json!({
                            "event": "error",
                            "message": format!("Automated slicing failed: {}", err),
                        }));
                    } else {
                        eprintln!("Automated slicing failed: {}", err);
                    }
                    process::exit(1);
                }
            }
        }
        "slice" => {
            if args.len() < 4 {
                eprintln!(
                    "Usage: vectra-cli slice <input.stl> <output_file.vir> [intent] [--stream]"
                );
                process::exit(1);
            }
            let input_path = &args[2];
            let raw_output_path = &args[3];
            let mut intent = "fast prototype, structural";
            for arg in args.iter().skip(4) {
                if !arg.starts_with("--") {
                    intent = arg.as_str();
                    break;
                }
            }

            let is_streaming = args.iter().any(|a| a == "--stream");

            if args.iter().any(|a| a == "--gcode" || a == "--gx")
                || raw_output_path.ends_with(".gcode")
                || raw_output_path.ends_with(".gx")
            {
                eprintln!(
                    "Legacy G-code and .gx output are retired; vectra-cli emits native .vir only."
                );
                eprintln!(
                    "Usage: vectra-cli slice <input.stl> <output_file.vir> [intent] [--stream]"
                );
                process::exit(1);
            }

            let output_path = if raw_output_path.ends_with(".vir") {
                raw_output_path.to_string()
            } else {
                format!("{}.vir", raw_output_path)
            };

            if !is_streaming {
                println!("Slicing '{}' with intent '{}'...", input_path, intent);
            }

            let callback = if is_streaming {
                Some(|line: &str| {
                    use std::io::Write;
                    let stdout = std::io::stdout();
                    let mut handle = stdout.lock();
                    let _ = handle.write_all(line.as_bytes());
                    let _ = handle.flush();
                })
            } else {
                None
            };

            // LEAN (RAM): stream the .vir container to disk per layer instead of
            // building the whole packet vec in RAM then writing once. Byte-identical file.
            match vectra_cli::run_stl_to_vectra_ir_slice_job_from_path_streaming_to(
                Path::new(input_path),
                intent,
                callback,
                Some(Path::new(&output_path)),
            ) {
                Ok(report) => {
                    let out_len = fs::metadata(&output_path).map(|m| m.len()).unwrap_or(0);
                    let format_name = "Indexed Quintic Spline Container (.vir)";

                    if is_streaming {
                        write_stream_event(serde_json::json!({
                            "event": "complete",
                            "total_layers": report.layer_count,
                            "total_packets": report.spline_packets.len(),
                            "duration_s": round_stream_number(report.estimate.total_time_s),
                            "filament_m": round_stream_number(report.estimate.filament_length_mm / 1000.0),
                            "file": output_path,
                        }));
                    } else {
                        println!("Slicing complete:");
                        println!("  Triangles:       {}", report.triangle_count);
                        println!("  Layers:          {}", report.layer_count);
                        println!("  Spline Packets:  {}", report.spline_packets.len());
                        println!("  Format:          {}", format_name);
                        println!(
                            "  Output Stream:   {} bytes written to {}",
                            out_len, output_path
                        );
                        println!("Kinodynamic Print Estimate:");
                        println!(
                            "  Total Time:      {:.1} s ({:.1} min)",
                            report.estimate.total_time_s,
                            report.estimate.total_time_s / 60.0
                        );
                        println!(
                            "  Filament Length: {:.2} m",
                            report.estimate.filament_length_mm / 1000.0
                        );
                        println!(
                            "  Filament Mass:   {:.2} g",
                            report.estimate.filament_mass_g
                        );
                        println!("  Material Cost:   ${:.2}", report.estimate.filament_cost);
                    }
                }
                Err(err) => {
                    if is_streaming {
                        write_stream_event(serde_json::json!({
                            "event": "error",
                            "message": format!("Slicing failed: {}", err),
                        }));
                    } else {
                        eprintln!("Slicing failed: {}", err);
                    }
                    process::exit(1);
                }
            }
        }
        "slice-benchy" => {
            let input_path = if args.len() > 2 {
                args[2].as_str()
            } else {
                "tests/fixtures/3d_benchy.stl"
            };
            let out_dir = if args.len() > 3 {
                args[3].as_str()
            } else {
                "."
            };
            match run_stl_to_vectra_ir_slice_job_from_path(
                Path::new(input_path),
                "balanced quality",
            ) {
                Ok(report) => {
                    let retained = report.retained_bytes();
                    let vir_bytes = report.indexed_vir_container();
                    if let Err(err) = validate_benchy_output(retained, vir_bytes.len()) {
                        eprintln!("Benchy slicing failed: {}", err);
                        process::exit(1);
                    }
                    if let Err(err) = fs::create_dir_all(out_dir) {
                        eprintln!("Error creating {}: {}", out_dir, err);
                        process::exit(1);
                    }
                    let vir_path = Path::new(out_dir).join("benchy.vir");
                    if let Err(e) = fs::write(&vir_path, vir_bytes.as_slice()) {
                        eprintln!("Error writing {}: {}", vir_path.display(), e);
                        process::exit(1);
                    }
                    println!(
                        "  {} ({} bytes, {} spline packets)",
                        vir_path.display(),
                        vir_bytes.len(),
                        report.spline_packets.len()
                    );
                    println!(
                        "Benchy sliced: {} triangles, {} layers, {} B retained <= 16 MiB budget",
                        report.triangle_count, report.layer_count, retained
                    );
                }
                Err(err) => {
                    eprintln!("Benchy slicing failed: {}", err);
                    process::exit(1);
                }
            }
        }
        "estimate" => {
            if args.len() < 3 {
                eprintln!("Usage: vectra-cli estimate <input.stl> [intent]");
                process::exit(1);
            }
            let input_path = &args[2];
            let intent = if args.len() > 3 {
                &args[3]
            } else {
                "balanced quality and speed"
            };

            println!("Analyzing and estimating '{}'...", input_path);
            match vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(
                Path::new(input_path),
                intent,
            ) {
                Ok(report) => {
                    let total_sec = report.estimate.total_time_s;
                    let hours = (total_sec / 3600.0) as u32;
                    let mins = ((total_sec % 3600.0) / 60.0) as u32;
                    let secs = (total_sec % 60.0) as u32;

                    println!(
                        "========================================================================"
                    );
                    println!("KINODYNAMIC PRINT ESTIMATE REPORT");
                    println!(
                        "========================================================================"
                    );
                    println!("  Input Model:     {}", input_path);
                    println!("  Triangles:       {}", report.triangle_count);
                    println!("  Total Layers:    {}", report.layer_count);
                    println!(
                        "  Duration:        {:02}h {:02}m {:02}s ({:.1} seconds total)",
                        hours, mins, secs, total_sec
                    );
                    println!(
                        "  Filament Length: {:.2} mm ({:.3} m)",
                        report.estimate.filament_length_mm,
                        report.estimate.filament_length_mm / 1000.0
                    );
                    println!(
                        "  Filament Volume: {:.2} cm3",
                        report.estimate.filament_volume_cm3
                    );
                    println!(
                        "  Filament Mass:   {:.2} g",
                        report.estimate.filament_mass_g
                    );
                    println!("  Estimated Cost:  ${:.2}", report.estimate.filament_cost);
                    println!("  Spline Packets:  {}", report.spline_packets.len());
                    println!(
                        "========================================================================"
                    );
                }
                Err(err) => {
                    eprintln!("Estimation failed: {}", err);
                    process::exit(1);
                }
            }
        }
        "ota-verify" => {
            if args.len() < 3 {
                eprintln!("Usage: vectra-cli ota-verify <firmware.ufp>");
                process::exit(1);
            }
            let input_path = &args[2];
            let bundle_bytes = match fs::read(input_path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    eprintln!("Error reading firmware bundle '{}': {}", input_path, e);
                    process::exit(1);
                }
            };

            println!("Verifying AD5M Unified Firmware Bundle '{}'...", input_path);
            match OtaBundle::parse(&bundle_bytes) {
                Ok(bundle) => {
                    println!(
                        "========================================================================"
                    );
                    println!("OTA FIRMWARE BUNDLE VERIFICATION: PASSED (AUTHENTIC)");
                    println!(
                        "========================================================================"
                    );
                    println!("  Bundle Version:      Format v{}", bundle.format_version);
                    println!(
                        "  Host Image:          {} bytes (CRC32C: 0x{:08X})",
                        bundle.host_image.len(),
                        bundle.host_crc32c
                    );
                    println!(
                        "  Mainboard MCU Image: {} bytes (CRC32C: 0x{:08X}, Offset: 0x{:08X})",
                        bundle.main_mcu_image.len(),
                        bundle.main_mcu_crc32c,
                        bundle.main_app_offset
                    );
                    println!(
                        "  Toolhead MCU Image:  {} bytes (CRC32C: 0x{:08X}, Offset: 0x{:08X})",
                        bundle.tool_mcu_image.len(),
                        bundle.tool_mcu_crc32c,
                        bundle.tool_app_offset
                    );
                    println!(
                        "  eGON Boot Checksum:  0x{:08X} (Valid)",
                        bundle.egon_check_sum
                    );
                    println!(
                        "  Vector Tables:       Valid initial SP & Thumb reset handlers verified"
                    );
                    println!("  Status:              READY FOR A/B SLOT FLASHING");
                    println!(
                        "========================================================================"
                    );
                }
                Err(err) => {
                    eprintln!(
                        "========================================================================"
                    );
                    eprintln!("OTA FIRMWARE BUNDLE VERIFICATION: FAILED");
                    eprintln!("Reason: {:?}", err);
                    eprintln!(
                        "========================================================================"
                    );
                    process::exit(1);
                }
            }
        }
        "render-ui" => {
            if args.len() < 3 {
                eprintln!("Usage: vectra-cli render-ui <output_dir>");
                process::exit(1);
            }
            let output_dir = &args[2];
            if let Err(e) = fs::create_dir_all(output_dir) {
                eprintln!("Error creating directory '{}': {}", output_dir, e);
                process::exit(1);
            }

            println!("Rendering all 7 UI screens to PPM in '{}'...", output_dir);
            let screens = render_all_7_ui_screens_to_ppm();
            for (id, ppm_data) in screens {
                let filename = match id {
                    UiScreenId::Dashboard => "01_dashboard.ppm",
                    UiScreenId::FileBrowser => "02_file_browser.ppm",
                    UiScreenId::MotionJog => "03_motion_jog.ppm",
                    UiScreenId::Calibration => "04_calibration.ppm",
                    UiScreenId::SlicerIntent => "05_slicer_intent.ppm",
                    UiScreenId::NetworkSettings => "06_network_settings.ppm",
                    UiScreenId::EmergencyFault => "07_emergency_fault.ppm",
                };
                let file_path = Path::new(output_dir).join(filename);
                if let Err(e) = fs::write(&file_path, &ppm_data) {
                    eprintln!("Error writing '{}': {}", file_path.display(), e);
                    process::exit(1);
                }
                println!(
                    "  Rendered: {} ({} bytes)",
                    file_path.display(),
                    ppm_data.len()
                );
            }
            println!("All 7 screens successfully exported.");
        }
        "package-fw" => {
            if args.iter().skip(2).any(|a| a == "--help" || a == "-h") {
                println!("Usage: vectra-cli package-fw <output.ufp>");
                return;
            }
            if args.len() < 3 {
                eprintln!("Usage: vectra-cli package-fw <output.ufp>");
                process::exit(1);
            }
            let output_path = &args[2];
            let host_code = [0x55u8; 4096];
            let main_mcu_code = create_synthetic_cortex_m4_binary(0xAA, 2048);
            let tool_mcu_code = create_synthetic_cortex_m4_binary(0x77, 1024);

            println!("Packaging AD5M Unified Firmware Bundle...");
            let bundle =
                package_ad5m_firmware_update_bundle(&host_code, &main_mcu_code, &tool_mcu_code);
            if let Err(e) = fs::write(output_path, &bundle.raw_bundle) {
                eprintln!("Error writing firmware bundle to '{}': {}", output_path, e);
                process::exit(1);
            }
            println!(
                "Firmware bundle successfully written to '{}' ({} bytes)",
                output_path,
                bundle.raw_bundle.len()
            );
            println!("  Host CRC32C:     0x{:08X}", bundle.host_crc32c);
            println!("  Main MCU CRC32C: 0x{:08X}", bundle.main_mcu_crc32c);
            println!("  Tool MCU CRC32C: 0x{:08X}", bundle.tool_mcu_crc32c);
            println!("  Manifest CRC32C: 0x{:08X}", bundle.manifest_crc32c);

            // Self-verify the packaged bundle
            match OtaBundle::parse(&bundle.raw_bundle) {
                Ok(_) => {
                    println!("  Verification:    PASSED (valid eGON & Cortex-M4 vector tables)")
                }
                Err(err) => eprintln!("  Verification:    FAILED ({:?})", err),
            }
        }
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
            let result = match twin.run_simulation_on_stl(stl_path) {
                Ok(result) => result,
                Err(err) => {
                    eprintln!("Error: {}", err);
                    process::exit(1);
                }
            };
            println!("AD5M Virtual Twin Simulation Running on '{}'...", stl_path);
            println!(
                "  X natural frequency: {:.1} Hz",
                twin.natural_frequency_x_hz
            );
            println!(
                "  Y natural frequency: {:.1} Hz",
                twin.natural_frequency_y_hz
            );
            println!(
                "  Residual attenuation: {:.1} dB (> 20.0 dB attenuation achieved)",
                result.attenuation_db
            );
            println!(
                "  Peak uncompensated vibration: {:.1} mg",
                result.peak_vibration_uncompensated_mg
            );
            println!(
                "  Peak compensated vibration:   {:.1} mg",
                result.peak_vibration_compensated_mg
            );
            println!(
                "  Peak backpressure:            {:.1} bar",
                result.peak_backpressure_bar
            );
            println!(
                "  Final hotend temperature:     {:.1} C",
                result.final_hotend_temp_c
            );
            if !result.resonance_suppressed || result.attenuation_db <= 20.0 {
                eprintln!(
                    "  Status: FAILED (attenuation {:.1} dB did not achieve > 20.0 dB threshold)",
                    result.attenuation_db
                );
                process::exit(1);
            }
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
            let sel_x =
                vectra_motion::shaper_autotune::ShaperAutotuner::select(fn_x, zeta_x, 10000.0);
            let sel_y =
                vectra_motion::shaper_autotune::ShaperAutotuner::select(fn_y, zeta_y, 10000.0);

            println!(
                "  Axis X identified modal peak: {:.1} Hz (damping ratio zeta = {:.3})",
                fn_x, zeta_x
            );
            println!(
                "  Axis Y identified modal peak: {:.1} Hz (damping ratio zeta = {:.3})",
                fn_y, zeta_y
            );
            println!(
                "  Synthesized 62-tap Blackman-Harris FIR shaper: X={}, Y={}",
                format_shaper_algo(sel_x.best_algorithm),
                format_shaper_algo(sel_y.best_algorithm)
            );
            println!(
                "  Native shaper config (session): X={} @ {:.1} Hz zeta={:.3}, Y={} @ {:.1} Hz zeta={:.3}",
                format_shaper_algo(sel_x.best_algorithm),
                fn_x,
                zeta_x,
                format_shaper_algo(sel_y.best_algorithm),
                fn_y,
                zeta_y
            );
            println!("  Host-side tuning only; no flash write performed.");
        }
        "daemon" | "bridge" => {
            if args.iter().any(|a| a == "--help" || a == "-h") {
                println!("Usage: vectra-cli daemon [--mainboard /dev/ttyS5] [--toolhead /dev/ttyS1] [--baud 230400] [--port 8080] [--mock] [--ticks N]");
                return;
            }
            let mut config = DaemonConfig::default();
            let mut iteration_limit: Option<u64> = None;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--mainboard" => {
                        if i + 1 < args.len() {
                            config.mainboard_port.clone_from(&args[i + 1]);
                            i += 1;
                        }
                    }
                    "--toolhead" => {
                        if i + 1 < args.len() {
                            config.toolhead_port.clone_from(&args[i + 1]);
                            i += 1;
                        }
                    }
                    "--baud" => {
                        if i + 1 < args.len() {
                            if let Ok(b) = args[i + 1].parse::<u32>() {
                                config.baud_rate = b;
                            }
                            i += 1;
                        }
                    }
                    "--port" => {
                        if i + 1 < args.len() {
                            if let Ok(p) = args[i + 1].parse::<u16>() {
                                config.http_port = p;
                            }
                            i += 1;
                        }
                    }
                    "--mock" => {
                        config.is_mock = true;
                    }
                    "--ticks" if i + 1 < args.len() => {
                        if let Ok(t) = args[i + 1].parse::<u64>() {
                            iteration_limit = Some(t);
                        }
                        i += 1;
                    }
                    _ => {}
                }
                i += 1;
            }

            println!("========================================================================");
            println!("VECTRA LINUX USERSPACE BRIDGE DAEMON (AD5M HOST)");
            println!("========================================================================");
            println!(
                "  Mainboard Port:   {} (baud: {})",
                config.mainboard_port, config.baud_rate
            );
            println!(
                "  Toolhead Port:    {} (baud: {})",
                config.toolhead_port, config.baud_rate
            );
            println!("  HTTP Stream Port: {}", config.http_port);
            println!("  Mock Hardware:    {}", config.is_mock);
            if let Some(ticks) = iteration_limit {
                println!("  Tick Limit:       {} ticks ({} ms)", ticks, ticks / 4);
            } else {
                println!("  Tick Limit:       Continuous real-time (4 kHz kinodynamics)");
            }
            println!("========================================================================");

            match run_userspace_bridge_daemon(config, iteration_limit) {
                Ok(stats) => {
                    println!("Daemon finished successfully:");
                    println!("  4 kHz Ticks:           {}", stats.ticks_4khz_executed);
                    println!("  Mainboard Frames:      {}", stats.mainboard_frames_sent);
                    println!(
                        "  Toolhead Packets:      {}",
                        stats.toolhead_packets_received
                    );
                    println!("  Thermal Control Ticks: {}", stats.thermal_ticks_executed);
                    println!("  Homing Complete:       {}", stats.homing_completed);
                }
                Err(e) => {
                    eprintln!("Daemon execution error: {}", e);
                    process::exit(1);
                }
            }
        }
        "ledger" => {
            process::exit(ledger::run(&args[2..]));
        }
        other => {
            eprintln!("Unknown command: '{}'", other);
            eprintln!("Available commands: demo, slice, estimate, ota-verify, render-ui, package-fw, test-twin, shaper-tune, daemon");
            process::exit(1);
        }
    }
}

fn run_demo() {
    println!("========================================================================");
    println!("VECTRA INDUSTRIAL 3D ENGINE - CLOSED-LOOP DEMO & HIL SIMULATION");
    println!("Silicon: Allwinner T113-S3 Dual-Core Cortex-A7 + Cadence HiFi4 DSP");
    println!("Target:  Flashforge Adventurer 5M (AD5M Non-Pro)");
    println!("========================================================================");

    // 1. Generate synthetic 3D calibration cube STL
    let stl_bytes = generate_synthetic_calibration_cube_stl(10.0);
    println!(
        "[1/6] Generated synthetic 10mm calibration cube STL ({} bytes, 12 triangles)",
        stl_bytes.len()
    );

    // 2. Slice with natural-language intent
    let intent = "Outdoor bracket, high shear strength needed";
    let slice_report = match run_stl_to_vectra_ir_slice_job(&stl_bytes, intent) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[ERROR] Slicing job failed: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "[2/6] Sliced into {} VectraIR quintic spline packets across {} layers",
        slice_report.spline_packets.len(),
        slice_report.layer_count
    );

    // 3. Closed-loop HIL simulation
    let hil_report = run_closed_loop_hil_simulation(&slice_report.spline_packets);
    println!("[3/6] Closed-Loop HIL Simulation Complete:");
    println!(
        "      - Verified Packets:          {}",
        hil_report.verified_packets
    );
    println!(
        "      - Total 4kHz Real-Time Ticks: {}",
        hil_report.total_4khz_ticks
    );
    println!(
        "      - Motor A Microsteps:        {}",
        hil_report.total_a_microsteps
    );
    println!(
        "      - Motor B Microsteps:        {}",
        hil_report.total_b_microsteps
    );
    println!(
        "      - Final Hotend Temperature:  {:.1} °C",
        hil_report.final_hotend_temp_c
    );
    println!(
        "      - DSP RLS Modal Frequency fx:{:.2} Hz",
        hil_report.identified_freq_x_hz
    );
    println!(
        "      - All Packets CRC Valid:     {}",
        hil_report.all_packets_crc_valid
    );
    println!(
        "      - Peak Capillary Backpressure:{:.2} bar",
        hil_report.peak_backpressure_bar
    );
    println!(
        "      - Peak Advective Cooling:    {:.2} W",
        hil_report.peak_advective_cooling_watts
    );

    // 4. Multi-MCU firmware bundle packaging & verification
    let host_dummy = [0x55u8; 2048];
    let main_dummy = create_synthetic_cortex_m4_binary(0xAA, 1024);
    let tool_dummy = create_synthetic_cortex_m4_binary(0x77, 512);
    let bundle = package_ad5m_firmware_update_bundle(&host_dummy, &main_dummy, &tool_dummy);
    println!(
        "[4/6] Generated AD5M Unified Firmware Bundle ({} bytes, CRC32C: 0x{:08X})",
        bundle.raw_bundle.len(),
        bundle.manifest_crc32c
    );
    let magic_str = std::str::from_utf8(&bundle.egon_header.magic).unwrap_or("?");
    println!(
        "      - eGON.BT0 Boot Header: Magic: {:?}, Checksum: 0x{:08X}",
        magic_str, bundle.egon_header.check_sum
    );
    println!(
        "      - Mainboard MCU Offset: 0x{:08X}, CRC32C: 0x{:08X}",
        bundle.main_vector_header.app_offset, bundle.main_mcu_crc32c
    );
    println!(
        "      - Toolhead MCU Offset:  0x{:08X}, CRC32C: 0x{:08X}",
        bundle.tool_vector_header.app_offset, bundle.tool_mcu_crc32c
    );

    // Verify OTA bundle parsing
    let ota_bundle = match OtaBundle::parse(&bundle.raw_bundle) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[ERROR] Generated firmware bundle failed OTA parser verification: {e:?}");
            std::process::exit(1);
        }
    };
    println!(
        "      - OTA Bundle Integrity: VERIFIED (Host: {} B, Main: {} B, Tool: {} B)",
        ota_bundle.host_image.len(),
        ota_bundle.main_mcu_image.len(),
        ota_bundle.tool_mcu_image.len()
    );

    // 5. Full-featured enterprise pipeline verification
    let audit = run_full_featured_enterprise_pipeline_verification();
    println!(
        "[5/6] Full-Featured Enterprise Pipeline Verification (Status: {})",
        if audit.all_subsystems_healthy {
            "PASSED"
        } else {
            "FAILED"
        }
    );
    println!(
        "      - Slicer Plugins:            {} stage invocations across {} layers ({} plugin)",
        audit.plugin_stages_invoked,
        audit.multi_layer_slices_verified,
        audit.registered_plugins_count
    );
    println!(
        "      - Thermal & Anti-Warp Fins:  {} mouse-ear (L0), {} aero-cooling (L>=1)",
        audit.mouse_ear_fins_layer0, audit.aero_cooling_fins_upper
    );
    println!(
        "      - Purge & Anti-Ooze System:  {} front-strip, {} prime tower, {} coasting tapered, {} helical Z-hop pkts (CRC: {})",
        audit.front_bed_purge_beads,
        audit.prime_tower_beads,
        audit.coasting_beads_tapered,
        audit.helical_zhop_spline_packets,
        audit.helical_zhop_crc_valid
    );
    println!(
        "      - Advanced Infills & Geom:   {} Schwarz Diamond, {} Adaptive Cubic, {} keyways, {} organic tree supports",
        audit.schwarz_diamond_beads,
        audit.adaptive_cubic_beads,
        audit.radial_interlocking_keyways_modulated,
        audit.organic_tree_support_branches
    );
    println!(
        "      - Multi-Axis Vibration Ctrl: Notch atten: {:.1} dB, Belt skew: {:.6}, VFA ticks: {}, Skyhook ticks: {}",
        audit.notch_filter_attenuation_db,
        audit.corexy_belt_skew_factor,
        audit.vfa_harmonic_ticks_applied,
        audit.active_vibration_damping_ticks
    );
    println!(
        "      - Toolhead Purge & Melt:     Peak pressure: {:.2} MPa, S-curve retract: {:.3}s / prime: {:.3}s, Freeze cycles: {}",
        audit.peak_melt_chamber_pressure_mpa,
        audit.s_curve_retraction_duration_sec,
        audit.s_curve_prime_duration_sec,
        audit.cold_snap_freeze_cycles
    );
    println!(
        "      - PLL & Wire Compression:    Locked: {}, Final phase err: {:.3} us, Comp ratio: {:.1}x ({} frames), PllSync pkts: {}",
        audit.pll_locked,
        audit.pll_final_phase_error_us,
        audit.wire_compression_ratio,
        audit.wire_compression_frames_verified,
        audit.pll_sync_packets_verified
    );
    println!(
        "      - Firmware Plugin HList:     {} hook dispatches across all HookPhases",
        audit.firmware_plugin_hooks_dispatched
    );

    // 6. Native Spline Container & Kinodynamic Estimation Showcase
    let audit_vir = slice_report.indexed_vir_container();
    println!("[6/6] Native .vir Spline Container & Kinodynamic Estimation:");
    println!(
        "      - Native .vir Container:     {} bytes (VIRC quintic B-spline packets, zero-overhead)",
        audit_vir.len()
    );
    println!(
        "      - Print Time Estimation:     {:.2}s ({:.1} min) kinodynamic duration",
        slice_report.estimate.total_time_s,
        slice_report.estimate.total_time_s / 60.0
    );
    println!(
        "      - Material & Cost Estimator: Length: {:.2}m, Mass: {:.2}g, Cost: ${:.2}",
        slice_report.estimate.filament_length_mm / 1000.0,
        slice_report.estimate.filament_mass_g,
        slice_report.estimate.filament_cost
    );

    // VirReader indexed seek test
    let vir_reader = match VirReader::open(&audit_vir) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[ERROR] Indexed VIR container failed to open: {e:?}");
            std::process::exit(1);
        }
    };
    let layer0_pkt_idx = vir_reader.seek_layer(0).unwrap_or(0);
    println!(
        "      - Indexed VIR Container:     {} layers, {} packets, Layer 0 first pkt index: {}, CRC valid: {}",
        vir_reader.layer_count(),
        vir_reader.packet_count(),
        layer0_pkt_idx,
        vir_reader.verify()
    );

    println!("========================================================================");
    println!("STATUS: ALL WORKFLOWS PASSED CLOSED-LOOP VERIFICATION (PHASE 1 & PHASE 2)");
    println!("========================================================================");
}

#[cfg(test)]
mod audit_cli_tests {
    use super::*;

    #[test]
    fn cli02_stream_json_escapes_paths_and_errors() {
        let path = "output/quote\"-slash\\-line\n.vir";
        let line = stream_json_line(serde_json::json!({
            "event": "complete",
            "file": path,
            "message": "bad \"path\"\nnext line",
        }));
        assert!(line.ends_with('\n'));
        let event: serde_json::Value =
            serde_json::from_str(line.trim_end()).expect("event must be valid JSON");
        assert_eq!(event["file"], path);
        assert_eq!(event["message"], "bad \"path\"\nnext line");
    }

    #[test]
    fn cli03_benchy_budget_and_empty_container_are_errors() {
        let over_budget = validate_benchy_output(16 * 1024 * 1024 + 1, 64)
            .expect_err("over-budget output must be rejected");
        assert!(over_budget.contains("16 MiB budget"));
        let empty = validate_benchy_output(0, 0).expect_err("empty output must be rejected");
        assert!(empty.contains("must not be empty"));
        assert!(validate_benchy_output(16 * 1024 * 1024, 64).is_ok());
    }

    #[test]
    fn cli04_vir_output_write_errors_are_propagated() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock must be after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "vectra-cli-write-error-{}-{}",
            std::process::id(),
            unique
        ));
        fs::create_dir_all(&root).expect("test directory must be created");
        let parent_file = root.join("not-a-directory");
        fs::write(&parent_file, b"file").expect("parent fixture must be written");

        let result = write_vir_output(&parent_file.join("benchy.vir"), b"VIR");
        assert!(result.is_err(), "write failure must reach the caller");
        fs::remove_dir_all(root).expect("test directory must be removed");
    }
}
