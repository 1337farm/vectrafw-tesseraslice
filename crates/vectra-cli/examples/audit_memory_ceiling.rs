//! Reproducible audit of the 16 MB out-of-core slicing budget.
//!
//! The architecture documents a 16 MB static swap arena (`0x4500_0000 ..
//! 0x45FF_FFFF`) for the full ingest -> slice -> export pipeline on the
//! bare-metal target: the slicer must run out-of-core, with toolpath packets
//! streamed to disk as each layer finishes instead of accumulating in RAM
//! (`run_stl_to_vectra_ir_slice_job_from_path_streaming_to` with a `.vir`
//! output file — "LEAN RAM: packets go straight to disk").
//!
//! This probe slices a model through that out-of-core path and reports:
//!
//! * `retained` — `SliceJobReport::retained_bytes()`, the toolpath buffers the
//!   engine still holds after the job (layer index + bounded bead sample; the
//!   packet stream itself lives on disk). This is the quantity the out-of-core
//!   budget constrains and the check that gates the exit status.
//! * `peak` — the process high-water mark (`VmHWM`). Reported for reference: it
//!   also contains the loader/libc baseline, transient serialization buffers
//!   and allocator slack that no report field can account for.
//!
//! Note: the in-memory job path (`vir_out = None`) retains the entire packet
//! stream, so its retained bytes equal the toolpath size and can never fit a
//! fixed arena for large models. That mode is the desktop convenience path,
//! not the out-of-core one this budget describes.
//!
//! Usage:
//!     cargo run --release -p vectra-cli --example audit_memory_ceiling -- \
//!         [model.stl] [intent]
//!
//! Exit status is 0 when the retained toolpath buffers fit the ceiling, 1 otherwise.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

const CEILING_BYTES: f64 = 16.0 * 1024.0 * 1024.0;

fn status_kb(field: &str) -> f64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix(field) {
            if let Some(kb) = rest.split_whitespace().next() {
                return kb.parse().unwrap_or(0.0);
            }
        }
    }
    0.0
}

fn mb(bytes: f64) -> f64 {
    bytes / (1024.0 * 1024.0)
}

fn main() -> ExitCode {
    let model = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/fixtures/3d_benchy.stl".into());
    let intent = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "fast prototype, structural".into());

    let model_bytes = fs::metadata(&model).map(|m| m.len()).unwrap_or(0);
    let vir_out = std::env::temp_dir().join(format!("audit_memory_ceiling_{}.vir", std::process::id()));
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job_from_path_streaming_to(
        Path::new(&model),
        &intent,
        None::<fn(&str)>,
        Some(&vir_out),
    )
    .unwrap_or_else(|e| { eprintln!("slice model failed: {e}"); std::process::exit(1); });
    let vir_bytes = fs::metadata(&vir_out).map(|m| m.len()).unwrap_or(0);
    let _ = fs::remove_file(&vir_out);

    let retained = report.retained_bytes() as f64;
    let current_rss = status_kb("VmRSS:") * 1024.0;
    let peak_rss = status_kb("VmHWM:") * 1024.0;

    println!(
        "model={} ({:.2} MB on disk) intent={}",
        model,
        mb(model_bytes as f64),
        intent
    );
    println!(
        "triangles={} layers={} packets_retained={} vir_on_disk={:.2} MB",
        report.triangle_count,
        report.layer_count,
        report.spline_packets.len(),
        mb(vir_bytes as f64)
    );
    println!(
        "  retained toolpath buffers    {:8.2} MB (layer index + bead sample; packets streamed to disk)",
        mb(retained)
    );
    println!("  resident set at end         {:8.2} MB", mb(current_rss));
    println!(
        "  peak resident set (VmHWM)   {:8.2} MB (includes process & allocator baseline)",
        mb(peak_rss)
    );
    println!("  ceiling                     {:8.2} MB", mb(CEILING_BYTES));
    println!("  retained / ceiling {:.2}x", retained / CEILING_BYTES);

    if retained <= CEILING_BYTES {
        println!("RESULT: PASS (retained toolpath buffers within 16 MB out-of-core budget)");
        ExitCode::SUCCESS
    } else {
        println!("RESULT: FAIL (retained toolpath buffers exceed the 16 MB ceiling)");
        ExitCode::FAILURE
    }
}
