//! V2 step 1 (CLAIM-1115): plate-only visibility probe.
//!
//! The v1 PBR stack boots clean and draws on desktop/headless, but the phone
//! shows a black viewport with no error. V2 layers the renderer back on one
//! part at a time, starting here: a bright build plate with a procedural
//! grid, border, and center cross in flat direct colors (no lighting, no
//! ACES, no tonemap). If the phone shows this plate, the surface / present
//! path is healthy; if it is still black, the fault is below the scene.
//!
//! Coordinate contract: world units are millimetres, Z-up like the v1
//! plate chrome (`plate_instances` in vectra-layer-viz `viz.rs`): the bed
//! plane is z = 0 with x/y in 0..220. Display contract: the surface is Rgba8Unorm (no hardware
//! sRGB re-encode), so the shader constants are authored as final display
//! colors, not linear light.

/// Plate half-extent in mm: the bed is 0..220 (v1 `plate_instances` bed),
/// so the center is 110 and the half-extent 110. Matches the legacy
/// GridHelper(220, 22) the v1 bed chrome pins (tessera-render lib.rs test
/// `plate_flat_chrome_rows_match_legacy_hex`): 220 mm across, 22 cells.
pub const PLATE_HALF_MM: f32 = 110.0;
/// Bed minimum in mm (corner origin, like v1 plate tubes).
pub const PLATE_MIN_MM: f32 = 0.0;
/// Bed maximum in mm.
pub const PLATE_MAX_MM: f32 = 220.0;
/// Bed center in mm (cross origin, border reference).
pub const PLATE_CENTER_MM: f32 = 110.0;
/// Minor grid cell in mm (220 / 22).
pub const GRID_CELL_MM: f32 = 10.0;
/// Major grid cell in mm.
pub const GRID_MAJOR_MM: f32 = 50.0;
/// Anti-aliasing contract: the shader derives every line/band edge from
/// `fwidth` coverage (`line_cov`: 1px core, 1.5px feather; `band_cov`:
/// +/-1.5px), so edges stay smooth at any zoom or pixel density. The Rust
/// mirrors below take the same screen-space width `w` the shader feeds from
/// `fwidth` — in the distance's own units (cells for grid lines, mm for
/// bands) — and the unit tests pin them at representative widths.
/// Inner edge of the orange border band in mm.
pub const BORDER_INNER_MM: f32 = 108.5;
/// Half-width of the center cross arms in mm.
pub const CROSS_HALF_MM: f32 = 0.7;

/// V2 plate shader source.
pub const PLATE_V2_WGSL: &str = include_str!("plate_v2.wgsl");

/// V2 flat-bead shader source (step 2): same sweep as v1, flat albedo out.
pub const BEAD_V2_WGSL: &str = include_str!("bead_v2.wgsl");

/// V2 line-preview shader source (CLAIM-1154): same instance buffers as
/// the bead pass drawn as a LineList (volumetric off = 1px centerlines).
pub const LINE_V2_WGSL: &str = include_str!("line_v2.wgsl");
pub const SWEPT_V2_WGSL: &str = include_str!("swept_v2.wgsl");
/// Directional ray-cast shadow map pass shader source.
pub const SHADOW_V2_WGSL: &str = include_str!("shadow_v2.wgsl");
/// Shadow map resolution (2048x2048 Depth32Float).
pub const SHADOW_MAP_SIZE: u32 = 2048;
/// 1x Reversed-Z G-Buffer pre-pass shader for Editor Mode GTAO.
pub const GBUFFER_V2_WGSL: &str = include_str!("gbuffer_v2.wgsl");
/// Dual-scale horizon-based GTAO compute shader (outputs core-WebGPU rgba8unorm).
pub const GTAO_V2_WGSL: &str = include_str!("gtao_v2.wgsl");
/// Separable 7-tap depth + normal cross-bilateral GTAO denoiser compute shader.
pub const GTAO_BLUR_V2_WGSL: &str = include_str!("gtao_blur_v2.wgsl");
/// Depth format shared by all v2 main and G-Buffer passes (Reversed-Z).
pub const V2_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Neutral dark-slate clear color (display 0..1) for Editor Inspection Mode.
pub const V2_EDITOR_CLEAR_RGB: [f32; 3] = [0.11, 0.12, 0.14];

/// Uniform block for Editor Inspection Mode (`@group(2)` in `swept_v2.wgsl`
/// and `plate_v2.wgsl`, 48 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct EditorParams {
    pub sky_color: [f32; 3],
    pub ao_floor: f32,
    pub ground_color: [f32; 3],
    pub cavity_strength: f32,
    /// `[enabled (bit 0), 0, 0, 0]`
    pub flags: [u32; 4],
}

impl EditorParams {
    /// Neutral omnidirectional Editor Mode parameters (linear RGB sky/ground,
    /// `ao_floor = 0.38`, `cavity_strength = 0.12`).
    pub const fn new(enabled: bool) -> Self {
        Self {
            sky_color: [0.89, 0.91, 0.95],
            ao_floor: 0.38,
            ground_color: [0.58, 0.61, 0.67],
            cavity_strength: 0.12,
            flags: [if enabled { 1 } else { 0 }, 0, 0, 0],
        }
    }
}

/// Uniform block for `cs_dual_gtao` (`gtao_v2.wgsl`, 256 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GtaoUniforms {
    pub proj: [[f32; 4]; 4],
    pub inv_proj: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
    /// `[x0, y0, width, height]` in pixels of the active panel viewport.
    pub vp_rect: [f32; 4],
    /// `[1/width, 1/height, radius_micro_mm, radius_macro_mm]`
    pub radii: [f32; 4],
    /// `[near_mm, far_mm, falloff_start, 0.0]`
    pub depth_params: [f32; 4],
    /// `[frame_index, 0, 0, 0]`
    pub flags: [u32; 4],
}

/// Uniform block for `cs_bilateral_ao` (`gtao_blur_v2.wgsl`, 32 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BlurUniforms {
    /// Inclusive `[min_x, min_y, max_x, max_y]` bounds of the active panel viewport.
    pub vp_bounds: [i32; 4],
    pub direction: [i32; 2],
    pub near_mm: f32,
    pub far_mm: f32,
}

/// Uniform block shared by the shadow caster pass (`@group(0)`) and the
/// shadow-receiving main passes (`@group(1)` in `swept_v2.wgsl` and `plate_v2.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ShadowUniforms {
    pub light_view_proj: [[f32; 4]; 4],
    /// `[texel_size, depth_bias, normal_bias_mm, enabled]`
    pub params: [f32; 4],
    /// `[feature_mask, 0, 0, 0]`
    pub flags: [u32; 4],
}

impl ShadowUniforms {
    /// Build a complete `ShadowUniforms` block from world-space shadow bounds,
    /// visibility bitmask, and enabled flag (single source of truth for init
    /// and per-panel encoding).
    pub fn new(center: [f32; 3], half_extent: f32, feature_mask: u32, enabled: bool) -> Self {
        let (depth_bias_ndc, normal_bias_mm) = shadow_biases(half_extent);
        Self {
            light_view_proj: build_light_view_proj(center, half_extent),
            params: [
                1.0 / SHADOW_MAP_SIZE as f32,
                depth_bias_ndc,
                normal_bias_mm,
                if enabled { 1.0 } else { 0.0 },
            ],
            flags: [feature_mask, 0, 0, 0],
        }
    }
}

/// Key sun direction in Z-up world coordinates (matches `swept_v2.wgsl`).
pub const KEY_LIGHT_DIR: [f32; 3] = [0.42, -0.52, 0.74];
/// Fallback bed-centered shadow frustum `(center, half_extent)` (mm) when no
/// model is loaded or bounds are empty/non-finite.
pub const SHADOW_DEFAULT_BOUNDS: ([f32; 3], f32) = ([110.0, 110.0, 20.0], 115.0);
/// Minimum orthographic shadow half-extent (mm).
pub const SHADOW_MIN_HALF_EXTENT_MM: f32 = 15.0;
/// Maximum orthographic shadow half-extent (mm).
pub const SHADOW_MAX_HALF_EXTENT_MM: f32 = 260.0;
const SHADOW_DIST_MULT: f32 = 2.2;
const SHADOW_FAR_MULT: f32 = 2.4;
const SHADOW_NEAR_MM: f32 = 1.0;

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Orthonormal `(right, up, fwd)` basis for `KEY_LIGHT_DIR` (`fwd` points from
/// the sun toward the scene).
fn light_basis() -> ([f32; 3], [f32; 3], [f32; 3]) {
    let l = KEY_LIGHT_DIR;
    let len = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt().max(1e-6);
    let fwd = [-l[0] / len, -l[1] / len, -l[2] / len];
    let up_hint = [0.0f32, 0.0, 1.0];
    let rx = fwd[1] * up_hint[2] - fwd[2] * up_hint[1];
    let ry = fwd[2] * up_hint[0] - fwd[0] * up_hint[2];
    let rz = fwd[0] * up_hint[1] - fwd[1] * up_hint[0];
    let rlen = (rx * rx + ry * ry + rz * rz).sqrt().max(1e-6);
    let right = [rx / rlen, ry / rlen, rz / rlen];
    let up = [
        right[1] * fwd[2] - right[2] * fwd[1],
        right[2] * fwd[0] - right[0] * fwd[2],
        right[0] * fwd[1] - right[1] * fwd[0],
    ];
    (right, up, fwd)
}

/// World-space depth span `far - near` (mm) for `build_light_view_proj`.
#[inline]
pub fn shadow_depth_range(half_extent: f32) -> f32 {
    let he = if half_extent.is_finite() {
        half_extent.max(SHADOW_MIN_HALF_EXTENT_MM)
    } else {
        SHADOW_MIN_HALF_EXTENT_MM
    };
    let far = he * SHADOW_DIST_MULT * SHADOW_FAR_MULT;
    (far - SHADOW_NEAR_MM).max(1.0)
}

/// Compute `(depth_bias_ndc, normal_bias_mm)` from `half_extent` so biases stay
/// constant in physical millimetres across model scales (instead of scaling
/// linearly with frustum depth). Normal bias clears single-layer (~0.11-0.16 mm)
/// overhang steps along the horizontal macro wall normal without detaching cast
/// shadows from multi-millimetre overhangs.
#[inline]
pub fn shadow_biases(half_extent: f32) -> (f32, f32) {
    let he = if half_extent.is_finite() {
        half_extent.clamp(SHADOW_MIN_HALF_EXTENT_MM, SHADOW_MAX_HALF_EXTENT_MM)
    } else {
        90.0
    };
    let texel_mm = (2.0 * he) / SHADOW_MAP_SIZE as f32;
    let depth_bias_mm = (texel_mm * 3.5).clamp(0.24, 0.55);
    let normal_bias_mm = (texel_mm * 3.0).clamp(0.16, 0.35);
    (depth_bias_mm / shadow_depth_range(he), normal_bias_mm)
}

/// Fit a camera-independent shadow frustum `(center, half_extent)` tightly to
/// a world-space bounding box `[min, max]` (mm), including enough depth margin
/// for cast shadows landing on the build plate (`z = 0`). `half_extent` is
/// quantized upward to 0.5 mm so texel size never drifts from float noise.
/// Falls back to a default bed-centered frustum on empty/non-finite bounds.
pub fn fit_shadow_bounds(min: [f32; 3], max: [f32; 3]) -> ([f32; 3], f32) {
    let valid = min.iter().chain(max.iter()).all(|v| v.is_finite())
        && min[0] <= max[0]
        && min[1] <= max[1]
        && min[2] <= max[2];
    if !valid {
        return SHADOW_DEFAULT_BOUNDS;
    }
    let (right, up, fwd) = light_basis();
    let center = [
        0.5 * (min[0] + max[0]),
        0.5 * (min[1] + max[1]),
        0.5 * (min[2] + max[2]),
    ];
    let center_f = dot3(fwd, center);
    let inv_fwd_z = 1.0 / fwd[2].abs().max(1e-3);
    let (mut min_r, mut max_r) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_u, mut max_u) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_f, mut max_f) = (f32::INFINITY, f32::NEG_INFINITY);
    let mut max_f_bed = f32::NEG_INFINITY;
    for &x in &[min[0], max[0]] {
        for &y in &[min[1], max[1]] {
            for &z in &[min[2], max[2]] {
                let c = [x, y, z];
                let r = dot3(right, c);
                let u = dot3(up, c);
                let f = dot3(fwd, c);
                min_r = min_r.min(r);
                max_r = max_r.max(r);
                min_u = min_u.min(u);
                max_u = max_u.max(u);
                min_f = min_f.min(f);
                max_f = max_f.max(f);
                max_f_bed = max_f_bed.max(f + z.max(0.0) * inv_fwd_z);
            }
        }
    }
    // `far - dist = dist * (SHADOW_FAR_MULT - 1.0) = he * 3.08`; reserve 2.5*he
    // so shadows projected from tall towers down onto z = 0 stay inside [0, 1].
    let span_he = 0.5 * (max_r - min_r).max(max_u - min_u).max(max_f - min_f) + 4.0;
    let bed_he = (max_f_bed - center_f).max(0.0) / 2.5 + 2.0;
    let raw_he = span_he
        .max(bed_he)
        .clamp(SHADOW_MIN_HALF_EXTENT_MM, SHADOW_MAX_HALF_EXTENT_MM);
    let quantized_he = (raw_he * 2.0).ceil() * 0.5;
    (center, quantized_he.min(SHADOW_MAX_HALF_EXTENT_MM))
}

/// Snap `center`'s light-plane `(right, up)` coordinates to whole shadow-map
/// texels for a frustum of width `2 * half_extent`.
fn snap_light_center(
    center: [f32; 3],
    half_extent: f32,
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
) -> [f32; 3] {
    let texel = (2.0 * half_extent) / SHADOW_MAP_SIZE as f32;
    let cx_l = (dot3(right, center) / texel).round() * texel;
    let cy_l = (dot3(up, center) / texel).round() * texel;
    let cz_l = dot3(fwd, center);
    [
        right[0] * cx_l + up[0] * cy_l + fwd[0] * cz_l,
        right[1] * cx_l + up[1] * cy_l + fwd[1] * cz_l,
        right[2] * cx_l + up[2] * cy_l + fwd[2] * cz_l,
    ]
}

/// Build a right-handed Z-up orthographic view-projection matrix (`[0, 1]` WebGPU
/// NDC depth) for the directional key sun centered on `center` with half-width
/// `half_extent` mm. The center's light-plane `(right, up)` coordinates are
/// snapped to whole shadow-map texels to prevent sub-texel shadow swimming.
pub fn build_light_view_proj(center: [f32; 3], half_extent: f32) -> [[f32; 4]; 4] {
    let (right, up, fwd) = light_basis();
    let he = if half_extent.is_finite() {
        half_extent.max(SHADOW_MIN_HALF_EXTENT_MM)
    } else {
        SHADOW_MIN_HALF_EXTENT_MM
    };
    let snapped_center = snap_light_center(center, he, right, up, fwd);
    let dist = he * SHADOW_DIST_MULT;
    let eye = [
        snapped_center[0] - fwd[0] * dist,
        snapped_center[1] - fwd[1] * dist,
        snapped_center[2] - fwd[2] * dist,
    ];
    let inv_h = 1.0 / he;
    let inv_z = 1.0 / shadow_depth_range(he);
    let tx = -dot3(right, eye);
    let ty = -dot3(up, eye);
    let tz = -dot3(fwd, eye);
    // Column-major: ortho * view where camera looks along +fwd (z_view = dot(fwd, p - eye))
    // NDC x = (dot(right, p) + tx) / he
    // NDC y = (dot(up, p) + ty) / he
    // NDC z = (dot(fwd, p) + tz - near) / (far - near)  in [0, 1]
    [
        [right[0] * inv_h, up[0] * inv_h, fwd[0] * inv_z, 0.0],
        [right[1] * inv_h, up[1] * inv_h, fwd[1] * inv_z, 0.0],
        [right[2] * inv_h, up[2] * inv_h, fwd[2] * inv_z, 0.0],
        [tx * inv_h, ty * inv_h, (tz - SHADOW_NEAR_MM) * inv_z, 1.0],
    ]
}

/// Bind group layout for the depth-only shadow caster pass (`@group(0)`).
pub fn create_shadow_pass_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("shadow-pass-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

/// Bind group layout for shadow-receiving main passes (`@group(1)`).
pub fn create_shadow_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("shadow-recv-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
        ],
    })
}

/// Depth-only shadow caster pipeline for swept toolpath tubes.
pub fn create_shadow_pipeline(
    device: &wgpu::Device,
    shadow_pass_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("shadow-v2-layout"),
        bind_group_layouts: &[Some(shadow_pass_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shadow-v2"),
        source: wgpu::ShaderSource::Wgsl(SHADOW_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shadow-v2-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_shadow"),
            buffers: &[Some(swept_vertex_buffer_layout())],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_shadow"),
            targets: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// Bind group layout for Editor Mode uniform + filtered GTAO texture (`@group(2)`).
pub fn create_editor_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("editor-recv-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn create_gbuffer_pipeline(
    device: &wgpu::Device,
    globals_bgl: &wgpu::BindGroupLayout,
    label: &str,
    vs_entry: &str,
    fs_entry: &str,
    vertex_layout: wgpu::VertexBufferLayout<'static>,
    cull_mode: Option<wgpu::Face>,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(globals_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gbuffer-v2"),
        source: wgpu::ShaderSource::Wgsl(GBUFFER_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(vs_entry),
            buffers: &[Some(vertex_layout)],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba16Float,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: V2_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

/// 1x Reversed-Z G-Buffer plate pre-pass pipeline (`Rgba16Float` normal + `Depth32Float`).
pub fn create_gbuffer_plate_pipeline(
    device: &wgpu::Device,
    globals_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    create_gbuffer_pipeline(
        device,
        globals_bgl,
        "gbuffer-plate-v2-pipeline",
        "vs_plate",
        "fs_plate",
        plate_buffer_layout(),
        Some(wgpu::Face::Back),
    )
}

/// 1x Reversed-Z G-Buffer swept-bead pre-pass pipeline (`Rgba16Float` normal + `Depth32Float`).
pub fn create_gbuffer_swept_pipeline(
    device: &wgpu::Device,
    globals_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    create_gbuffer_pipeline(
        device,
        globals_bgl,
        "gbuffer-swept-v2-pipeline",
        "vs_swept",
        "fs_swept",
        swept_vertex_buffer_layout(),
        None,
    )
}

/// Bind group layout for `cs_dual_gtao` (`@group(0)`).
pub fn create_gtao_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("gtao-v2-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
        ],
    })
}

/// Dual-scale horizon-based GTAO compute pipeline (`gtao_v2.wgsl`).
pub fn create_gtao_pipeline(
    device: &wgpu::Device,
    gtao_bgl: &wgpu::BindGroupLayout,
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("gtao-v2-layout"),
        bind_group_layouts: &[Some(gtao_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gtao-v2"),
        source: wgpu::ShaderSource::Wgsl(GTAO_V2_WGSL.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("gtao-v2-pipeline"),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_dual_gtao"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

/// Bind group layout for `cs_bilateral_ao` (`@group(0)`).
pub fn create_gtao_blur_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("gtao-blur-v2-bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
        ],
    })
}

/// Separable cross-bilateral GTAO denoiser compute pipeline (`gtao_blur_v2.wgsl`).
pub fn create_gtao_blur_pipeline(
    device: &wgpu::Device,
    gtao_blur_bgl: &wgpu::BindGroupLayout,
) -> wgpu::ComputePipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("gtao-blur-v2-layout"),
        bind_group_layouts: &[Some(gtao_blur_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("gtao-blur-v2"),
        source: wgpu::ShaderSource::Wgsl(GTAO_BLUR_V2_WGSL.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("gtao-blur-v2-pipeline"),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("cs_bilateral_ao"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

/// One position-only vertex; world position == bed position (z = 0,
/// Z-up world like v1 plate tubes).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PlateVertex {
    /// World/bed position in mm.
    pub pos: [f32; 3],
}

/// Plate corners (A..D) in bed coordinates (Z-up: z = 0 plane, x/y in
/// 0..220 like v1 `plate_tube` chrome) and counter-clockwise-from-above
/// indices.
///
/// Derivation: A=(0,0,0), B=(220,0,0), C=(220,220,0), D=(0,220,0).
/// Triangles (A,B,C) and (A,C,D): (B-A)x(C-A) =
/// (220,0,0)x(220,220,0) = (0*0-0*220, 0*220-220*0, 220*220-0*220) = +Z,
/// so the face normal is up. The plate pipeline culls back faces against
/// this winding (front = Ccw): the quad reads solid from above and vanishes
/// from below, where the clear color shows through instead. Pinned by
/// `plate_winding_faces_up` (both triangles) — flip the winding and the
/// one-sided rule inverts.
pub fn plate_quad() -> ([PlateVertex; 4], [u32; 6]) {
    let (lo, hi) = (PLATE_MIN_MM, PLATE_MAX_MM);
    let verts = [
        PlateVertex { pos: [lo, lo, 0.0] },
        PlateVertex { pos: [hi, lo, 0.0] },
        PlateVertex { pos: [hi, hi, 0.0] },
        PlateVertex { pos: [lo, hi, 0.0] },
    ];
    (verts, [0, 1, 2, 0, 2, 3])
}

/// Vertex-buffer layout of the plate quad: location 0 (pos: float32x3).
pub fn plate_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    static ATTRS: [wgpu::VertexAttribute; 1] = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: 0,
        shader_location: 0,
    }];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<PlateVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// V2 plate pipeline. Reuses the caller's `Globals` bind-group layout
/// (binding 0 = uniform): the v2 shader only reads the `view_proj` prefix,
/// and a bound buffer larger than the shader's struct is legal.
pub fn create_plate_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    samples: u32,
    globals_bgl: &wgpu::BindGroupLayout,
    shadow_bgl: &wgpu::BindGroupLayout,
    editor_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("plate-v2-layout"),
        bind_group_layouts: &[Some(globals_bgl), Some(shadow_bgl), Some(editor_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("plate-v2"),
        source: wgpu::ShaderSource::Wgsl(PLATE_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("plate-v2-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(plate_buffer_layout())],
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
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        // One-sided plate (solid above, see-through below): the quad
        // winding is CCW-from-above (+Z normal, pinned by
        // `plate_winding_faces_up`), so culling back faces keeps the solid
        // read looking down and drops every fragment looking up — the v2
        // clear shows through instead. Beads keep cull-off (probe rule:
        // flipped content must never vanish); only the bed slab is gated.
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Back),
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: V2_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// Below-plate axes pipeline (CLAIM-1153): same quad, same `Globals` layout,
/// `fs_axes_below` entry (cross-only, coverage as alpha). Front-culling
/// keeps ONLY the back faces, so this pass exists solely from below: over
/// the clear (plate wrote nothing — it culls the other way), under the
/// beads. ALPHA blending feathers the 1.4 mm strips; depth writes stay on
/// (painted-glass rule: the strips occlude the model behind them exactly
/// where the glass paint sits). From above every fragment is culled, so
/// the pass costs one 6-index draw and changes nothing looking down.
///
/// Derivation: `cross_is_red` (|y|<=>|x|) is the crisp X-wins-ties arm
/// rule — the shader's `select(0.0, 1.0, adb >= 0.0)` matches it exactly,
/// ties included, so the mirror and the pixels agree everywhere.
pub fn create_plate_axes_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    samples: u32,
    globals_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("plate-axes-layout"),
        bind_group_layouts: &[Some(globals_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("plate-axes"),
        source: wgpu::ShaderSource::Wgsl(PLATE_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("plate-axes-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(plate_buffer_layout())],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_axes_below"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(wgpu::Face::Front),
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: V2_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}
/// V2 frame clear color (display 0..1): deep navy, deliberately NOT black —
/// "cleared but empty" must read differently from "nothing was presented"
/// (black). Separated from the bed slab so the one-sided plate reads
/// unambiguously: every channel sits above `BED_RGB`, the blue gap (0.127)
/// carrying the distinction while the peak (0.19) keeps the deep-navy read.
/// Derivation: bed blue 0.063 vs the old clear 0.13 already differed, but on
/// a phone both crushed to near-black; +0.06 blue lifts the gap past the
/// panel-tint lift (`panel_bg` tops out near 0.05+bg_f) without touching the
/// neon grid contrast (grid channels start at 0.16). Pinned numerically by
/// `v2_clear_separated_from_bed` — retune there, not here.
pub const V2_CLEAR_RGB: [f32; 3] = [0.045, 0.075, 0.19];

/// V2 flat-bead pipeline. Same vertex/instance buffer layouts and the
/// same `Globals` bind-group layout as the v1 tube pipeline (the bead
/// shader reads `view_proj` + the role palette prefix), but the fragment
/// stage emits flat albedo: no lighting, no AO, no ACES, no tonemap.
/// Culling stays OFF by design (V2 probe rule: a flipped bead must never
/// vanish; the extra fragment work is irrelevant next to the PBR stack
/// this replaces on the phone). The LOD-split lod region draws through
/// this same pipeline + the regular tube mesh: lod instances carry the
/// same segment data as hero ones, so the octagon renders them correctly
/// (just more tris than the impostor quad — fine for a probe).
pub fn create_bead_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    samples: u32,
    globals_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("bead-v2-layout"),
        bind_group_layouts: &[Some(globals_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("bead-v2"),
        source: wgpu::ShaderSource::Wgsl(BEAD_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("bead-v2-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(crate::unit_tube_buffer_layout()), Some(crate::instance_buffer_layout())],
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
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            front_face: wgpu::FrontFace::Cw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: V2_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// V2 line-preview pipeline (CLAIM-1154 Volumetric card, off state).
/// Same `Globals` bind-group layout (reads `view_proj` + role palette +
/// mask bits), same instance buffer layout as the bead pipeline, but
/// LineList topology with NO vertex buffer: endpoints come from the
/// instance + `vertex_index`, so the only bound buffer is the per-panel
/// instance buffer on slot 0 and each instance draws 2 vertices
/// non-indexed. Culling is meaningless for lines (kept None); depth
/// test stays Less so hidden lines hide like hidden beads.
/// Vertex buffer layout for [`crate::sweep::SweptVertex`] (40 bytes).
pub fn swept_vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x3, // pos
        1 => Float32x3, // normal
        2 => Float32x3, // heat
        3 => Uint32     // line_type
    ];
    wgpu::VertexBufferLayout {
        array_stride: core::mem::size_of::<crate::sweep::SweptVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// Swept-tube v2 render pipeline: continuous parallel-transport swept hulls
/// (`sweep::SweptVertex`), double-sided (`cull_mode: None`) with depth test.
pub fn create_swept_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    samples: u32,
    globals_bgl: &wgpu::BindGroupLayout,
    shadow_bgl: &wgpu::BindGroupLayout,
    editor_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("swept-v2-layout"),
        bind_group_layouts: &[Some(globals_bgl), Some(shadow_bgl), Some(editor_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("swept-v2"),
        source: wgpu::ShaderSource::Wgsl(SWEPT_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("swept-v2-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(swept_vertex_buffer_layout())],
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
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: V2_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

pub fn create_line_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    samples: u32,
    globals_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("line-v2-layout"),
        bind_group_layouts: &[Some(globals_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("line-v2"),
        source: wgpu::ShaderSource::Wgsl(LINE_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("line-v2-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(crate::instance_buffer_layout())],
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
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::LineList,
            strip_index_format: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            cull_mode: None,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: V2_DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// WGSL `fract` (x - floor(x), always in [0, 1)); Rust `f32::fract` keeps
/// the operand sign, so mirrors must use this for negative coordinates
/// (the plate edge x = 0 maps to g - 0.5 = -0.5).
fn wfract(x: f32) -> f32 {
    x - x.floor()
}

/// Distance of `p_mm` from the nearest grid line, in cells: 0 on a line,
/// 0.5 at a cell center. Rust mirror of the shader's folded distance.
/// `fract(p/cell - 0.5)` folds every cell onto [0, 1) with the line at
/// fract = 0.5, so `|fract - 0.5|` is the cell-distance.
pub fn grid_line_dist(p_mm: f32, cell_mm: f32) -> f32 {
    (wfract(p_mm / cell_mm - 0.5) - 0.5).abs()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    // Hermite S-curve, the WGSL smoothstep formula.
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Hairline coverage mirror of the shader's `line_cov`: 1 on the line,
/// feathering to 0 over `w * 1.5` (screen-space width in cells).
pub fn line_cov(d_cells: f32, w_cells: f32) -> f32 {
    1.0 - smoothstep(0.0, w_cells.max(1e-4) * 1.5, d_cells)
}

/// Filled-band coverage mirror of the shader's `band_cov`: 0 outside,
/// 1 inside, feathered over `+/-w * 1.5` (`s` = signed distance, mm).
pub fn band_cov(s_mm: f32, w_mm: f32) -> f32 {
    let fw = w_mm.max(1e-4) * 1.5;
    // smoothstep(e0, e1, x) with e0 < e1; WGSL clamps identically.
    smoothstep(-fw, fw, s_mm)
}

/// Per-axis coverage mirror of the shader's `axis_cov`: folded distance
/// from the cell coordinate with its own screen-space width. No fade
/// (CLAIM-1121): full strength at any width.
pub fn axis_cov(g_cells: f32, w_cells: f32) -> f32 {
    line_cov((wfract(g_cells - 0.5) - 0.5).abs(), w_cells)
}

/// Minor-grid line coverage (0..1) at bed coords for a screen-space line
/// width `w_cells` (what the shader feeds from `fwidth`), mirroring the
/// shader core exactly (CLAIM-1119: the shader applies no distance fade).
pub fn grid_minor_weight(x_mm: f32, y_mm: f32, w_cells: f32) -> f32 {
    axis_cov(x_mm / GRID_CELL_MM, w_cells).max(axis_cov(y_mm / GRID_CELL_MM, w_cells))
}

/// Major-grid (50 mm) line coverage (0..1) at bed coords.
pub fn grid_major_weight(x_mm: f32, y_mm: f32, w_cells: f32) -> f32 {
    axis_cov(x_mm / GRID_MAJOR_MM, w_cells).max(axis_cov(y_mm / GRID_MAJOR_MM, w_cells))
}

/// Plate palette mirrors of the shader's literal display colors.
pub const BED_RGB: [f32; 3] = [0.035, 0.043, 0.063];
pub const MINOR_RGB: [f32; 3] = [0.08, 0.52, 0.78];
pub const MAJOR_RGB: [f32; 3] = [0.16, 0.82, 1.00];

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Layered plate composite mirror of the shader core (CLAIM-1124): black
/// minors first, orange majors over with their own coverage. Sequential
/// source-over of opaque colors nests to mix(mix(bed, dark, kept), orange,
/// major) with the minor knocked out under the orange core
/// (kept = minor*(1-major)), so crossings never nick black out of orange.
/// The pre-1124 single blend keyed the edge color off major coverage —
/// orange fading to BLACK — so at 1x an orange rim popped discrete
/// black/orange stairs even viewed overhead.
pub fn composite_grid(minor_cov: f32, major_cov: f32) -> [f32; 3] {
    let kept = minor_cov * (1.0 - major_cov);
    mix3(mix3(BED_RGB, MINOR_RGB, kept), MAJOR_RGB, major_cov)
}

/// Border-band coverage (0..1): signed distance from the 108.5 mm edge.
pub fn border_weight(x_mm: f32, y_mm: f32, w_mm: f32) -> f32 {
    let b = (x_mm - PLATE_CENTER_MM)
        .abs()
        .max((y_mm - PLATE_CENTER_MM).abs())
        - BORDER_INNER_MM;
    band_cov(b, w_mm)
}

/// Center-cross bar coverage (0..1): 0.7 mm half-width arms.
pub fn cross_weight(x_mm: f32, y_mm: f32, w_mm: f32) -> f32 {
    let c = CROSS_HALF_MM
        - (x_mm - PLATE_CENTER_MM)
            .abs()
            .min((y_mm - PLATE_CENTER_MM).abs());
    band_cov(c, w_mm)
}

/// Cross arm selector mirror (0 = Y arm green, 1 = X arm red): the shader's
/// crisp `select(0.0, 1.0, adb >= 0.0)` step over the diagonal arm boundary
/// (CLAIM-1153) — X wins ties, so the center line is single red, never a
/// red-green blend. Identical to `cross_is_red` as a float; kept separate
/// because coverage callers want the mix weight, not the predicate.
pub fn cross_red_mix(x_mm: f32, y_mm: f32, _w_mm: f32) -> f32 {
    if cross_is_red(x_mm, y_mm) {
        1.0
    } else {
        0.0
    }
}

/// Whether the shader paints the orange border band here (strictly inside
/// the plate edge band: `max(|x-110|,|y-110|) > 108.5`).
pub fn is_border_band(x_mm: f32, y_mm: f32) -> bool {
    (x_mm - PLATE_CENTER_MM)
        .abs()
        .max((y_mm - PLATE_CENTER_MM).abs())
        > BORDER_INNER_MM
}

/// Whether the shader paints the center cross here (arms along X and Y
/// through the bed center).
pub fn is_cross(x_mm: f32, y_mm: f32) -> bool {
    (x_mm - PLATE_CENTER_MM)
        .abs()
        .min((y_mm - PLATE_CENTER_MM).abs())
        < CROSS_HALF_MM
}

/// Cross arm color selector, mirroring the shader: the X arm
/// (|y-110|<=|x-110|) is red like the v1 X axis tube, the Y arm green.
pub fn cross_is_red(x_mm: f32, y_mm: f32) -> bool {
    (y_mm - PLATE_CENTER_MM).abs() <= (x_mm - PLATE_CENTER_MM).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bead_shader_copies_v1_sweep_and_role_chain() {
        // The sweep frame must stay in lockstep with v1 `vs_main`: same
        // overlap factor, same basis construction, or flat beads detach
        // from PBR beads in compare view.
        for marker in [
            "const VERTICAL_OVERLAP: f32 = 1.18;",
            "cross(forward, up_ref)",
            "u_globals.view_proj * vec4<f32>(world_pos, 1.0)",
        ] {
            assert!(
                super::BEAD_V2_WGSL.contains(marker),
                "bead sweep mirrors v1 ({marker})"
            );
        }
        // Flat contract: role palette in, direct color out. No lighting,
        // no ACES, no subsurface anywhere in the file.
        assert!(super::BEAD_V2_WGSL.contains("role_albedo_for"));
        assert!(super::BEAD_V2_WGSL.contains("u_globals.role_color[14]"));
        // ("subsurface_strength" lives only in the shared Globals layout,
        // never in lit code: the fragment body is a 3-line direct return.)
        for banned in [
            "aces", "world_normal", "bead_profile",
            "NdotL", "roughness",
        ] {
            assert!(
                !super::BEAD_V2_WGSL.contains(banned),
                "flat bead shader must not contain lighting ({banned})"
            );
        }
    }

    #[test]
    fn line_shader_draws_centerlines_in_role_hues() {
        // LineList contract: endpoint select off vertex_index, no tube
        // mesh inputs, same role chain + heat override as the bead pass so
        // lines match bead hues.
        for marker in [
            "@builtin(vertex_index)",
            "role_albedo_for",
            "u_globals.role_color[14]",
            "u_globals.view_proj * vec4<f32>(world_pos, 1.0)",
            "u_globals.role_color[12].rgb",
        ] {
            assert!(
                super::LINE_V2_WGSL.contains(marker),
                "line shader marker ({marker})"
            );
        }
        // Same visibility contract as the bead pass: the feature mask
        // discards hidden roles, so the filter hides lines too.
        assert!(super::LINE_V2_WGSL.contains("color_mode.y"));
        // Lines are unlit by design (v1 lines mode was plain
        // LineBasicMaterial): no lambert, no smooth flag read.
        for banned in ["aces", "NdotL", "roughness", "bead_profile"] {
            assert!(
                !super::LINE_V2_WGSL.contains(banned),
                "line shader must stay unlit ({banned})"
            );
        }
    }

    #[test]
    fn swept_v2_globals_layout_matches_bead_v2() {
        let rc = super::SWEPT_V2_WGSL
            .find("role_color: array<vec4<f32>, 15>,")
            .expect("swept_v2.wgsl must declare role_color[15] matching Globals");
        let cm = super::SWEPT_V2_WGSL
            .find("color_mode: vec4<u32>,")
            .expect("swept_v2.wgsl must declare color_mode");
        assert!(
            rc < cm,
            "role_color[15] (offset 96) must precede color_mode (offset 336) in Globals"
        );
        assert!(super::SWEPT_V2_WGSL.contains("u_globals.color_mode.x != 0u && line_type <= 12u"));
        assert!(super::SWEPT_V2_WGSL.contains("u_globals.color_mode.y"));
        // Nyquist normal AA + macro-normal shadow bias must stay wired in uniform flow.
        let disc = super::SWEPT_V2_WGSL.find("discard;").expect("discard");
        let dndx = super::SWEPT_V2_WGSL.find("dpdx(in.normal)").expect("dpdx(in.normal)");
        let dpdx = super::SWEPT_V2_WGSL.find("dpdx(in.world_pos)").expect("dpdx(in.world_pos)");
        assert!(dndx < disc && dpdx < disc, "derivatives must run before discard for Tint uniformity");
        assert!(super::SWEPT_V2_WGSL.contains("sample_shadow(in.world_pos, macro_n)"));
    }

    #[test]
    fn shadow_bounds_and_texel_snapping_are_stable() {
        // Invalid / empty bounds fall back cleanly.
        assert_eq!(super::fit_shadow_bounds([10.0, 0.0, 0.0], [5.0, 10.0, 10.0]), super::SHADOW_DEFAULT_BOUNDS);
        assert_eq!(super::fit_shadow_bounds([f32::NAN, 0.0, 0.0], [10.0, 10.0, 10.0]), super::SHADOW_DEFAULT_BOUNDS);

        // Benchy bbox (60x31x48 at bed center): all 8 corners and their z=0 cast shadows fit inside NDC [0,1] depth.
        let bmin = [80.0f32, 94.5, 0.0];
        let bmax = [140.0f32, 125.5, 48.0];
        let (c, he) = super::fit_shadow_bounds(bmin, bmax);
        assert!((he * 2.0 - (he * 2.0).round()).abs() < 1e-6, "half_extent must quantize to 0.5 mm: {he}");
        assert!((40.0..=50.0).contains(&he), "benchy shadow half_extent={he}");
        let m = super::build_light_view_proj(c, he);
        let project = |p: [f32; 3]| -> [f32; 3] {
            [
                m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
                m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
                m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
            ]
        };
        for &x in &[bmin[0], bmax[0]] {
            for &y in &[bmin[1], bmax[1]] {
                for &z in &[bmin[2], bmax[2]] {
                    let ndc = project([x, y, z]);
                    assert!(ndc[0].abs() < 1.0 && ndc[1].abs() < 1.0, "corner XY out of bounds: {ndc:?}");
                    assert!(ndc[2] > 0.0 && ndc[2] < 1.0, "corner Z out of bounds: {ndc:?}");
                    // Cast shadow onto z = 0 along KEY_LIGHT_DIR
                    let t = z / super::KEY_LIGHT_DIR[2];
                    let bed = [
                        x - super::KEY_LIGHT_DIR[0] * t,
                        y - super::KEY_LIGHT_DIR[1] * t,
                        0.0,
                    ];
                    let bndc = project(bed);
                    assert!(bndc[0].abs() < 1.0 && bndc[1].abs() < 1.0 && bndc[2] < 1.0, "bed shadow clipped: {bndc:?}");
                }
            }
        }

        // Sub-half-texel perturbation in the light plane snaps to the same texel grid.
        let (right, up, fwd) = super::light_basis();
        let texel = (2.0 * he) / super::SHADOW_MAP_SIZE as f32;
        let grid_c = super::snap_light_center(c, he, right, up, fwd);
        let grid_jit = [
            grid_c[0] + right[0] * (0.2 * texel) - up[0] * (0.2 * texel),
            grid_c[1] + right[1] * (0.2 * texel) - up[1] * (0.2 * texel),
            grid_c[2] + right[2] * (0.2 * texel) - up[2] * (0.2 * texel),
        ];
        let ma = super::build_light_view_proj(grid_c, he);
        let mb = super::build_light_view_proj(grid_jit, he);
        for col in 0..4 {
            for row in 0..4 {
                assert!(
                    (ma[col][row] - mb[col][row]).abs() < 1e-6,
                    "sub-texel jitter shifted matrix at [{col}][{row}]: {} vs {}",
                    ma[col][row],
                    mb[col][row]
                );
            }
        }

        // Tall thin tower shadow also fits inside z in (0, 1).
        let (tc, the) = super::fit_shadow_bounds([100.0, 100.0, 0.0], [120.0, 120.0, 220.0]);
        let tm = super::build_light_view_proj(tc, the);
        let t_bed = 220.0 / super::KEY_LIGHT_DIR[2];
        let bp = [100.0 - super::KEY_LIGHT_DIR[0] * t_bed, 100.0 - super::KEY_LIGHT_DIR[1] * t_bed, 0.0];
        let bz = tm[0][2] * bp[0] + tm[1][2] * bp[1] + tm[2][2] * bp[2] + tm[3][2];
        assert!(bz > 0.0 && bz < 1.0, "tall tower bed shadow clipped: bz={bz}, he={the}");

        // Biases remain bounded in physical millimetres across scales (including degenerate/NaN).
        let (db_small, nb_small) = super::shadow_biases(43.0);
        let (db_large, nb_large) = super::shadow_biases(200.0);
        assert!(db_small * super::shadow_depth_range(43.0) >= 0.239 && db_small * super::shadow_depth_range(43.0) <= 0.551);
        assert!(db_large * super::shadow_depth_range(200.0) <= 0.551);
        assert!((0.16..=0.35).contains(&nb_small) && (0.16..=0.35).contains(&nb_large));
        let (db_nan, nb_nan) = super::shadow_biases(f32::NAN);
        assert!(db_nan.is_finite() && nb_nan.is_finite());
    }

    #[test]
    fn plate_spans_legacy_bed_extent() {
        let (verts, _) = plate_quad();
        for v in &verts {
            assert!(v.pos[0] == PLATE_MIN_MM || v.pos[0] == PLATE_MAX_MM);
            assert!(v.pos[1] == PLATE_MIN_MM || v.pos[1] == PLATE_MAX_MM);
            assert_eq!(v.pos[2], 0.0, "bed plane is z = 0 (Z-up)");
        }
        assert_eq!(PLATE_MAX_MM - PLATE_MIN_MM, 220.0, "legacy 220 bed");
        assert_eq!(GRID_CELL_MM, 10.0, "220 mm / 22 cells");
    }

    #[test]
    fn plate_winding_faces_up() {
        let (verts, idx) = plate_quad();
        assert_eq!(idx, [0, 1, 2, 0, 2, 3]);
        // Face normal of triangle 0 via (B-A)x(C-A) must be +Z (up).
        let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let cross = |u: [f32; 3], v: [f32; 3]| {
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        let a = verts[idx[0] as usize].pos;
        let n = cross(sub(verts[idx[1] as usize].pos, a), sub(verts[idx[2] as usize].pos, a));
        assert!(n[2] > 0.0, "up-facing (+Z), got {n:?}");
        assert_eq!(n[0], 0.0);
        assert_eq!(n[1], 0.0);
    }

    #[test]
    fn plate_both_tris_face_up_one_sided_rule() {
        // The Back-cull rule culls per-triangle: EVERY tri must face +Z,
        // or the flipped one punches a see-through hole looking down while
        // the rest reads solid. Tri 0 is pinned above; pin tri 1 identically.
        let (verts, idx) = plate_quad();
        let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let cross = |u: [f32; 3], v: [f32; 3]| {
            [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ]
        };
        for t in 0..2 {
            let a = verts[idx[3 * t] as usize].pos;
            let n = cross(
                sub(verts[idx[3 * t + 1] as usize].pos, a),
                sub(verts[idx[3 * t + 2] as usize].pos, a),
            );
            assert_eq!(n, [0.0, 0.0, 48400.0], "tri {t} must face straight up");
        }
    }

    #[test]
    fn v2_clear_separated_from_bed() {
        // The one-sided plate reads through to this clear from below: pin
        // the exact color and its separation from BED_RGB so a retune stays
        // deliberate ("slightly different", still deep navy, never black).
        assert_eq!(V2_CLEAR_RGB, [0.045, 0.075, 0.19]);
        for c in 0..3 {
            assert!(
                V2_CLEAR_RGB[c] > BED_RGB[c],
                "clear must sit above bed on every channel (c={c})"
            );
            assert!(
                V2_CLEAR_RGB[c] <= 0.25,
                "clear must keep the deep-navy read (c={c})"
            );
        }
        let blue_gap = V2_CLEAR_RGB[2] - BED_RGB[2];
        assert!(
            (0.10..=0.16).contains(&blue_gap),
            "blue carries the distinction: gap {blue_gap:.3}, want 0.10..=0.16"
        );
    }

    #[test]
    fn plate_buffer_layout_is_position_only() {
        let layout = plate_buffer_layout();
        assert_eq!(
            layout.array_stride,
            std::mem::size_of::<PlateVertex>() as wgpu::BufferAddress
        );
        assert_eq!(layout.attributes.len(), 1);
        assert_eq!(layout.attributes[0].shader_location, 0);
        assert_eq!(
            layout.attributes[0].format,
            wgpu::VertexFormat::Float32x3
        );
    }

    #[test]
    fn grid_holds_full_strength_at_far_edge() {
        // CLAIM-1119: no distance fade — an on-line point at the far
        // corner reads exactly like one by the camera. Same width both.
        let w = 0.04;
        assert_eq!(grid_minor_weight(180.0, 25.0, w), 1.0);
        assert_eq!(grid_minor_weight(20.0, 25.0, w), 1.0);
        assert_eq!(grid_major_weight(150.0, 33.0, w), 1.0);
        assert_eq!(grid_major_weight(50.0, 33.0, w), 1.0);
        // Cell centers stay empty far away too (no fog lifting them).
        assert_eq!(grid_minor_weight(185.0, 195.0, w), 0.0);
    }

    #[test]
    fn layered_composite_fades_orange_to_bed_not_black() {
        // Major rim (half cover) over bare bed: pure bed-major mix.
        let rim = composite_grid(0.0, 0.5);
        for (i, e) in [0.0975, 0.4315, 0.5315].iter().enumerate() {
            assert!((rim[i] - e).abs() < 1e-6, "rim[{i}] = {}, want {e}", rim[i]);
        }
        // Crossing (both full): knockout leaves pure major cyan, zero dark nick.
        let cross = composite_grid(1.0, 1.0);
        for (i, e) in MAJOR_RGB.iter().enumerate() {
            assert!((cross[i] - e).abs() < 1e-6, "cross[{i}] = {}, want {e}", cross[i]);
        }
        // Rim beside a live minor (minor=1, major=0.5): the minor survives
        // at half under the translucent major.
        let edge = composite_grid(1.0, 0.5);
        for (i, e) in [0.10875, 0.55075, 0.71075].iter().enumerate() {
            assert!((edge[i] - e).abs() < 1e-6, "edge[{i}] = {}, want {e}", edge[i]);
        }
        // Full major over a minor center: pure major wins, no residue.
        let full = composite_grid(1.0, 1.0);
        for (i, e) in MAJOR_RGB.iter().enumerate() {
            assert!((full[i] - e).abs() < 1e-6, "full[{i}] = {}, want {e}", full[i]);
        }
        // Bare bed: untouched.
        assert_eq!(composite_grid(0.0, 0.0), BED_RGB);
    }

    #[test]
    fn folded_distance_matches_wgsl_fract_for_negatives() {
        // Plate edge x = 0 -> g - 0.5 = -0.5: WGSL fract gives 0.5 (on the
        // line); Rust f32::fract would give -0.5 (far). The mirror must say 0.
        assert_eq!(grid_line_dist(0.0, 10.0), 0.0);
        assert_eq!(grid_line_dist(20.0, 10.0), 0.0);
        assert_eq!(grid_line_dist(25.0, 10.0), 0.5);
    }

    #[test]
    fn minor_grid_pins_on_line_and_center() {
        // Representative screen width: 0.04 cells -> 0.06-cell feather.
        let w = 0.04;
        // x = 20 sits on a 10 mm line, y = 25 at a cell center: full cover.
        assert_eq!(grid_minor_weight(20.0, 25.0, w), 1.0);
        // Both at cell centers: no line.
        assert_eq!(grid_minor_weight(25.0, 35.0, w), 0.0);
        // 0.3 mm off the line = half the 0.06-cell feather: ~half cover.
        let h = grid_minor_weight(20.3, 25.0, w);
        assert!((h - 0.5).abs() < 1e-5, "half cover, got {h}");
        // Zero screen width still terminates (max(w, eps), no div-by-zero).
        assert_eq!(grid_minor_weight(20.0, 25.0, 0.0), 1.0);
        assert_eq!(grid_minor_weight(25.0, 35.0, 0.0), 0.0);
        // Sub-pixel cells hold full strength too (CLAIM-1121, no fade):
        // w = 1.0 on a line is still 1.0; shimmer beats washout.
        assert_eq!(grid_minor_weight(20.0, 25.0, 0.5), 1.0);
        assert_eq!(grid_minor_weight(20.0, 25.0, 1.0), 1.0);
        assert_eq!(grid_major_weight(50.0, 33.0, 1.0), 1.0);
    }

    #[test]
    fn major_grid_pins_on_50mm_lines() {
        let w = 0.04;
        assert_eq!(grid_major_weight(50.0, 33.0, w), 1.0);
        assert_eq!(grid_major_weight(25.0, 25.0, w), 0.0);
        // 50 mm lines coincide with minor lines: both covers agree there.
        assert_eq!(grid_minor_weight(50.0, 100.0, w), 1.0);
    }

    #[test]
    fn border_and_cross_predicates() {
        // Bed center is (110, 110); border band is >108.5 from center.
        assert!(is_border_band(219.0, 110.0));
        assert!(is_border_band(110.0, 0.5));
        assert!(!is_border_band(110.0, 110.0), "center is bed, not border");
        assert!(!is_border_band(218.5, 218.5), "strictly greater");
        assert!(!is_border_band(100.0, 100.0));
        assert!(is_cross(160.0, 110.0), "X arm");
        assert!(is_cross(110.0, 160.0), "Y arm");
        assert!(!is_cross(50.0, 50.0));
        assert!(cross_is_red(160.0, 110.0), "X arm red (v1 X axis)");
        assert!(!cross_is_red(110.0, 160.0), "Y arm green");
    }

    #[test]
    fn coverage_feathers_over_screen_width() {
        // Band edges feather over +/-1.5 screen widths, symmetric.
        let (inside, edge, outside) = (
            border_weight(219.0, 110.0, 0.2),
            border_weight(218.5, 110.0, 0.2),
            border_weight(100.0, 100.0, 0.2),
        );
        assert_eq!(inside, 1.0);
        assert!((edge - 0.5).abs() < 1e-5, "edge feather midpoint, got {edge}");
        assert_eq!(outside, 0.0);
        // Cross bar: full on the arm, gone 1 mm off, symmetric feather.
        assert_eq!(cross_weight(160.0, 110.0, 0.2), 1.0);
        assert_eq!(cross_weight(160.0, 112.0, 0.2), 0.0);
        // Arm selector: 1 (red) on the X arm, 0 (green) on the Y arm,
        // X wins ties crisply (CLAIM-1153) — the center line is single
        // red, never a red-green blend. Matches `cross_is_red` exactly.
        assert_eq!(cross_red_mix(160.0, 110.0, 0.2), 1.0);
        assert_eq!(cross_red_mix(110.0, 160.0, 0.2), 0.0);
        assert_eq!(cross_red_mix(150.0, 150.0, 0.2), 1.0, "diagonal tie goes red");
        assert_eq!(cross_red_mix(110.0, 110.0, 0.2), 1.0, "bed center goes red");
        assert_eq!(cross_red_mix(140.0, 150.0, 0.2), 0.0, "|dy|>|dx| stays green");
        // cross_is_red agrees with the mix on every probe above.
        for (x, y, want) in [(160.0, 110.0, true), (110.0, 160.0, false), (150.0, 150.0, true), (110.0, 110.0, true), (140.0, 150.0, false)] {
            assert_eq!(cross_is_red(x, y), want, "cross_is_red({x}, {y})");
            assert_eq!(cross_red_mix(x, y, 0.2), if want { 1.0 } else { 0.0 });
        }
    }

    #[test]
    fn editor_mode_uniforms_and_shader_contracts() {
        assert_eq!(std::mem::size_of::<EditorParams>(), 48);
        assert_eq!(std::mem::size_of::<EditorParams>() % 16, 0);
        assert_eq!(std::mem::offset_of!(EditorParams, flags), 32);
        assert_eq!(std::mem::size_of::<GtaoUniforms>(), 256);
        assert_eq!(std::mem::size_of::<GtaoUniforms>() % 16, 0);
        assert_eq!(std::mem::offset_of!(GtaoUniforms, vp_rect), 192);
        assert_eq!(std::mem::offset_of!(GtaoUniforms, flags), 240);
        assert_eq!(std::mem::size_of::<BlurUniforms>(), 32);
        assert_eq!(std::mem::size_of::<BlurUniforms>() % 16, 0);

        let off = EditorParams::new(false);
        let on = EditorParams::new(true);
        assert_eq!(off.flags[0], 0);
        assert_eq!(on.flags[0], 1);
        assert_eq!(on.sky_color, [0.89, 0.91, 0.95]);
        assert_eq!(on.ground_color, [0.58, 0.61, 0.67]);
        assert_eq!(on.ao_floor, 0.38);
        assert_eq!(on.cavity_strength, 0.12);

        // Core WebGPU forbids rg16float storage textures; keep rgba8unorm everywhere.
        for (name, src) in [
            ("gbuffer_v2.wgsl", GBUFFER_V2_WGSL),
            ("gtao_v2.wgsl", GTAO_V2_WGSL),
            ("gtao_blur_v2.wgsl", GTAO_BLUR_V2_WGSL),
            ("swept_v2.wgsl", SWEPT_V2_WGSL),
            ("plate_v2.wgsl", PLATE_V2_WGSL),
        ] {
            assert!(
                !src.contains("rg16float"),
                "{name} must not use non-core rg16float storage format"
            );
        }

        // Uniform-flow derivatives before discard in gbuffer_v2.wgsl.
        let gb_disc = GBUFFER_V2_WGSL.find("discard;").expect("gbuffer discard");
        let gb_dn = GBUFFER_V2_WGSL.find("dpdx(in.normal)").expect("gbuffer dpdx(normal)");
        let gb_dp = GBUFFER_V2_WGSL.find("dpdx(in.world_pos)").expect("gbuffer dpdx(world_pos)");
        assert!(gb_dn < gb_disc && gb_dp < gb_disc, "gbuffer derivatives before discard");

        // Explicit sRGB encode + Khronos PBR Neutral tone mapper in both Editor receivers.
        for (name, src) in [("swept_v2.wgsl", SWEPT_V2_WGSL), ("plate_v2.wgsl", PLATE_V2_WGSL)] {
            assert!(src.contains("fn srgb_encode"), "{name} defines srgb_encode");
            assert!(src.contains("fn pbr_neutral_tonemap"), "{name} defines pbr_neutral_tonemap");
        }
        assert!(SWEPT_V2_WGSL.contains("raw_curvature"));
    }
}
