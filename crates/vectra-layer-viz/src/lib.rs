//! vectra-layer-viz: per-layer print-progress viewer.
//!
//! Reuses the `tessera-render` 3D pipeline (instanced swept tubes) with one
//! layer per panel and 1-2 panels via `set_viewport`. Playback is purely
//! time-based: a shared slider maps to (layer, segment) and the drawn
//! instance count + a nozzle marker instance visualize line position.
//!
//! Zero new external crates, zero JS app logic, zero assets.

pub mod camera;
pub mod flatten;
pub mod model;
pub mod nozzle;
pub mod viz;

#[cfg(target_arch = "wasm32")]
pub mod web;

/// Help text for a browser that exposes no WebGPU. Pure and host-tested:
/// the only wasm-only inputs (presence of `navigator.gpu`, secure-context)
/// are precomputed by the caller in `web::viz_init_gpu`. The insecure arm
/// names the exact fix (LAN IPs/hostnames are not secure contexts); the
/// secure arm points at browser support instead of the URL.
pub fn webgpu_unavailable_help(secure: bool) -> String {
    if secure {
        "WebGPU is unavailable in this browser even though the page is a secure context: \
         use Chrome/Edge 113+ or Safari 26+ with hardware acceleration enabled \
         (see chrome://gpu); on a headless host launch Chrome with SwiftShader. \
         The 2D fallback viewer remains at /viewer/."
            .to_string()
    } else {
        "WebGPU is unavailable because this page is not a secure context \
         (navigator.gpu is undefined): open the app at http://localhost:8081 \
         instead of a LAN IP or hostname. The 2D fallback viewer remains at /viewer/."
            .to_string()
    }
}

#[cfg(test)]
mod webgpu_help_tests {
    use super::webgpu_unavailable_help;

    #[test]
    fn insecure_arm_names_localhost_fix() {
        let m = webgpu_unavailable_help(false);
        assert!(m.contains("http://localhost:8081"), "must name the fix: {m}");
        assert!(m.contains("navigator.gpu"), "must name the missing API: {m}");
        assert!(m.contains("/viewer/"), "must offer the fallback: {m}");
    }

    #[test]
    fn secure_arm_names_browser_support() {
        let m = webgpu_unavailable_help(true);
        assert!(m.contains("chrome://gpu"), "must point at diagnostics: {m}");
        assert!(m.contains("/viewer/"), "must offer the fallback: {m}");
        assert!(!m.contains("localhost"), "must not blame the URL: {m}");
    }
}
