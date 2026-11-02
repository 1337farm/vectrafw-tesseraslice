//! Native wgpu renderer for the TesseraSlice extrusion preview.
//!
//! Rust-only, zero JS. The ground truth is the sliced toolpath data:
//! [`ToolpathSegmentInstance`] carries one hardware-instanced segment per
//! consecutive bead-vertex pair, and `slicer_pbr.wgsl` sweeps a unit tube
//! between the control points, shaped to the exact extrusion width and layer
//! height. No watertight CAD mesh is involved at any stage.

pub mod instance;
pub mod tube;

pub use instance::{
    build_instances_from_vertices, build_layer_instances, line_type_for_role_code,
    line_type_for_role_tag, BeadInput, ControlPoint, LineType, ToolpathSegmentInstance,
    INSTANCE_STRIDE_BYTES, VERTEX_STRIDE_BYTES,
};

pub use tube::{unit_tube_octagon, TubeMesh};

/// The photorealistic print WGSL shader (swept tubes + grazing PBR +
/// subsurface backlight + ACES). Single source included into the binary.
pub const SHADER_WGSL: &str = include_str!("slicer_pbr.wgsl");

/// Shared uniform block mirrored in `slicer_pbr.wgsl` (`Globals`).
/// 96 bytes, 16-byte aligned throughout.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Globals {
    /// Column-major view-projection matrix.
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],
    pub _pad0: f32,
    pub base_color: [f32; 3],
    pub subsurface_strength: f32,
}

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
pub fn create_render_pipeline(
    device: &wgpu::Device,
    color_format: wgpu::TextureFormat,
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
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        // Closed tubes, but culling is OFF by design: a flipped or degenerate
        // joint must never punch a hole in the preview.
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
    fn globals_uniform_is_96_bytes() {
        assert_eq!(std::mem::size_of::<Globals>(), 96);
        assert_eq!(std::mem::size_of::<Globals>() % 16, 0);
    }
}
