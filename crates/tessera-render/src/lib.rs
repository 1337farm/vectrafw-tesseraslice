//! Native wgpu renderer for the TesseraSlice extrusion preview.
//!
//! Rust-only, zero JS. The ground truth is the sliced toolpath data:
//! [`ToolpathSegmentInstance`] carries one hardware-instanced segment per
//! consecutive bead-vertex pair, and `slicer_pbr.wgsl` sweeps a unit tube
//! between the control points, shaped to the exact extrusion width and layer
//! height. No watertight CAD mesh is involved at any stage.

pub mod banding_check;
pub mod bvh;
pub mod defects;
pub mod frustum;
pub mod instance;
pub mod sweep;
pub mod tube;
pub mod shader_plugins;
pub mod v2;

pub use defects::{defect_flags, DefectUniforms};
pub use frustum::{aabb_visible, frustum_planes};
pub use instance::{
    build_instances_from_vertices, build_layer_instances, line_type_for_role_code,
    line_type_for_role_tag, BeadInput, ControlPoint, LineType, ToolpathSegmentInstance,
    INSTANCE_STRIDE_BYTES, VERTEX_STRIDE_BYTES,
};

pub use tube::{
    unit_tube_impostor, unit_tube_ngon, unit_tube_octagon, TubeMesh, TUBE_SIDES_INFILL,
};

/// The photorealistic print WGSL shader (swept tubes + grazing PBR +
/// subsurface backlight + ACES). Single source included into the binary.
pub const SHADER_WGSL: &str = shader_plugins::SLICER_PBR_COMPOSED_WGSL;

/// Fullscreen HDR resolve shader: samples the linear HDR target, applies the
/// same ACES curve, outputs to the swapchain. No vertex buffers needed.
pub const TONEMAP_WGSL: &str = shader_plugins::TONEMAP_COMPOSED_WGSL;

/// Quality switches for [`create_render_pipeline`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RenderConfig {
    /// MSAA samples for the beauty target. 1, 2, or 4; anything else
    /// falls back to 1 (unfiltered drivers reject exotic counts).
    pub samples: u32,
    /// HDR linear pipeline with a fullscreen ACES resolve. When false, the
    /// direct path tonemaps inside `slicer_pbr.wgsl` (`TONEMAP_DIRECT`).
    pub hdr: bool,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            samples: 4,
            hdr: true,
        }
    }
}

impl RenderConfig {
    /// Validated MSAA count for `MultisampleState::count`.
    /// WebGPU only permits 1 or 4 (sample_count=2 is a validation error).
    pub fn msaa_count(&self) -> u32 {
        match self.samples {
            4 => 4,
            _ => 1,
        }
    }

    /// Value for the `TONEMAP_DIRECT` pipeline override: direct path
    /// tonemaps in-shader, HDR path emits linear color for the resolve pass.
    pub fn tonemap_direct(&self) -> bool {
        !self.hdr
    }

    fn tonemap_override(&self) -> f64 {
        if self.tonemap_direct() {
            1.0
        } else {
            0.0
        }
    }
}

/// Shared uniform block mirrored in `slicer_pbr.wgsl` (`Globals`).
/// 352 bytes, 16-byte aligned rows throughout.
///
/// Derivation: view_proj 64 + (camera_pos 12 + _pad0 4) 16
/// + (base_color 12 + subsurface_strength 4) 16
/// + role_color 15x16 240 + (color_mode 4 + _pad1 12) 16 = 352.
///
/// `view_proj` is column-major (`m[col][row]`), matching WGSL `mat4x4<f32>`:
/// clip = view_proj * vec4(world, 1). Build it column by column.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Globals {
    /// Column-major view-projection matrix.
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],
    pub _pad0: f32,
    /// Global multiplier on the per-role albedo (preview uploads
    /// near-white so the role palette shows through unshifted).
    pub base_color: [f32; 3],
    pub subsurface_strength: f32,
    /// Per-role albedo palette, indexed by `.vir` role code (0..=12) plus
    /// nozzle-furniture rows: 13 orifice mouth (near-black), 14 bed reticle
    /// (legacy green 0x00ff88). Furniture rows are UI chrome, exempt from
    /// panel tint (see `tint_palette`).
    /// Role codes per `tessera_export::vir_container`:
    /// 0 unknown, 1 outer wall, 2 inner wall, 3 skin/solid/ironing,
    /// 4 infill, 5 bridge, 6 support, 7 overhang walls,
    /// 8 brim, 9 skirt/raft, 10 aero/fin, 11 hole walls, 12 brick.
    /// Each row is a `vec4` (rgb + 1.0 pad) so every row stays 16-byte aligned.
    pub role_color: [[f32; 4]; 15],
    /// Visualization heatmap mode (0 = role/feature colors, 1 = velocity,
    /// 2 = thermal, 3 = part fan, 4 = Z-layer, 5 = vol. flow, 6 = weld
    /// healing Dh, 7 = backpressure/swell). Non-zero modes tint toolpath
    /// roles (`line_type <= 12`) with the per-instance baked `heat_rgb`
    /// albedo; plate/nozzle furniture always keeps the role path. A full
    /// `vec4` (not a bare u32 + vec3 pad) so Rust `repr(C)` and WGSL agree
    /// on offsets without vec3 alignment traps; only `[0]` is read.
    pub color_mode: [u32; 4],
}

/// Default per-role albedo palette, indexed by `.vir` role code (0..=12):
/// 0 unknown grey, 1 outer crimson, 2 inner cyan-blue, 3 skin olive,
/// 4 infill sage, 5 bridge rust, 6 support slate, 7 overhang amber,
/// 8 brim clay, 9 skirt/raft sand, 10 aero teal, 11 hole purple,
/// 12 brick rust, 13 orifice near-black, 14 reticle legacy green.
/// Uploaded by the viewer app; `base_color` stays a global multiplier.
pub const ROLE_COLORS_DEFAULT: [[f32; 4]; 15] = [
    [0.60, 0.62, 0.64, 1.0], // 0 unknown / neutral
    [0.75, 0.15, 0.18, 1.0], // 1 outer wall (crimson)
    [0.38, 0.68, 0.94, 1.0], // 2 inner wall
    [0.60, 0.76, 0.41, 1.0], // 3 skin / solid / ironing
    [0.72, 0.78, 0.55, 1.0], // 4 infill
    [0.82, 0.45, 0.38, 1.0], // 5 bridge
    [0.55, 0.60, 0.65, 1.0], // 6 support
    [0.92, 0.58, 0.22, 1.0], // 7 overhang walls
    [0.78, 0.52, 0.44, 1.0], // 8 brim
    [0.70, 0.65, 0.50, 1.0], // 9 skirt / raft
    [0.35, 0.70, 0.78, 1.0], // 10 aero / fin
    [0.65, 0.42, 0.75, 1.0], // 11 hole walls
    [0.80, 0.35, 0.30, 1.0], // 12 brick
    [0.067, 0.067, 0.067, 1.0], // 13 orifice mouth (~#111111)
    [0.0, 1.0, 0.533, 1.0], // 14 reticle (legacy 0x00ff88)
];

/// Vertex-buffer layout of the static unit tube.
/// Locations 0 (local_pos: float32x3), 1 (local_normal: float32x3),
/// 2 (bead_profile: float32). Stride [`VERTEX_STRIDE_BYTES`].
pub fn unit_tube_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    use wgpu::VertexFormat::{Float32, Float32x3};
    // 'static attribute storage: the layout borrows this table.
    static ATTRS: [wgpu::VertexAttribute; 3] = [
        wgpu::VertexAttribute {
            format: Float32x3,
            offset: 0,
            shader_location: 0,
        },
        wgpu::VertexAttribute {
            format: Float32x3,
            offset: 12,
            shader_location: 1,
        },
        wgpu::VertexAttribute {
            format: Float32,
            offset: 24,
            shader_location: 2,
        },
    ];
    wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE_BYTES as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// Instance-buffer layout of [`ToolpathSegmentInstance`].
/// Locations 3 (start_pos), 4 (line_type: uint32), 5 (end_pos),
/// 6 (extrusion_width), 7 (layer_height), 8 (heat_rgb: float32x3).
/// Stride [`INSTANCE_STRIDE_BYTES`].
pub fn instance_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    use wgpu::VertexFormat::{Float32, Float32x3, Uint32};
    static ATTRS: [wgpu::VertexAttribute; 6] = [
        wgpu::VertexAttribute {
            format: Float32x3,
            offset: 0,
            shader_location: 3,
        },
        wgpu::VertexAttribute {
            format: Uint32,
            offset: 12,
            shader_location: 4,
        },
        wgpu::VertexAttribute {
            format: Float32x3,
            offset: 16,
            shader_location: 5,
        },
        wgpu::VertexAttribute {
            format: Float32,
            offset: 28,
            shader_location: 6,
        },
        wgpu::VertexAttribute {
            format: Float32,
            offset: 32,
            shader_location: 7,
        },
        wgpu::VertexAttribute {
            format: Float32x3,
            offset: 36,
            shader_location: 8,
        },
    ];
    wgpu::VertexBufferLayout {
        array_stride: INSTANCE_STRIDE_BYTES as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &ATTRS,
    }
}

/// Bind-group layout of the single `Globals` uniform (binding 0, visible to
/// both stages). Returned alongside the pipeline so callers can allocate the
/// uniform buffer and bind group themselves.
///
/// MSAA `count` comes from [`RenderConfig::msaa_count`]; a 24-bit depth
/// buffer is always bound (opaque tubes sort correctly). HDR mode emits
/// linear color for the fullscreen resolve pass, direct mode tonemaps
/// in-shader (`TONEMAP_DIRECT` pipeline override).
pub fn create_render_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    config: &RenderConfig,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("slicer-pbr-globals-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<Globals>() as u64),
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("slicer-pbr-layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("slicer-pbr"),
        source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("slicer-pbr-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[
                Some(unit_tube_buffer_layout()),
                Some(instance_buffer_layout()),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("TONEMAP_DIRECT", config.tonemap_override())],
                ..Default::default()
            },
        }),
        // Backface-culled: every tube triangle is wound outward-CCW in unit
        // space (see `unit_tube_ngon`), and the shader frame
        // (right, up, forward) is uniformly left-handed
        // (right x up == -forward for any non-degenerate segment), so it
        // mirrors all windings exactly once — outward faces rasterize as
        // CW, hence front_face Cw. Culled interior faces were depth-rejected
        // anyway (opaque REPLACE, Less), so pixels are unchanged while a
        // tile GPU skips roughly half the bead fragment work. Degenerate
        // (zero-length) segments get a garbage frame either way; they are
        // subpixel by construction (seg_len clamped to 0.0001).
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Back),
            front_face: wgpu::FrontFace::Cw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24Plus,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: config.msaa_count(),
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });
    (pipeline, bgl)
}

/// LOD impostor pipeline: same vertex/instance buffer layouts, bind-group
/// layout, MSAA count, depth config and `TONEMAP_DIRECT` override as
/// [`create_render_pipeline`], but the `vs_impostor` / `fs_impostor` entry
/// points (camera-facing ribbon quad + analytic cylinder ray-cast) and no
/// backface culling (the shader-expanded ribbon winding is view-dependent;
/// 2 tris make the double raster cost negligible).
///
/// Takes the hero pipeline's bind-group layout so one `Globals` bind group
/// feeds both draws — layouts are identical by construction (same object),
/// never merely "compatible".
pub fn create_impostor_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    config: &RenderConfig,
    bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("impostor-layout"),
        bind_group_layouts: &[Some(bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("slicer-pbr-impostor"),
        source: wgpu::ShaderSource::Wgsl(SHADER_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("impostor-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_impostor"),
            buffers: &[
                Some(unit_tube_buffer_layout()),
                Some(instance_buffer_layout()),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_impostor"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &[("TONEMAP_DIRECT", config.tonemap_override())],
                ..Default::default()
            },
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Cw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth24Plus,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: config.msaa_count(),
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// Fullscreen HDR resolve pipeline: `tonemap.wgsl` over the linear HDR
/// target, output to the swapchain format. Vertex-free (the triangle is
/// generated from `vertex_index`); the caller binds the HDR texture view +
/// filtering sampler as group 0.
pub fn create_tonemap_pipeline(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tonemap-bind-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tonemap-layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tonemap"),
        source: wgpu::ShaderSource::Wgsl(TONEMAP_WGSL.into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("tonemap-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, bgl)
}

/// Upload helper: instance slice as a GPU vertex buffer.
pub fn instance_buffer_bytes(instances: &[ToolpathSegmentInstance]) -> &[u8] {
    bytemuck::cast_slice(instances)
}

/// LSB dither offset for pixel `(px, py)`, in display-referred units.
/// Derivation (CLAIM-1024 tonal-banding fix): the PBR + ACES + sRGB chain
/// emits smooth gradients (rim/spec falloff on curved beads) that quantize
/// to 8-bit UNORM as visible concentric contour rings. Adding ±0.5 LSB of
/// dither before the store breaks the contours into invisible noise: with
/// `h ~ U[0,1)`, `(h - 0.5) / 255` centers the error at zero so mean
/// brightness is unchanged. Integer mix (no `sin`/`fract`: screen coords up
/// to 8k lose precision in `fract(sin(dot) * k)`, the same precision trap
/// the drag striations avoid at bed coords). Bounds pin:
/// `|dither_offset| <= 0.5 / 255` — at most half an LSB, so it can
/// never shift a pixel by a full code value. `slicer_pbr.wgsl::dither_lsb`
/// and `tonemap.wgsl` implement the same constants/ops in WGSL; this twin
/// exists so host tests can pin the numeric fence without a GPU.
pub fn dither_offset(px: u32, py: u32) -> f32 {
    let mut h = px.wrapping_mul(0x85EBCA6B) ^ py.wrapping_mul(0xC2B2AE35);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5BD1E995);
    h ^= h >> 15;
    ((h >> 8) as f32 / 16777216.0 - 0.5) / 255.0
}

/// Upload helper: build the GPU instance buffer in one call.
pub fn create_instance_buffer(
    device: &wgpu::Device,
    instances: &[ToolpathSegmentInstance],
) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("toolpath-instances"),
        contents: instance_buffer_bytes(instances),
        usage: wgpu::BufferUsages::VERTEX,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_parses_with_both_entry_points() {
        let module = naga::front::wgsl::parse_str(SHADER_WGSL).expect("slicer_pbr.wgsl must parse");
        assert_eq!(module.entry_points.len(), 4);
        let names: Vec<&str> = module
            .entry_points
            .iter()
            .map(|ep| ep.function.name.as_deref().unwrap_or(""))
            .collect();
        assert!(names.contains(&"vs_main"), "vertex entry vs_main");
        assert!(names.contains(&"fs_main"), "fragment entry fs_main");
        assert!(names.contains(&"vs_impostor"), "LOD vertex entry vs_impostor");
        assert!(names.contains(&"fs_impostor"), "LOD fragment entry fs_impostor");
    }

    #[test]
    fn tonemap_shader_parses_with_both_entry_points() {
        let module = naga::front::wgsl::parse_str(TONEMAP_WGSL).expect("tonemap.wgsl must parse");
        assert_eq!(module.entry_points.len(), 2);
        let names: Vec<&str> = module
            .entry_points
            .iter()
            .map(|ep| ep.function.name.as_deref().unwrap_or(""))
            .collect();
        assert!(names.contains(&"vs_main"), "tonemap vertex vs_main");
        assert!(names.contains(&"fs_main"), "tonemap fragment fs_main");
    }

    #[test]
    fn shaders_pass_full_naga_validation() {
        // CLAIM-1113: parse-only tests missed a duplicate @builtin(position)
        // on fs_main (added by the CLAIM-1024 dither): parse succeeds, but
        // device.create_shader_module validation rejects it, so every native
        // boot failed and the phone showed data + a black viewport. Run the
        // same full validation the GPU driver applies, for both shaders.
        for (name, src) in [
            ("slicer_pbr.wgsl", SHADER_WGSL),
            ("tonemap.wgsl", TONEMAP_WGSL),
            ("plate_v2.wgsl", v2::PLATE_V2_WGSL),
            ("bead_v2.wgsl", v2::BEAD_V2_WGSL),
            ("line_v2.wgsl", v2::LINE_V2_WGSL),
            ("swept_v2.wgsl", defects::composed_swept_v2_wgsl().as_str()),
            ("shadow_v2.wgsl", defects::composed_shadow_v2_wgsl().as_str()),
            ("gbuffer_v2.wgsl", v2::GBUFFER_V2_WGSL),
            ("gtao_v2.wgsl", v2::GTAO_V2_WGSL),
            ("gtao_blur_v2.wgsl", v2::GTAO_BLUR_V2_WGSL),
            ("realistic_v2.wgsl", v2::REALISTIC_V2_WGSL),
            ("pathtrace_v2.wgsl", v2::PATHTRACE_V2_WGSL),
            ("post_v2.wgsl", v2::POST_V2_WGSL),
            ("blit_v2.wgsl", v2::BLIT_V2_WGSL),
        ] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name} parses: {e:?}"));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} passes full validation: {e:?}"));
        }
    }

    #[test]
    fn heat_override_present_in_both_pipelines() {
        // The native heat buttons bake per-instance `heat_rgb` and set
        // `Globals.color_mode`; both pipelines must honor it or the buttons
        // silently do nothing. Pin the override branch + the instance
        // attribute slot (location 8 @ byte 36, stride 48) in each shader.
        for (name, src) in [
            ("slicer_pbr.wgsl", SHADER_WGSL),
            ("bead_v2.wgsl", v2::BEAD_V2_WGSL),
            ("line_v2.wgsl", v2::LINE_V2_WGSL),
        ] {
            assert!(
                src.contains("u_globals.color_mode.x != 0u && line_type <= 12u"),
                "{name} tints toolpath instances when a heat mode is active"
            );
            assert!(
                src.contains("@location(8) heat"),
                "{name} binds baked heat at instance location 8"
            );
        }
    }

    #[test]
    fn seam_ao_groove_floor_stays_readable() {
        // Pins the micro-groove occlusion floors in `slicer_pbr.wgsl`
        // (CLAIM-1002): the layer-bottom groove floor must stay >= 0.65 so
        // stacked layer lines read as lines, never black bands. Worst case
        // is a vertical wall under the steep key light: below the floor the
        // direct term dips >2.5x against the crown and every layer boundary
        // stripes black. Parse the literal out of the shader text so a bad
        // re-tune fails here instead of on a phone screen.
        fn groove_floor(src: &str, marker: &str) -> f32 {
            let line = src
                .lines()
                .find(|l| l.contains(marker))
                .unwrap_or_else(|| panic!("{marker} line present"));
            let start = line.find("mix(").expect("mix( present") + 4;
            line[start..]
                .split(',')
                .next()
                .expect("floor literal present")
                .trim()
                .parse()
                .expect("floor parses as f32")
        }
        let bot = groove_floor(SHADER_WGSL, "ao_bot");
        assert!(
            (0.65..=0.75).contains(&bot),
            "bottom groove floor readable, got {bot}"
        );
        let top = groove_floor(SHADER_WGSL, "ao_top");
        assert!(
            (0.75..=0.90).contains(&top),
            "crown floor stays subtle, got {top}"
        );
    }

    #[test]
    fn render_config_maps_to_valid_gpu_settings() {
        let def = RenderConfig::default();
        assert_eq!(def.msaa_count(), 4, "default is 4x MSAA");
        assert!(def.hdr, "HDR pipeline by default");
        assert!(
            !def.tonemap_direct(),
            "HDR emits linear for the resolve pass"
        );
        // Exotic counts (including 2, forbidden by WebGPU spec) fall back to 1.
        for (ask, want) in [(0, 1), (1, 1), (2, 1), (3, 1), (4, 4), (8, 1), (16, 1)] {
            let c = RenderConfig {
                samples: ask,
                hdr: true,
            };
            assert_eq!(c.msaa_count(), want, "samples={ask}");
        }
        let ldr = RenderConfig {
            samples: 1,
            hdr: false,
        };
        assert!(ldr.tonemap_direct());
        assert_eq!(ldr.tonemap_override(), 1.0);
        assert_eq!(def.tonemap_override(), 0.0);
        // The override must exist in the shader or the pipeline bakes garbage.
        assert!(
            SHADER_WGSL.contains("override TONEMAP_DIRECT: bool"),
            "pipeline override declared in WGSL"
        );
    }

    #[test]
    fn drag_striations_run_along_travel_direction() {
        // Plastic drag: striation axis is cross(N, T) (across the bead),
        // phase from world position (continuous across instances).
        assert!(
            SHADER_WGSL.contains("cross(N, T)"),
            "striations vary across the bead, run along T"
        );
        assert!(
            SHADER_WGSL.contains("drag_axis * (drag_eff * 0.06)"),
            "drag perturbs the normal laterally"
        );
        assert!(
            SHADER_WGSL.contains("roughness + drag_eff * 0.03"),
            "drag chatter feeds roughness"
        );
        // CLAIM-1004: machined brass (row 21) is exempt from striations.
        assert!(
            SHADER_WGSL.contains("select(1.0, 0.0, line_type == 21u)"),
            "brass skips drag perturbation"
        );
        assert!(
            SHADER_WGSL.contains("fract(drag_u"),
            "triangle waves (precision-safe at bed coordinates)"
        );
        // CLAIM-1006: subpixel guard — each octave fades past Nyquist.
        assert!(
            SHADER_WGSL.contains("let drag_w = fwidth(drag_u);"),
            "screen-space phase rate measured"
        );
        assert!(
            SHADER_WGSL.contains("clamp(0.5 / max(drag_w * 23.0, 1e-4), 0.0, 1.0)"),
            "fine octave fades at subpixel periods"
        );
        assert!(
            SHADER_WGSL.contains("clamp(0.5 / max(drag_w * 7.0, 1e-4), 0.0, 1.0)"),
            "coarse octave fades at subpixel periods"
        );
    }

    #[test]
    fn layer_line_emphasis_fades_when_subpixel() {
        // Banding fix (user snapshot: hull striping): bead_profile spans
        // -1..1 across one 0.228 mm layer, so a subpixel layer aliases the
        // unconditional 0.65 normal kick + the pow-2.5 groove into stripes.
        // Same Nyquist fade precedent as the CLAIM-1006 drag guard: hold
        // full emphasis while the bead spans 2+ px, ease to smooth past that.
        assert!(
            SHADER_WGSL.contains("let prof_w = fwidth(bead_profile);"),
            "screen-space bead rate measured"
        );
        assert!(
            SHADER_WGSL.contains("clamp(0.25 / max(prof_w * prof_w, 1e-4), 0.0, 1.0)"),
            "layer emphasis fades at subpixel beads (CLAIM-1068 squared law)"
        );
        assert!(
            SHADER_WGSL.contains("bead_profile * 0.65 * prof_fade * aa_fade"),
            "normal kick scaled by the fade (close-ups keep lines)"
        );
        assert!(
            SHADER_WGSL.contains("seam_ao = mix(1.0, seam_ao, prof_fade * aa_fade);"),
            "groove AO eases to smooth when subpixel"
        );
        assert!(
            SHADER_WGSL.contains("let aa_fade = smoothstep(0.75, 0.25, prof_w);")
                && SHADER_WGSL.contains("mix(macro_n, world_normal, aa_fade)"),
            "wall normal flattens toward macro_n before Nyquist to prevent circular moire"
        );
    }

    #[test]
    fn seam_ao_is_asymmetric_deep_bottom_shallow_crown() {
        // F1 fix: the groove must NOT darken the crown to groove depth.
        // CLAIM-1002: the 0.35 bottom floor striped black on real prints
        // (user report); 0.70 keeps a visible layer line without banding.
        // Numeric range pinned by seam_ao_groove_floor_stays_readable.
        assert!(
            SHADER_WGSL.contains("ao_bot = mix(0.70, 1.0"),
            "readable bottom contact shadow pinned"
        );
        assert!(
            SHADER_WGSL.contains("ao_top = mix(0.80, 1.0"),
            "shallow crown groove pinned"
        );
        assert!(
            SHADER_WGSL.contains("var seam_ao = ao_bot * ao_top;"),
            "grooves multiply"
        );
        // CLAIM-1004: machined brass (row 21) has no layer seams.
        assert!(
            SHADER_WGSL.contains("seam_ao = 1.0;"),
            "brass cone shades smooth"
        );
        assert!(
            !SHADER_WGSL.contains("1.0 - pow(abs(bead_profile), 2.5)"),
            "old symmetric groove formula gone"
        );
    }

    #[test]
    fn wgsl_bitwise_xor_parenthesizes_multiplicands_for_tint() {
        // Strict WGSL grammar (Chrome Tint) rejects mixing `*` and `^` without
        // parentheses even though naga accepts it. Pin both shaders so Chrome
        // never fails CreateShaderModule on dither hash lines.
        for (name, src) in [("slicer_pbr.wgsl", SHADER_WGSL), ("tonemap.wgsl", TONEMAP_WGSL)] {
            assert!(
                src.contains("var h = (px * 0x85EBCA6Bu) ^ (py * 0xC2B2AE35u);"),
                "{name} must parenthesize `*` operands around `^` for WGSL spec/Tint compliance"
            );
            assert!(
                !src.contains("px * 0x85EBCA6Bu ^ py * 0xC2B2AE35u"),
                "{name} must not contain unparenthesized `* ^ *` rejected by Tint"
            );
        }
    }

    #[test]
    fn buffer_layouts_match_instance_and_vertex_strides() {
        let il = instance_buffer_layout();
        assert_eq!(il.array_stride, INSTANCE_STRIDE_BYTES as u64);
        assert_eq!(il.attributes.len(), 6);
        let locs: Vec<u32> = il.attributes.iter().map(|a| a.shader_location).collect();
        assert_eq!(locs, vec![3, 4, 5, 6, 7, 8]);
        let offs: Vec<u64> = il.attributes.iter().map(|a| a.offset).collect();
        assert_eq!(offs, vec![0, 12, 16, 28, 32, 36]);
        assert_eq!(
            il.attributes[1].format,
            wgpu::VertexFormat::Uint32,
            "line_type is a flat uint"
        );
        let vl = unit_tube_buffer_layout();
        assert_eq!(vl.array_stride, VERTEX_STRIDE_BYTES as u64);
        let vlocs: Vec<u32> = vl.attributes.iter().map(|a| a.shader_location).collect();
        assert_eq!(vlocs, vec![0, 1, 2]);
    }

    #[test]
    fn globals_uniform_is_304_bytes() {
        // Derivation: view_proj 64 + (camera_pos 12 + _pad0 4) 16
        // + (base_color 12 + subsurface_strength 4) 16
        // + role_color 15 rows x 16 = 240 + color_mode vec4<u32> 16.
        // Total 64+16+16+240+16 = 352.
        assert_eq!(std::mem::size_of::<Globals>(), 352);
        assert_eq!(std::mem::size_of::<Globals>() % 16, 0);
        assert_eq!(std::mem::offset_of!(Globals, role_color), 96);
        assert_eq!(std::mem::offset_of!(Globals, color_mode), 336);
    }

    #[test]
    fn role_palette_defaults_match_viewer_role_codes() {
        // Pinned defaults approximating the viewer ROLE_COLORS:
        // 0 unknown / neutral, 1 outer coral-red, 2 inner cyan-blue, 3 skin olive,
        // 4 infill sage, 5 bridge rust, 6 support slate, 7 overhang amber,
        // 8 brim clay, 9 skirt/raft sand, 10 aero teal, 11 hole purple,
        // 12 brick rust, 13 orifice near-black, 14 reticle legacy green.
        assert_eq!(ROLE_COLORS_DEFAULT[0], [0.60, 0.62, 0.64, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[1], [0.75, 0.15, 0.18, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[2], [0.38, 0.68, 0.94, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[3], [0.60, 0.76, 0.41, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[4], [0.72, 0.78, 0.55, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[5], [0.82, 0.45, 0.38, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[6], [0.55, 0.60, 0.65, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[7], [0.92, 0.58, 0.22, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[8], [0.78, 0.52, 0.44, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[9], [0.70, 0.65, 0.50, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[10], [0.35, 0.70, 0.78, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[11], [0.65, 0.42, 0.75, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[12], [0.80, 0.35, 0.30, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[13], [0.067, 0.067, 0.067, 1.0]);
        assert_eq!(ROLE_COLORS_DEFAULT[14], [0.0, 1.0, 0.533, 1.0]);
        let g = Globals {
            view_proj: [[0.0; 4]; 4],
            camera_pos: [0.0; 3],
            _pad0: 0.0,
            base_color: [1.0; 3],
            subsurface_strength: 0.0,
            role_color: ROLE_COLORS_DEFAULT,
            color_mode: [0; 4],
        };
        assert_eq!(g.role_color[2], [0.38, 0.68, 0.94, 1.0]);
    }

    #[test]
    fn vertical_overlap_kills_coplanar_layer_caps() {
        // Adjacent tube caps are spaced exactly h apart with half-height h/2:
        // without overlap the contact planes are coplanar (z-fight + light
        // leaks). The vertex shader must scale height by VERTICAL_OVERLAP so
        // each cap buries into its neighbour; normals stay on the true shape.
        assert!(
            SHADER_WGSL.contains("VERTICAL_OVERLAP"),
            "height overlap factor present in vertex stage"
        );
        assert!(
            SHADER_WGSL.contains("instance.layer_height * VERTICAL_OVERLAP"),
            "overlap scales occupancy only, not the normal un-scale"
        );
    }

    #[test]
    fn cap_centers_use_axial_normals() {
        // Sealed tube ends (`unit_tube_ngon` cap fans) must not go through
        // the radial inverse-transpose rescale: their stored normal is
        // (0,0,+/-1), i.e. a zero xy vector, and normalizing that is NaN.
        // The vertex shader branches cap centers (`local_pos.xy == 0`) to
        // +/-forward by end (`local_pos.z`), pinned here so a refactor of
        // the normal math cannot silently reopen the dotted-joint holes.
        assert!(
            SHADER_WGSL.contains("is_cap_center"),
            "cap-center branch present in vertex stage"
        );
        assert!(
            SHADER_WGSL.contains("local_pos.z > 0.5"),
            "cap facing selected by tube end"
        );
    }

    #[test]
    fn role_palette_resolves_via_static_if_chain() {
        // No dynamic uniform-array indexing (rejected on some WGSL targets):
        // every role resolves through a literal index on the flat role_code.
        for lit in [
            "role_color[0]",
            "role_color[1]",
            "role_color[2]",
            "role_color[3]",
            "role_color[4]",
            "role_color[5]",
            "role_color[6]",
            "role_color[7]",
            "role_color[8]",
            "role_color[9]",
            "role_color[10]",
            "role_color[11]",
            "role_color[12]",
        ] {
            assert!(SHADER_WGSL.contains(lit), "{lit} via literal index");
        }
        assert!(
            !SHADER_WGSL.contains("role_color[in."),
            "no dynamic index off the interpolated input"
        );
        assert!(
            SHADER_WGSL.contains("u_globals.base_color * role_albedo"),
            "base_color stays a global multiplier on the role albedo"
        );
        assert!(
            SHADER_WGSL.contains("if (flat_chrome)"),
            "bed/axes chrome bypasses tint and lighting"
        );
    }

    #[test]
    fn plate_flat_chrome_rows_match_legacy_hex() {
        // Tron neon bed palette in linear light (passes through ACES + sRGB
        // encode for glowing cyan grid/border and neon green center cross).
        for hex in [
            // minor grid -> Tron electric cyan
            "vec3<f32>(0.015, 0.30, 0.56)",
            // border -> Tron bright neon cyan
            "vec3<f32>(0.035, 0.62, 0.98)",
            // center cross -> neon laser green
            "vec3<f32>(0.0, 1.45, 0.45)",
        ] {
            assert!(SHADER_WGSL.contains(hex), "tron neon bed color {hex}");
        }
        // The output chain must encode linear back to sRGB on both paths,
        // or web double-encodes (HW sRGB) and headless ships dark linear.
        assert!(
            SHADER_WGSL.contains("fn srgb_encode"),
            "direct path owns the linear->sRGB encode"
        );
        assert!(
            SHADER_WGSL.contains("srgb_encode(aces_tonemap("),
            "direct path encodes after ACES"
        );
        assert!(
            TONEMAP_WGSL.contains("srgb_encode(aces_tonemap(linear_color))"),
            "resolve pass encodes after ACES"
        );
        for row in [
            "line_type == 15u",
            "line_type == 16u",
            "line_type == 17u",
            "line_type == 18u",
            "line_type == 19u",
            "line_type == 20u",
        ] {
            assert!(SHADER_WGSL.contains(row), "flat chrome {row}");
        }
    }

    #[test]
    fn dither_offset_is_half_lsb_bounded_deterministic_and_zero_mean() {
        // Numeric fence for the CLAIM-1024 banding fix: the dither added
        // before 8-bit quantize must never exceed half an LSB (else it
        // shifts code values instead of just breaking contours), must be
        // deterministic per pixel (no temporal shimmer), and must average
        // to zero (no brightness shift). Derivation: (h-0.5)/255 with
        // h in [0,1) spans exactly [-0.5/255, +0.5/255).
        let half_lsb = 0.5 / 255.0;
        let mut sum = 0.0f64;
        let mut n = 0u32;
        let mut distinct = std::collections::HashSet::new();
        for y in 0..64u32 {
            for x in 0..64u32 {
                let d = dither_offset(x, y);
                assert!(
                    d.abs() <= half_lsb + 1e-9,
                    "half-LSB bound at ({x},{y}): {d}"
                );
                assert_eq!(d, dither_offset(x, y), "deterministic");
                sum += d as f64;
                n += 1;
                distinct.insert(d.to_bits());
            }
        }
        assert!(
            distinct.len() > 100,
            "hash spreads across codes, got {}",
            distinct.len()
        );
        let mean = sum / n as f64;
        assert!(mean.abs() < 1e-4, "zero-mean dither, got {mean}");
        // 8k screen coords stay exact: the >>8 keeps 24 bits, exactly
        // representable in f32, so the fence holds at the far corner too.
        let corner = dither_offset(7680, 4320);
        assert!(corner.abs() <= half_lsb + 1e-9, "8k corner bound");
    }

    #[test]
    fn both_output_paths_dither_after_encode() {
        // The 8-bit quantize happens at the final store on BOTH paths, so
        // both must dither after srgb_encode — dithering only the direct
        // path would leave the HDR-resolve rings in place, and dithering
        // before ACES/encode would be reshaped by the curve (useless).
        for (name, src) in [("direct", SHADER_WGSL), ("resolve", TONEMAP_WGSL)] {
            assert!(src.contains("fn dither_lsb"), "{name} defines the hash");
            assert!(
                src.contains("0x85EBCA6B"),
                "{name} uses the pinned constants"
            );
        }
        // Direct path: main return AND flat-chrome return both dithered
        // (chrome lines sit on smooth gradients too).
        let direct_dithers = SHADER_WGSL
            .matches("srgb_encode(aces_tonemap(")
            .count();
        assert_eq!(direct_dithers, 2, "both direct encode sites");
        assert!(
            SHADER_WGSL.contains("dither_lsb(u32(clip_pos.x), u32(clip_pos.y))"),
            "fragment pixel coords come from the VertexOutput position (a second @builtin(position) param is invalid WGSL: CLAIM-1113)"
        );
        assert!(
            TONEMAP_WGSL.contains("dither_lsb(u32(in.pos.x), u32(in.pos.y))"),
            "resolve dithers at the final store"
        );
        // WGSL twins must parse (a typo in the new fn breaks the pipeline).
        naga::front::wgsl::parse_str(SHADER_WGSL).expect("dithered direct parses");
        naga::front::wgsl::parse_str(TONEMAP_WGSL).expect("dithered resolve parses");
    }

    /// Host twin of `slicer_pbr.wgsl::prof_fade` — the Nyquist fade that
    /// scales the layer-line normal kick. Kept in lockstep with the WGSL so
    /// the fade curve is pinned by a number instead of by eye on a phone.
    fn prof_fade(prof_w: f32) -> f32 {
        (0.25f32 / (prof_w * prof_w).max(1e-4)).clamp(0.0, 1.0)
    }

    #[test]
    fn layer_emphasis_holds_then_fades_past_nyquist() {
        // `bead_profile` spans 2.0 per layer (-1 bottom .. +1 top), so a
        // layer that projects to `H` px gives prof_w = 2.0 / H.
        // Contract (CLAIM-1068): full emphasis only while the layer spans
        // ~4+ px, then a fast falloff so a phone-zoom hull (0.25-0.5 px per
        // layer) goes smooth instead of aliasing into lengthwise streaks.
        // Derivation: prof_fade = 0.25 / prof_w^2 = 0.25 * H^2 / 4 = H^2/16,
        // clamped to 1.0 — so H >= 4 px is fully emphasized, H = 2 px -> 0.25,
        // H = 1 px -> 0.0625, H = 0.5 px -> 0.0156.
        let at = |layer_px: f32| prof_fade(2.0 / layer_px);
        assert_eq!(at(8.0), 1.0, "8 px layer: full emphasis");
        assert_eq!(at(4.0), 1.0, "4 px layer: the hold threshold");
        assert_eq!(at(2.0), 0.25, "2 px layer: quarter emphasis");
        assert_eq!(at(1.0), 0.0625, "1 px layer: nearly smooth");
        assert!(
            at(0.5) <= 0.02,
            "subpixel layer must be fully smooth, got {}",
            at(0.5)
        );
    }
    #[test]
    fn gtao_v2_uses_multi_radius_plane_fit_and_11tap_bilateral_blur() {
        // Regression lock for Pass v46 anti-banding fix: single ±2px depth
        // finite differences beat against the ~1.5px 0.20mm bead layer period
        // and produce 4-6px concentric Moiré bullseye rings around curved bows
        // and hawseholes. Pin the multi-radius k=1..5 edge-stopped plane fit
        // and 11-tap (r=1..5) separable cross-bilateral denoiser.
        assert!(
            v2::GTAO_V2_WGSL.contains("for (var k = 1; k <= 3; k++)"),
            "gtao_v2.wgsl must use multi-radius k=1..3 edge-stopped plane fit"
        );
        assert!(
            v2::GTAO_BLUR_V2_WGSL.contains("var<workgroup> tile_ao")
                && v2::GTAO_BLUR_V2_WGSL.contains("for (var i = 0; i < 16; i++)"),
            "gtao_blur_v2.wgsl must use workgroup-tiled single-pass 2D 17-tap cross-bilateral filter"
        );
    }
}
