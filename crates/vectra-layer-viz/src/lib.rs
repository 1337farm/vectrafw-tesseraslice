#![forbid(unsafe_code)]
//! vectra-layer-viz: per-layer print-progress viewer.
//!
//! Reuses the `tessera-render` 3D pipeline (instanced swept tubes) with one
//! layer per panel and 1-2 panels via `set_viewport`. Playback is purely
//! time-based: a shared slider maps to (layer, segment) and the drawn
//! instance count + a nozzle marker instance visualize line position.
//!
//! Zero new external crates, zero JS app logic, zero assets.

pub mod camera;
pub mod defects;
pub mod flatten;
pub mod model;
pub mod nozzle;
pub mod pacing;
pub mod viz;

#[cfg(target_arch = "wasm32")]
pub mod web;

/// Help text for a browser that exposes no WebGPU. Pure and host-tested:
/// the only wasm-only inputs (presence of `navigator.gpu`, secure-context)
/// are precomputed by the caller in `web::viz_init_gpu`. The insecure arm
/// names the exact fix (LAN IPs/hostnames are not secure contexts, with a
/// remote-device note since localhost on a handset is the handset itself);
/// the secure arm points at browser support instead of the URL.
pub fn webgpu_unavailable_help(secure: bool) -> String {
    if secure {
        "WebGPU is unavailable in this browser even though the page is a secure context: \
         use Chrome/Edge 113+ or Safari 26+ with hardware acceleration enabled \
         (see chrome://gpu); on a headless host launch Chrome with SwiftShader. \
         If this device has no WebGPU-capable browser, open the app in a desktop \
         Chrome/Edge 113+ with hardware acceleration instead."
            .to_string()
    } else {
        "WebGPU is unavailable because this page is not a secure context \
         (navigator.gpu is undefined): LAN IPs and hostnames are not secure contexts. \
         Open the app at http://localhost:8081 in a browser on the machine running \
         the server; from a phone or tablet on the LAN, serve the app over HTTPS \
         instead (localhost on the handset is the handset itself, not the server). \
         If the device browser cannot offer WebGPU at all, use a desktop Chrome/Edge \
         113+ with hardware acceleration."
            .to_string()
    }
}

/// Compute a 1.5x growth buffer capacity (at least `min_bytes`), rounded up to
/// WebGPU's 4-byte `COPY_BUFFER_ALIGNMENT` so `create_buffer` / `write_buffer` /
/// `set_index_buffer` never receive a non-4-byte-aligned size (e.g. odd triangle
/// counts where `12 * (2k+1) * 3 / 2` ends in `2 mod 4`).
pub fn align_copy_buffer_size(len: usize, min_bytes: usize) -> usize {
    let grown = len.saturating_mul(3) / 2;
    let base = grown.max(min_bytes);
    (base + 3) & !3
}

/// Chunked upload byte ranges for large GPU buffers (`mapped_at_creation: false`
/// + `queue.write_buffer`) so multi-tens-of-MB swept meshes never exceed Dawn's
/// `mappedAtCreation` staging ring limit.
pub fn chunk_upload_ranges(total_bytes: usize, chunk_bytes: usize) -> Vec<(usize, usize)> {
    let chunk = chunk_bytes.max(4);
    let mut out = Vec::new();
    let mut off = 0usize;
    while off < total_bytes {
        let end = (off + chunk).min(total_bytes);
        out.push((off, end));
        off = end;
    }
    out
}

#[cfg(test)]
mod webgpu_help_tests {
    use super::{align_copy_buffer_size, chunk_upload_ranges, webgpu_unavailable_help};

    #[test]
    fn align_copy_buffer_size_always_multiple_of_4() {
        // Odd triangle count: 171 * 12 = 2052 bytes -> 2052 * 3 / 2 = 3078 (2 mod 4!)
        // Must round up to 3080 (0 mod 4).
        assert_eq!(align_copy_buffer_size(2052, 2048), 3080);
        for len in [0usize, 1, 2, 3, 4, 12, 2048, 2052, 2060, 4096, 4100, 12348] {
            let cap = align_copy_buffer_size(len, 2048);
            assert_eq!(cap % 4, 0, "cap {cap} for len {len} must be 4-byte aligned");
            assert!(cap >= len && cap >= 2048);
        }
    }

    #[test]
    fn chunk_upload_ranges_covers_benchy_56mb_without_gaps() {
        const CHUNK: usize = 4 * 1024 * 1024;
        assert!(chunk_upload_ranges(0, CHUNK).is_empty());
        assert_eq!(chunk_upload_ranges(1024, CHUNK), vec![(0, 1024)]);
        assert_eq!(chunk_upload_ranges(CHUNK, CHUNK), vec![(0, CHUNK)]);
        let ranges = chunk_upload_ranges(56_613_760, CHUNK);
        assert_eq!(ranges.len(), 14);
        assert_eq!(ranges.first().copied(), Some((0, CHUNK)));
        assert_eq!(ranges.last().copied(), Some((13 * CHUNK, 56_613_760)));
        for w in ranges.windows(2) {
            assert_eq!(w[0].1, w[1].0, "chunks must be contiguous");
            assert_eq!(w[0].0 % 4, 0, "chunk offset must be 4-byte aligned");
        }
    }

    #[test]
    fn insecure_arm_names_localhost_fix() {
        let m = webgpu_unavailable_help(false);
        assert!(m.contains("http://localhost:8081"), "must name the fix: {m}");
        assert!(m.contains("navigator.gpu"), "must name the missing API: {m}");
        assert!(m.contains("HTTPS"), "must cover the remote-device remedy: {m}");
    }

    #[test]
    fn secure_arm_names_browser_support() {
        let m = webgpu_unavailable_help(true);
        assert!(m.contains("chrome://gpu"), "must point at diagnostics: {m}");
        assert!(m.contains("desktop"), "must offer the desktop remedy: {m}");
        assert!(!m.contains("localhost"), "must not blame the URL: {m}");
    }
}
