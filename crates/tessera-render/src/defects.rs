//! Modular FDM 3D print defect uniform buffer, telemetry attributes,
//! `@group(2)` bind group layout, WGSL module composition, and instanced
//! catenary stringing/oozing pipeline for `tessera-render`.
//!
//! All `vec4<f32>` / `vec4<u32>` packing guarantees identical memory layout
//! between Rust `#[repr(C)]` (`bytemuck::Pod`) and WGSL `var<uniform>`.

use bytemuck::{Pod, Zeroable};

/// Shared WGSL defect uniforms, bitflags, and procedural noise/SDF helpers.
pub const DEFECTS_COMMON_WGSL: &str = include_str!("defects_common.wgsl");
/// Modular WGSL vertex displacement functions for geometric print defects.
pub const DEFECTS_VERTEX_WGSL: &str = include_str!("defects_vertex.wgsl");
/// Modular WGSL fragment perturbation functions for surface/thermal/motion defects.
pub const DEFECTS_FRAGMENT_WGSL: &str = include_str!("defects_fragment.wgsl");
/// Dedicated instanced catenary-ribbon & ooze-tree shader for Stringing & Oozing.
pub const STRINGING_V2_WGSL: &str = include_str!("stringing_v2.wgsl");

/// Compose `swept_v2.wgsl` with the modular defect common, vertex, and fragment WGSL modules.
pub fn composed_swept_v2_wgsl() -> String {
    [
        DEFECTS_COMMON_WGSL,
        DEFECTS_VERTEX_WGSL,
        DEFECTS_FRAGMENT_WGSL,
        crate::v2::SWEPT_V2_WGSL,
    ]
    .join("\n")
}

/// Compose `shadow_v2.wgsl` with the modular defect common and vertex WGSL modules
/// so cast shadows match displaced silhouettes (warping, elephant's foot, blobs, shifts).
pub fn composed_shadow_v2_wgsl() -> String {
    [
        DEFECTS_COMMON_WGSL,
        DEFECTS_VERTEX_WGSL,
        crate::v2::SHADOW_V2_WGSL,
    ]
    .join("\n")
}

/// Feature-enable bitmask stored in `DefectUniforms::flags[0]`.
pub mod defect_flags {
    pub const STRINGING: u32 = 1 << 0;
    pub const RETRACTION: u32 = 1 << 1;
    pub const BLOBS_ZSEAM: u32 = 1 << 2;
    pub const UNDER_EXTRUSION: u32 = 1 << 3;
    pub const OVER_EXTRUSION: u32 = 1 << 4;
    pub const MOISTURE: u32 = 1 << 5;
    pub const WARPING: u32 = 1 << 6;
    pub const ELEPHANTS_FOOT: u32 = 1 << 7;
    pub const OVERHANG_DROOP: u32 = 1 << 8;
    pub const GLOSS_SHIFT: u32 = 1 << 9;
    pub const LAYER_SHIFT: u32 = 1 << 10;
    pub const RINGING: u32 = 1 << 11;
    pub const Z_WOBBLE: u32 = 1 << 12;
    pub const VFA_SALMON: u32 = 1 << 13;
    pub const INFILL_SHOW: u32 = 1 << 14;
    pub const PILLOWING: u32 = 1 << 15;
    pub const NOZZLE_DRAG: u32 = 1 << 16;
    pub const SUPPORT_SCARS: u32 = 1 << 17;
    pub const TELEMETRY_DRIVEN: u32 = 1 << 31;
}

/// Complete FDM print defect parameter block bound at `@group(3) @binding(0)`.
///
/// Total size: 448 bytes (28 x 16-byte `vec4` slots). Every field is 16-byte
/// aligned so WebGPU uniform validation succeeds on all backends.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct DefectUniforms {
    /// `[enable_mask, shift_count (0..4), drag_scar_count (0..2), infill_pattern (0=gyroid,1=grid)]`
    pub flags: [u32; 4],

    /// `[layer_height_mm (0.12..0.32), nozzle_width_mm (0.4), telemetry_mix (0..1), global_seed]`
    pub baseline: [f32; 4],

    /// Part bounding-box min `(x, y, z)` in mm, `.w = build_plate_z_mm (0.0)`.
    pub bounds_min: [f32; 4],
    /// Part bounding-box max `(x, y, z)` in mm, `.w = base_roughness (0.25..0.35)`.
    pub bounds_max: [f32; 4],

    // --- 1. Extrusion & Flow Defects ---
    /// Retraction: `[severity (0..1), pit_width_mm (0.2..1.5), pit_depth_mm (0.1..0.4), aligned_prob]`
    pub retraction: [f32; 4],
    /// Blobs / Zits / Z-Seam: `[blob_amp_mm (0.15..1.2), blob_width_mm (0.4..2.5), seam_angle_rad, seam_band_mm (0.5..1.5)]`
    pub blobs_zseam: [f32; 4],
    /// Blobs / Zits extra: `[zit_density (0..1), seam_crease_depth (0..1), gloss_delta (0..0.25), _pad]`
    pub blobs_zseam_ext: [f32; 4],
    /// Under-Extrusion: `[severity (0..1), gap_height_mm (0.05..0.25), band_freq_z, starvation_patch_scale]`
    pub under_extrusion: [f32; 4],
    /// Over-Extrusion: `[wall_bulge_mm (0.1..0.5), top_ridge_mm (0.05..0.2), corner_weight (0..1), _pad]`
    pub over_extrusion: [f32; 4],

    // --- 2. Material & Thermal Defects ---
    /// Moisture (Wet Filament): `[severity (0..1), pit_diam_mm (0.1..0.5), pit_depth_mm (0.05..0.2), roughness_boost (0..0.6)]`
    pub moisture: [f32; 4],
    /// Warping & Curling: `[corner_lift_mm (0.5..5.0), decay_radius_mm (10..40), squish_height_mm (2..8), overhang_curl_mm]`
    pub warping: [f32; 4],
    /// Elephant's Foot: `[flare_amp_mm (0.2..1.0), falloff_height_mm (0.4..1.2), _pad0, _pad1]`
    pub elephants_foot: [f32; 4],
    /// Overhang Drooping & Bridging: `[sag_amp_mm (0.3..3.0), trigger_dot (0.65), strand_freq_mm, _pad]`
    pub overhang_droop: [f32; 4],
    /// Speed-Dependent Gloss Shift: `[severity (0..1), band_height_mm (1..30), glossy_rough (0.18), matte_rough (0.62)]`
    pub gloss_shift: [f32; 4],

    // --- 3. Mechanical & Motion Defects ---
    /// Ringing / Ghosting: `[amp_mm (0.02..0.20), wavelength_mm (1.0..4.0), decay_dist_mm (10..30), res_freq_hz (40..80)]`
    pub ringing: [f32; 4],
    /// Z-Wobble / Z-Banding: `[amp_mm (0.03..0.25), pitch_mm (2.0 or 8.0), mode (0=helical,1=radial), phase_rad]`
    pub z_wobble: [f32; 4],
    /// VFAs / Salmon Skin: `[amp_mm (0.005..0.03), wavelength_mm (0.5..2.0), diag_slope (0=VFA,>0=salmon), _pad]`
    pub vfa_salmon: [f32; 4],
    /// Infill Show-Through: `[amp_mm (0.01..0.05), cell_spacing_mm (3..15), wall_attenuation (0..1), _pad]`
    pub infill_show: [f32; 4],

    // --- 4. Surface, Top & Support Artifacts ---
    /// Pillowing: `[bump_height_mm (0.2..1.0), bump_diam_mm (2.0..8.0), severity (0..1), _pad]`
    pub pillowing: [f32; 4],
    /// Support Interface Scars: `[nub_height_mm (0.15..0.8), roughness (0.75..0.95), stress_whiten (0..0.35), trigger_nz (-0.7)]`
    pub support_scars: [f32; 4],

    // --- Discrete Event Arrays ---
    /// Up to 4 discrete layer shifts: `[shift_z_mm, offset_x_mm, offset_y_mm, enabled (0 or 1)]`
    pub shift_events: [[f32; 4]; 4],
    /// Up to 2 nozzle drag scars on top surfaces: `[x0, y0, x1, y1]`
    pub drag_scar_xy: [[f32; 4]; 2],
    /// Companion config per drag scar: `[z_mm, width_mm (0.4..0.8), depth_mm (0.05..0.15), gloss_boost]`
    pub drag_scar_cfg: [[f32; 4]; 2],
}

impl Default for DefectUniforms {
    fn default() -> Self {
        Self {
            flags: [0, 0, 0, 0],
            baseline: [0.20, 0.40, 0.0, 42.0],
            bounds_min: [60.0, 60.0, 0.0, 0.0],
            bounds_max: [160.0, 160.0, 80.0, 0.30],
            retraction: [0.5, 0.6, 0.2, 0.85],
            blobs_zseam: [0.45, 1.0, 0.785, 0.9],
            blobs_zseam_ext: [0.25, 0.5, 0.15, 0.0],
            under_extrusion: [0.4, 0.12, 0.35, 8.0],
            over_extrusion: [0.22, 0.10, 0.8, 0.0],
            moisture: [0.6, 0.25, 0.12, 0.45],
            warping: [2.0, 22.0, 5.0, 0.4],
            elephants_foot: [0.55, 0.8, 0.0, 0.0],
            overhang_droop: [1.2, 0.65, 2.2, 0.0],
            gloss_shift: [0.7, 8.0, 0.18, 0.62],
            ringing: [0.09, 2.2, 18.0, 55.0],
            z_wobble: [0.10, 8.0, 0.0, 0.0],
            vfa_salmon: [0.015, 2.0, 0.0, 0.0],
            infill_show: [0.025, 8.0, 0.85, 0.0],
            pillowing: [0.45, 5.0, 0.65, 0.0],
            support_scars: [0.35, 0.88, 0.22, -0.7],
            shift_events: [[0.0; 4]; 4],
            drag_scar_xy: [[0.0; 4]; 2],
            drag_scar_cfg: [[0.0; 4]; 2],
        }
    }
}

impl DefectUniforms {
    /// Anchor spatial defect coordinates (warping corners, Z-seam center,
    /// layer-shift height, top-surface nozzle drag scar) to the loaded model's
    /// actual `[min, max]` bounding box in mm.
    pub fn with_bounds(mut self, min: [f32; 3], max: [f32; 3]) -> Self {
        self.bounds_min = [min[0], min[1], min[2], min[2].min(0.0)];
        self.bounds_max = [max[0], max[1], max[2], self.bounds_max[3]];
        let mid_z = min[2] + (max[2] - min[2]) * 0.52;
        if self.shift_events[0][3] > 0.5 && self.shift_events[0][0] == 0.0 {
            self.shift_events[0][0] = mid_z;
        }
        let top_z = max[2];
        if self.drag_scar_cfg[0][0] == 0.0 {
            self.drag_scar_xy[0] = [
                min[0] + (max[0] - min[0]) * 0.15,
                min[1] + (max[1] - min[1]) * 0.20,
                min[0] + (max[0] - min[0]) * 0.85,
                min[1] + (max[1] - min[1]) * 0.80,
            ];
            self.drag_scar_cfg[0] = [top_z, 0.65, 0.12, 0.18];
        }
        self
    }

    /// Build a calibrated physical defect preset anchored to `[min, max]` mm.
    pub fn preset(name: &str, min: [f32; 3], max: [f32; 3]) -> Self {
        use defect_flags::*;
        let mut d = Self::default().with_bounds(min, max);
        let mid_z = min[2] + (max[2] - min[2]) * 0.52;
        match name {
            "none" | "off" => {
                d.flags[0] = 0;
            }
            "wet_filament" => {
                d.flags[0] = MOISTURE | BLOBS_ZSEAM | UNDER_EXTRUSION | STRINGING;
                d.moisture = [0.85, 0.22, 0.15, 0.50];
            }
            "ringing_vfa" => {
                d.flags[0] = RINGING | VFA_SALMON | Z_WOBBLE | GLOSS_SHIFT;
                d.ringing = [0.14, 2.0, 22.0, 55.0];
                d.vfa_salmon = [0.022, 2.0, 0.35, 0.0];
                d.z_wobble = [0.12, 8.0, 0.0, 0.0];
            }
            "warped_shift" => {
                d.flags[0] = WARPING | ELEPHANTS_FOOT | LAYER_SHIFT;
                d.flags[1] = 1;
                d.shift_events[0] = [mid_z, 2.4, -0.8, 1.0];
                d.warping = [3.2, 24.0, 6.0, 0.5];
                d.elephants_foot = [0.75, 1.0, 0.0, 0.0];
            }
            "stringing_overhang" => {
                d.flags[0] = STRINGING | OVERHANG_DROOP | SUPPORT_SCARS | RETRACTION;
                d.overhang_droop = [1.8, 0.65, 2.4, 0.0];
            }
            "extrusion_stress" => {
                d.flags[0] = UNDER_EXTRUSION | OVER_EXTRUSION | BLOBS_ZSEAM | PILLOWING | NOZZLE_DRAG | INFILL_SHOW;
                d.flags[2] = 1;
            }
            "all_demo" => {
                d.flags[0] = STRINGING
                    | RETRACTION
                    | BLOBS_ZSEAM
                    | UNDER_EXTRUSION
                    | OVER_EXTRUSION
                    | MOISTURE
                    | WARPING
                    | ELEPHANTS_FOOT
                    | OVERHANG_DROOP
                    | GLOSS_SHIFT
                    | LAYER_SHIFT
                    | RINGING
                    | Z_WOBBLE
                    | VFA_SALMON
                    | INFILL_SHOW
                    | PILLOWING
                    | NOZZLE_DRAG
                    | SUPPORT_SCARS;
                d.flags[1] = 1;
                d.flags[2] = 1;
                d.shift_events[0] = [mid_z, 1.8, -0.6, 1.0];
            }
            _ => {}
        }
        d
    }
}

/// Optional per-vertex / per-segment physics telemetry packed from
/// `PlaybackSegment` / `VectraIrQuinticSplinePacket` (32 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct DefectTelemetry {
    /// `[flow_ratio, pressure_norm (pressure_mpa/12), temp_norm ((temp_c-180)/80), corner_dist_mm]`
    pub phys_a: [f32; 4],
    /// `[speed_mm_s, heal_dh (0..1), seam_proximity (0..1), feedforward_flags_f32]`
    pub phys_b: [f32; 4],
}

/// Unit ribbon vertex for `stringing_v2.wgsl` (8 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct StringingRibbonVertex {
    /// `u` in `[0, 1]` along the catenary span, `v` in `[-1, 1]` across width.
    pub uv: [f32; 2],
}

/// GPU instance for `stringing_v2.wgsl` (48 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct StringingStrandInstance {
    /// Anchor A in world mm (`xyz`), `.w` = anchor diameter in mm (`0.15..0.25`).
    pub start_and_diam: [f32; 4],
    /// Anchor B (or ooze-tree tip) in world mm (`xyz`), `.w` = mid-span taper diameter (`0.05..0.12`).
    pub end_and_taper: [f32; 4],
    /// `[sag_mm (0.2..2.0), snap_ratio (0=intact, 0.3..0.8=snapped), branch_flag (0=strand,1=ooze), seed]`
    pub params: [f32; 4],
}

/// Build a static subdivided unit ribbon mesh (`segments` quads along `u in [0, 1]`).
pub fn unit_stringing_ribbon(segments: usize) -> (Vec<StringingRibbonVertex>, Vec<u32>) {
    let segs = segments.max(2);
    let mut verts = Vec::with_capacity((segs + 1) * 2);
    let mut indices = Vec::with_capacity(segs * 6);
    for i in 0..=segs {
        let u = i as f32 / segs as f32;
        verts.push(StringingRibbonVertex { uv: [u, -1.0] });
        verts.push(StringingRibbonVertex { uv: [u, 1.0] });
    }
    for i in 0..segs {
        let b = (i * 2) as u32;
        indices.extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
    }
    (verts, indices)
}

/// Extract catenary stringing & branching ooze-tree instances from travel moves
/// (`line_type == 0` or `14`) on the same Z-layer.
pub fn build_stringing_instances_from_travels(
    segments: &[crate::ToolpathSegmentInstance],
    min_span_mm: f32,
    severity: f32,
) -> Vec<StringingStrandInstance> {
    let sev = severity.clamp(0.0, 1.0);
    if sev <= 1e-4 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (idx, s) in segments.iter().enumerate() {
        if s.line_type != 0 && s.line_type != 14 {
            continue;
        }
        let dz = (s.end_pos[2] - s.start_pos[2]).abs();
        if dz > 0.35 {
            continue;
        }
        let dx = s.end_pos[0] - s.start_pos[0];
        let dy = s.end_pos[1] - s.start_pos[1];
        let span = (dx * dx + dy * dy).sqrt();
        if span < min_span_mm.max(2.0) {
            continue;
        }
        let seed = ((idx as u32).wrapping_mul(2654435761) >> 8) as f32 / 16777216.0;
        if seed > sev {
            continue;
        }
        let d_anchor = 0.15 + 0.10 * sev;
        let d_mid = 0.05 + 0.05 * (1.0 - (span / 60.0).clamp(0.0, 1.0));
        let sag_mm = (0.2 + span * 0.025).clamp(0.2, 2.0);
        let snap_ratio = if span > 40.0 { 0.35 + 0.40 * seed } else { 0.0 };
        out.push(StringingStrandInstance {
            start_and_diam: [s.start_pos[0], s.start_pos[1], s.start_pos[2], d_anchor],
            end_and_taper: [s.end_pos[0], s.end_pos[1], s.end_pos[2], d_mid],
            params: [sag_mm, snap_ratio, 0.0, seed],
        });
        // Add occasional branching "ooze tree" spike (30-60 deg upward along travel vector)
        if sev > 0.5 && seed < sev * 0.35 {
            let inv = 1.0 / span.max(1e-4);
            let branch_len = (1.5 + 6.5 * sev * seed).clamp(1.0, 10.0);
            let tip = [
                s.start_pos[0] + dx * inv * branch_len * 0.707,
                s.start_pos[1] + dy * inv * branch_len * 0.707,
                s.start_pos[2] + branch_len * 0.707,
            ];
            out.push(StringingStrandInstance {
                start_and_diam: [s.start_pos[0], s.start_pos[1], s.start_pos[2], d_anchor * 1.1],
                end_and_taper: [tip[0], tip[1], tip[2], 0.04],
                params: [0.0, 0.0, 1.0, seed * 1.73],
            });
        }
    }
    out
}

/// Bind group layout for `@group(2)` (`u_defects: DefectUniforms`, 448 B).
pub fn create_defects_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("defects-uniform-bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(
                    std::mem::size_of::<DefectUniforms>() as u64,
                ),
            },
            count: None,
        }],
    })
}

/// Vertex buffer layout for [`StringingRibbonVertex`] (location 0: `uv`).
pub fn stringing_vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x2];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<StringingRibbonVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// Instance buffer layout for [`StringingStrandInstance`] (locations 3..5).
pub fn stringing_instance_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32x4
    ];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<StringingStrandInstance>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &ATTRS,
    }
}

/// Alpha-blended instanced catenary-ribbon & ooze-tree pipeline (`stringing_v2.wgsl`).
pub fn create_stringing_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
    samples: u32,
    globals_bgl: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("stringing-v2-layout"),
        bind_group_layouts: &[Some(globals_bgl)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("stringing-v2"),
        source: wgpu::ShaderSource::Wgsl(STRINGING_V2_WGSL.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("stringing-v2-pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_stringing"),
            buffers: &[
                Some(stringing_vertex_buffer_layout()),
                Some(stringing_instance_buffer_layout()),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_stringing"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
        depth_stencil: Some(wgpu::DepthStencilState {
            format: crate::v2::V2_DEPTH_FORMAT,
            depth_write_enabled: Some(false),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defect_uniforms_is_448_bytes_and_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<DefectUniforms>(), 448);
        assert_eq!(std::mem::size_of::<DefectUniforms>() % 16, 0);
        assert_eq!(std::mem::offset_of!(DefectUniforms, shift_events), 320);
        assert_eq!(std::mem::offset_of!(DefectUniforms, drag_scar_xy), 384);
        assert_eq!(std::mem::offset_of!(DefectUniforms, drag_scar_cfg), 416);
        assert_eq!(std::mem::size_of::<DefectTelemetry>(), 32);
        assert_eq!(std::mem::size_of::<StringingStrandInstance>(), 48);
    }

    #[test]
    fn defect_shaders_pass_full_naga_validation() {
        let swept = composed_swept_v2_wgsl();
        let shadow = composed_shadow_v2_wgsl();
        for (name, src) in [
            ("composed_swept_v2.wgsl", swept.as_str()),
            ("composed_shadow_v2.wgsl", shadow.as_str()),
            ("stringing_v2.wgsl", STRINGING_V2_WGSL),
        ] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name} parses: {e:?}"));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} passes full naga validation: {e:?}"));
        }
    }
}
