//! Native wgpu renderer for the TesseraSlice extrusion preview.
//!
//! Rust-only, zero JS. The ground truth is the sliced toolpath data:
//! [`ToolpathSegmentInstance`] carries one hardware-instanced segment per
//! consecutive bead-vertex pair, and `slicer_pbr.wgsl` sweeps a unit tube
//! between the control points, shaped to the exact extrusion width and layer
//! height. No watertight CAD mesh is involved at any stage.

pub mod frustum;
pub mod instance;
pub mod tube;

pub use frustum::{aabb_visible, frustum_planes};
pub use instance::{
    build_instances_from_vertices, build_layer_instances, line_type_for_role_code,
    line_type_for_role_tag, BeadInput, ControlPoint, LineType, ToolpathSegmentInstance,
    INSTANCE_STRIDE_BYTES, VERTEX_STRIDE_BYTES,
};

pub use tube::{unit_tube_octagon, TubeMesh};

/// The photorealistic print WGSL shader (swept tubes + grazing PBR +
/// subsurface backlight + ACES). Single source included into the binary.
pub const SHADER_WGSL: &str = include_str!("slicer_pbr.wgsl");

/// Fullscreen HDR resolve shader: samples the linear HDR target, applies the
/// same ACES curve, outputs to the swapchain. No vertex buffers needed.
pub const TONEMAP_WGSL: &str = include_str!("tonemap.wgsl");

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
        Self { samples: 4, hdr: true }
    }
}

impl RenderConfig {
    /// Validated MSAA count for `MultisampleState::count`.
    pub fn msaa_count(&self) -> u32 {
        match self.samples {
            2 => 2,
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
/// 160 bytes, 16-byte aligned rows throughout.
///
/// Derivation: view_proj 64 + (camera_pos 12 + _pad0 4) 16
/// + (base_color 12 + subsurface_strength 4) 16
/// + bucket_color 4x16 64 = 160.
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
    /// Global multiplier on the per-bucket albedo (preview uploads
    /// near-white so the bucket palette shows through unshifted).
    pub base_color: [f32; 3],
    pub subsurface_strength: f32,
    /// Per-line-type albedo palette, indexed by `line_type` (0 outer wall,
    /// 1 inner wall, 2 infill, 3 bridge/overhang). Each row is a `vec4`
    /// (rgb + 1.0 pad) so every row stays 16-byte aligned.
    pub bucket_color: [[f32; 4]; 4],
}

/// Default per-line-type albedo palette, approximating the viewer
/// `ROLE_COLORS`: 0 outer coral-red, 1 inner cyan-blue, 2 infill olive,
/// 3 bridge teal. Uploaded by ``; `base_color` stays a
/// global multiplier on top.
pub const BUCKET_COLORS_DEFAULT: [[f32; 4]; 4] = [
    [0.88, 0.42, 0.46, 1.0],
    [0.38, 0.68, 0.94, 1.0],
    [0.60, 0.76, 0.41, 1.0],
    [0.34, 0.71, 0.76, 1.0],
];

/// Vertex-buffer layout of the static unit tube.
/// Locations 0 (local_pos: float32x3), 1 (local_normal: float32x3),
/// 2 (bead_profile: float32). Stride [`VERTEX_STRIDE_BYTES`].
pub fn unit_tube_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    use wgpu::VertexFormat::{Float32, Float32x3};
    // 'static attribute storage: the layout borrows this table.
    static ATTRS: [wgpu::VertexAttribute; 3] = [
        wgpu::VertexAttribute { format: Float32x3, offset: 0, shader_location: 0 },
        wgpu::VertexAttribute { format: Float32x3, offset: 12, shader_location: 1 },
        wgpu::VertexAttribute { format: Float32, offset: 24, shader_location: 2 },
    ];
    wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE_BYTES as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// Instance-buffer layout of [`ToolpathSegmentInstance`].
/// Locations 3 (start_pos), 4 (line_type: uint32), 5 (end_pos),
/// 6 (extrusion_width), 7 (layer_height). Stride [`INSTANCE_STRIDE_BYTES`].
pub fn instance_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    use wgpu::VertexFormat::{Float32, Float32x3, Uint32};
    static ATTRS: [wgpu::VertexAttribute; 5] = [
        wgpu::VertexAttribute { format: Float32x3, offset: 0, shader_location: 3 },
        wgpu::VertexAttribute { format: Uint32, offset: 12, shader_location: 4 },
        wgpu::VertexAttribute { format: Float32x3, offset: 16, shader_location: 5 },
        wgpu::VertexAttribute { format: Float32, offset: 28, shader_location: 6 },
        wgpu::VertexAttribute { format: Float32, offset: 32, shader_location: 7 },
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
                min_binding_size: std::num::NonZeroU64::new(
                    std::mem::size_of::<Globals>() as u64,
                ),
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
            buffers: &[Some(unit_tube_buffer_layout()), Some(instance_buffer_layout())],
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
        // Closed tubes, but culling is OFF by design: a flipped or degenerate
        // joint must never punch a hole in the preview.
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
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
        let module = naga::front::wgsl::parse_str(SHADER_WGSL)
            .expect("slicer_pbr.wgsl must parse");
        assert_eq!(module.entry_points.len(), 2);
        let names: Vec<&str> = module
            .entry_points
            .iter()
            .map(|ep| ep.function.name.as_deref().unwrap_or(""))
            .collect();
        assert!(names.contains(&"vs_main"), "vertex entry vs_main");
        assert!(names.contains(&"fs_main"), "fragment entry fs_main");
    }

    #[test]
    fn tonemap_shader_parses_with_both_entry_points() {
        let module = naga::front::wgsl::parse_str(TONEMAP_WGSL)
            .expect("tonemap.wgsl must parse");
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
    fn render_config_maps_to_valid_gpu_settings() {        let def = RenderConfig::default();
        assert_eq!(def.msaa_count(), 4, "default is 4x MSAA");
        assert!(def.hdr, "HDR pipeline by default");
        assert!(!def.tonemap_direct(), "HDR emits linear for the resolve pass");
        // Exotic counts fall back to 1 (unfiltered drivers reject them).
        for (ask, want) in [(0, 1), (1, 1), (2, 2), (3, 1), (4, 4), (8, 1), (16, 1)] {
            let c = RenderConfig { samples: ask, hdr: true };
            assert_eq!(c.msaa_count(), want, "samples={ask}");
        }
        let ldr = RenderConfig { samples: 1, hdr: false };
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
            SHADER_WGSL.contains("drag_axis * (drag * 0.06)"),
            "drag perturbs the normal laterally"
        );
        assert!(
            SHADER_WGSL.contains("roughness + drag * 0.03"),
            "drag chatter feeds roughness"
        );
        assert!(
            SHADER_WGSL.contains("fract(drag_u"),
            "triangle waves (precision-safe at bed coordinates)"
        );
    }

    #[test]
    fn seam_ao_is_asymmetric_deep_bottom_shallow_crown() {
        // F1 fix: the groove must NOT darken the crown to groove depth.
        assert!(
            SHADER_WGSL.contains("ao_bot = mix(0.35, 1.0"),
            "deep bottom contact shadow pinned"
        );
        assert!(
            SHADER_WGSL.contains("ao_top = mix(0.80, 1.0"),
            "shallow crown groove pinned"
        );
        assert!(
            SHADER_WGSL.contains("let seam_ao = ao_bot * ao_top;"),
            "grooves multiply"
        );
        assert!(
            !SHADER_WGSL.contains("1.0 - pow(abs(in.bead_profile), 2.5)"),
            "old symmetric groove formula gone"
        );
    }

    #[test]
    fn buffer_layouts_match_instance_and_vertex_strides() {
        let il = instance_buffer_layout();
        assert_eq!(il.array_stride, INSTANCE_STRIDE_BYTES as u64);
        assert_eq!(il.attributes.len(), 5);
        let locs: Vec<u32> = il.attributes.iter().map(|a| a.shader_location).collect();
        assert_eq!(locs, vec![3, 4, 5, 6, 7]);
        let offs: Vec<u64> = il.attributes.iter().map(|a| a.offset).collect();
        assert_eq!(offs, vec![0, 12, 16, 28, 32]);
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
    fn globals_uniform_is_160_bytes() {
        // Derivation: view_proj 64 + (camera_pos 12 + _pad0 4) 16
        // + (base_color 12 + subsurface_strength 4) 16
        // + bucket_color 4 rows x 16 = 64. Total 64+16+16+64 = 160.
        assert_eq!(std::mem::size_of::<Globals>(), 160);
        assert_eq!(std::mem::size_of::<Globals>() % 16, 0);
        assert_eq!(std::mem::offset_of!(Globals, bucket_color), 96);
    }

    #[test]
    fn bucket_palette_defaults_match_viewer_role_colors() {
        // Pinned defaults approximating the viewer ROLE_COLORS:
        // 0 outer coral-red, 1 inner cyan-blue, 2 infill olive, 3 bridge teal.
        assert_eq!(BUCKET_COLORS_DEFAULT[0], [0.88, 0.42, 0.46, 1.0]);
        assert_eq!(BUCKET_COLORS_DEFAULT[1], [0.38, 0.68, 0.94, 1.0]);
        assert_eq!(BUCKET_COLORS_DEFAULT[2], [0.60, 0.76, 0.41, 1.0]);
        assert_eq!(BUCKET_COLORS_DEFAULT[3], [0.34, 0.71, 0.76, 1.0]);
        let g = Globals {
            view_proj: [[0.0; 4]; 4],
            camera_pos: [0.0; 3],
            _pad0: 0.0,
            base_color: [1.0; 3],
            subsurface_strength: 0.0,
            bucket_color: BUCKET_COLORS_DEFAULT,
        };
        assert_eq!(g.bucket_color[2], [0.60, 0.76, 0.41, 1.0]);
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
    fn bucket_palette_resolves_via_static_if_chain() {
        // No dynamic uniform-array indexing (rejected on some WGSL targets):
        // every bucket resolves through a literal index on the flat line_type.
        for lit in ["bucket_color[0]", "bucket_color[1]", "bucket_color[2]", "bucket_color[3]"] {
            assert!(SHADER_WGSL.contains(lit), "{lit} via literal index");
        }
        assert!(
            !SHADER_WGSL.contains("bucket_color[in."),
            "no dynamic index off the interpolated input"
        );
        assert!(
            SHADER_WGSL.contains("let albedo = u_globals.base_color * bucket_albedo;"),
            "base_color stays a global multiplier on the bucket albedo"
        );
    }
}
