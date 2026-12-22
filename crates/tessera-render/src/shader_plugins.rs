//! Modular, plug-in WGSL shader composition for Slicer, Fast Photo, Render Photo,
//! and Post-Process modes.
//!
//! WGSL has no native `#include`, so shared surface/environment/noise/color modules
//! under `src/shaders/` are stitched at compile time via `concat!` (zero runtime
//! allocation, zero GPU overhead) for the default build plate, and dynamically via
//! [`compose_mode_wgsl`] when swapping [`BuildPlatePlugin`]s.

/// Shared procedural hash & 1D/3D noise functions (`hash22`, `hash31`, `noise1`, `noise3`, `noise3d`).
pub const COMMON_NOISE_WGSL: &str = include_str!("shaders/common_noise.wgsl");

/// Shared linear -> sRGB display encoding (`srgb_encode`).
pub const COLOR_DISPLAY_WGSL: &str = include_str!("shaders/color_display.wgsl");

/// Shared FDM bead geometry & world-space Nyquist normal helpers (`layer_shift_xy`, `is_horizontal_bead_role`, `resolve_bead_wall_normal`).
pub const BEAD_COMMON_WGSL: &str = include_str!("shaders/bead_common.wgsl");

/// Shared studio cyclorama backdrop & procedural environment IBL (`eval_studio_backdrop`, `eval_studio_env`).
pub const STUDIO_ENV_WGSL: &str = include_str!("shaders/studio_env.wgsl");

/// Default build plate plug-in: powder-coated textured PEI (2x2 bounded-jitter Voronoi).
pub const PLATE_PEI_WGSL: &str = include_str!("shaders/plate_pei.wgsl");

/// Alternate build plate plug-in: smooth satin PEI sheet.
pub const PLATE_SMOOTH_PEI_WGSL: &str = include_str!("shaders/plate_smooth_pei.wgsl");

/// Core mode transport shells (no duplicated noise, backdrop, sRGB, or PEI plate code).
const REALISTIC_V2_CORE_WGSL: &str = include_str!("realistic_v2.wgsl");
const PATHTRACE_V2_CORE_WGSL: &str = include_str!("pathtrace_v2.wgsl");
const POST_V2_CORE_WGSL: &str = include_str!("post_v2.wgsl");

/// Compile-time composed Shadow pass shader (`shadow_v2` + shared bead helpers).
pub const SHADOW_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/bead_common.wgsl"),
    "\n",
    include_str!("shadow_v2.wgsl"),
);

/// Compile-time composed G-Buffer pre-pass shader (`gbuffer_v2` + shared bead helpers).
pub const GBUFFER_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/bead_common.wgsl"),
    "\n",
    include_str!("gbuffer_v2.wgsl"),
);

/// Compile-time composed v1 Slicer PBR shader (`slicer_pbr` + shared color display).
pub const SLICER_PBR_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/color_display.wgsl"),
    "\n",
    include_str!("slicer_pbr.wgsl"),
);

/// Compile-time composed v1 HDR resolve shader (`tonemap` + shared color display).
pub const TONEMAP_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/color_display.wgsl"),
    "\n",
    include_str!("tonemap.wgsl"),
);

/// Compile-time composed v2 instanced bead shader (`bead_v2` + shared role albedo).
pub const BEAD_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("bead_v2.wgsl"),
    "\n",
    include_str!("shaders/role_albedo.wgsl"),
);

/// Compile-time composed v2 line/travel overlay shader (`line_v2` + shared role albedo).
pub const LINE_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("line_v2.wgsl"),
    "\n",
    include_str!("shaders/role_albedo.wgsl"),
);

/// Compile-time composed build-plate CAD shader (`plate_v2` + shared color display).
pub const PLATE_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/color_display.wgsl"),
    "\n",
    include_str!("plate_v2.wgsl"),
);

/// Compile-time composed Slicer / CAD shader (`swept_v2` + shared bead & color display).
pub const SWEPT_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/bead_common.wgsl"),
    "\n",
    include_str!("shaders/color_display.wgsl"),
    "\n",
    include_str!("swept_v2.wgsl"),
    "\n",
    include_str!("shaders/role_albedo.wgsl"),
);

/// Compile-time composed Fast Photo shader (`realistic_v2` + shared noise, color, studio env, textured PEI).
pub const REALISTIC_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/bead_common.wgsl"),
    "\n",
    include_str!("shaders/common_noise.wgsl"),
    "\n",
    include_str!("shaders/color_display.wgsl"),
    "\n",
    include_str!("realistic_v2.wgsl"),
    "\n",
    include_str!("shaders/studio_env.wgsl"),
    "\n",
    include_str!("shaders/plate_pei.wgsl"),
);

/// Compile-time composed Render Photo PT compute shader (`pathtrace_v2` + shared noise, studio env, textured PEI).
pub const PATHTRACE_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/common_noise.wgsl"),
    "\n",
    include_str!("pathtrace_v2.wgsl"),
    "\n",
    include_str!("shaders/studio_env.wgsl"),
    "\n",
    include_str!("shaders/plate_pei.wgsl"),
);

/// Compile-time composed HDR post-process shader (`post_v2` + shared color display).
pub const POST_V2_COMPOSED_WGSL: &str = concat!(
    include_str!("shaders/color_display.wgsl"),
    "\n",
    include_str!("post_v2.wgsl"),
);

/// Swappable build-plate shader plug-in shared by Fast Photo and Render Photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuildPlatePlugin {
    /// Powder-coated textured PEI on spring steel (default).
    TexturedPei,
    /// Smooth satin PEI sheet.
    SmoothPei,
}

impl BuildPlatePlugin {
    pub const fn wgsl_source(self) -> &'static str {
        match self {
            Self::TexturedPei => PLATE_PEI_WGSL,
            Self::SmoothPei => PLATE_SMOOTH_PEI_WGSL,
        }
    }
}

/// Render mode whose shader can be composed with plug-in modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderModeShader {
    Slicer,
    FastPhoto,
    RenderPhoto,
    PostProcess,
}

/// Compose a complete WGSL module for `mode` using the requested `plate` plug-in.
/// Both Fast Photo and Render Photo automatically share the exact same build plate,
/// studio environment, and procedural noise code.
pub fn compose_mode_wgsl(mode: RenderModeShader, plate: BuildPlatePlugin) -> String {
    let parts: &[&str] = match mode {
        RenderModeShader::Slicer => return crate::defects::composed_swept_v2_wgsl(),
        RenderModeShader::PostProcess => &[COLOR_DISPLAY_WGSL, POST_V2_CORE_WGSL],
        RenderModeShader::FastPhoto => &[
            BEAD_COMMON_WGSL,
            COMMON_NOISE_WGSL,
            COLOR_DISPLAY_WGSL,
            REALISTIC_V2_CORE_WGSL,
            STUDIO_ENV_WGSL,
            plate.wgsl_source(),
        ],
        RenderModeShader::RenderPhoto => &[
            COMMON_NOISE_WGSL,
            PATHTRACE_V2_CORE_WGSL,
            STUDIO_ENV_WGSL,
            plate.wgsl_source(),
        ],
    };
    let cap: usize = parts.iter().map(|s| s.len() + 1).sum();
    let mut out = String::with_capacity(cap);
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn validate_wgsl(name: &str, src: &str) {
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("WGSL parse failed for {name}: {}", e.emit_to_string(src)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("WGSL validation failed for {name}: {e}"));
    }

    #[test]
    fn all_composed_modes_and_plate_plugins_validate_in_naga() {
        validate_wgsl("slicer_composed", &compose_mode_wgsl(RenderModeShader::Slicer, BuildPlatePlugin::TexturedPei));
        validate_wgsl("post_composed", POST_V2_COMPOSED_WGSL);
        validate_wgsl("fast_photo_textured_pei", REALISTIC_V2_COMPOSED_WGSL);
        validate_wgsl("render_photo_textured_pei", PATHTRACE_V2_COMPOSED_WGSL);

        // Verify runtime plug-in swapping across modes validates cleanly in Naga
        for mode in [RenderModeShader::FastPhoto, RenderModeShader::RenderPhoto] {
            for plate in [BuildPlatePlugin::TexturedPei, BuildPlatePlugin::SmoothPei] {
                let src = compose_mode_wgsl(mode, plate);
                validate_wgsl(&format!("{mode:?}_{plate:?}"), &src);
            }
        }
    }
}
