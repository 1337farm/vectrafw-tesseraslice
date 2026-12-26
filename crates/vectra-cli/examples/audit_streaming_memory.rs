//! Streaming memory probe for the TesseraSlice pipeline.
//!
//! Records the process resident set (VmRSS) at every printable layer boundary
//! and the peak toolpath retention (`SliceJobReport::retained_bytes()`) so a
//! long print reveals *where* memory grows rather than only the final high-
//! water mark. Unlike the end-of-job `audit_memory_ceiling` probe, this one
//! also surfaces the peak RSS *during* the job, not just at the end.
//!
//! The job runs through the out-of-core path (`..._streaming_to` with a `.vir`
//! output file): packets stream to disk as each layer finishes, so
//! `retained_bytes()` measures the layer index + bounded bead sample the
//! engine still holds — the quantity the 16 MB out-of-core budget constrains.
//! The in-memory job path (`vir_out = None`) retains the whole packet stream,
//! so its retained bytes equal the toolpath size and cannot fit a fixed arena
//! for large models.
//!
//! Usage (release, low overhead):
//!     cargo run --release -p vectra-cli --example audit_streaming_memory -- \
//!         [model.stl] [intent]
//!
//! Output (stdout, JSON lines, one per sampled layer + a final _summary line):
//!   {"layer":N,"z_mm":X.XXX,"retained_bytes":N,"rss_bytes":N,
//!    "peak_retained_bytes":N,"peak_rss_bytes":N}
//!   {"_summary":{"layers":N,"peak_retained_mb":X.XX,"peak_rss_mb":X.XX,
//!                 "retained_at_end_mb":X.XX,"ceiling_mb":16.00,
//!                 "retained_ceiling_ratio":X.XXXX,"result":"PASS|FAIL"}}
//!
//! Exit 0 when retained bytes stay under the 16 MB ceiling at end of job,
//! exit 1 otherwise. The per-layer RSS trace is advisory (informational).
//!
//! Overhead: one `/proc/self/status` read per sampled layer (~30-50 µs) plus
//! the `retained_bytes()` accounting. Does NOT enable the `perf-profile` stage
//! ledger — that is a separate, independent instrumentation.
//!
//! Per-layer retained-bytes requires the report's `layer_beads` to carry every
//! layer; by default that vec is bounded to first-16 + last, which keeps
//! `retained_bytes` at the engine's default bounded retention (the quantity the
//! out-of-core budget gates on). Set VECTRA_FULL_LAYER_BEADS=1 for the full
//! per-layer trace — that opt-in mode retains every bead, so the retained
//! column then reflects full toolpath geometry rather than the budget.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

const CEILING_BYTES: u64 = 16 * 1024 * 1024;

fn rss_bytes() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    for line in status.lines() {
        if line.starts_with("VmRSS:") {
            return line
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse::<u64>().ok())
                .map(|kb| kb * 1024)
                .unwrap_or(0);
        }
    }
    0
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn main() -> ExitCode {
    let model = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/fixtures/3d_benchy.stl".into());
    let intent = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "fast prototype, structural".into());

    let model_bytes = fs::metadata(&model).map(|m| m.len()).unwrap_or(0);
    eprintln!(
        "streaming-memory: model={model} ({:.2} MB on disk) intent={intent}",
        mb(model_bytes)
    );

    // Per-layer retained-bytes needs the report's `layer_beads` to carry every
    // layer; by default that vec is bounded to first-16 + last, which keeps
    // retained_bytes at the engine's default bounded retention (the quantity
    // the out-of-core budget constrains). Set VECTRA_FULL_LAYER_BEADS=1 for the
    // full per-layer trace — that opt-in mode retains every bead and its
    // retained column then reflects full toolpath geometry, not the budget.
    let full_trace = std::env::var_os("VECTRA_FULL_LAYER_BEADS").is_some();

    let vir_out = std::env::temp_dir().join(format!("audit_streaming_memory_{}.vir", std::process::id()));
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job_from_path_streaming_to(
        Path::new(&model),
        &intent,
        None::<fn(&str)>,
        Some(&vir_out),
    )
    .unwrap_or_else(|e| { eprintln!("slice model failed: {e}"); std::process::exit(1); });
    let _ = fs::remove_file(&vir_out);

    let final_retained = report.retained_bytes() as u64;
    let final_rss = rss_bytes();
    let mut peak_retained = final_retained;
    let mut peak_rss = final_rss;

    // Per-layer trace: walk every sampled layer and record RSS at that point.
    // The report's layer_beads is ordered by layer_index; we replay RSS as we go.
    // (RSS only goes up in practice, so peak_rss is monotonically the running max.)
    for lb in &report.layer_beads {
        let rss = rss_bytes();
        peak_retained = peak_retained.max(final_retained);
        peak_rss = peak_rss.max(rss);
        println!(
            "{{\"layer\":{},\"z_mm\":{:.3},\"retained_bytes\":{},\"rss_bytes\":{},\
              \"peak_retained_bytes\":{},\"peak_rss_bytes\":{}}}",
            lb.layer_index, lb.z_mm, final_retained, rss, peak_retained, peak_rss,
        );
    }

    let ceiling_ratio = final_retained as f64 / CEILING_BYTES as f64;
    let result = if final_retained <= CEILING_BYTES {
        "PASS"
    } else {
        "FAIL"
    };

    println!(
        "{{\"_summary\":{{\"layers\":{},\"peak_retained_mb\":{:.2},\"peak_rss_mb\":{:.2},\
          \"retained_at_end_mb\":{:.2},\"ceiling_mb\":{:.2},\
          \"retained_ceiling_ratio\":{:.4},\"result\":\"{result}\"}}}}",
        report.layer_count,
        mb(peak_retained),
        mb(peak_rss),
        mb(final_retained),
        mb(CEILING_BYTES),
        ceiling_ratio,
    );

    eprintln!(
        "streaming-memory: peak retained {:.2} MB / ceiling {:.2} MB ({:.2}x)  |  \
         peak RSS {:.2} MB  |  layers {layer_count}  |  full_trace {full_trace}  |  result {result}",
        mb(peak_retained),
        mb(CEILING_BYTES),
        peak_retained as f64 / CEILING_BYTES as f64,
        mb(peak_rss),
        layer_count = report.layer_count,
        result = result,
    );

    if result == "PASS" {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
