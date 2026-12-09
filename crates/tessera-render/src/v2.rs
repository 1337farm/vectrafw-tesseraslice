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
/// Half-width of a minor line in cells (~0.6 mm); mirrors the shader's
/// `smoothstep(0.0, 0.06, ...)` edge.
pub const GRID_LINE_HALF_CELLS: f32 = 0.06;
/// Half-width of a major line in cells (~0.8 mm).
pub const GRID_MAJOR_HALF_CELLS: f32 = 0.016;
/// Inner edge of the orange border band in mm.
pub const BORDER_INNER_MM: f32 = 108.5;
/// Half-width of the center cross arms in mm.
pub const CROSS_HALF_MM: f32 = 0.7;
/// Camera distance in mm at which grid lines fully fade (plate base stays).
pub const GRID_FADE_DIST_MM: f32 = 500.0;

/// V2 plate shader source.
pub const PLATE_V2_WGSL: &str = include_str!("plate_v2.wgsl");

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
/// so the face normal is up even though the pipeline (like the tube one)
/// culls nothing.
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
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("plate-v2-layout"),
        bind_group_layouts: &[Some(globals_bgl)],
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
        // Single upward quad, but culling stays OFF by design (same rule as
        // the tube pipeline): a flipped plate must never vanish.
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
            count: samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// Distance of `p_mm` from the nearest grid line, in cells: 0 on a line,
/// 0.5 at a cell center. Rust mirror of the shader's `line_d` per axis:
/// `fract(p/cell - 0.5)` folds every cell onto [0, 1) with the line at
/// fract = 0.5, so `|fract - 0.5|` is the cell-distance.
pub fn grid_line_dist(p_mm: f32, cell_mm: f32) -> f32 {
    ((p_mm / cell_mm - 0.5).fract() - 0.5).abs()
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    // Hermite S-curve, the WGSL smoothstep formula.
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Minor-grid line weight (0..1) at bed coords, mirroring the shader core
/// (no distance fade here: fade is view-dependent, pinned by geometry).
pub fn grid_minor_weight(x_mm: f32, y_mm: f32) -> f32 {
    let m = grid_line_dist(x_mm, GRID_CELL_MM).min(grid_line_dist(y_mm, GRID_CELL_MM));
    1.0 - smoothstep(0.0, GRID_LINE_HALF_CELLS, m)
}

/// Major-grid (50 mm) line weight (0..1) at bed coords.
pub fn grid_major_weight(x_mm: f32, y_mm: f32) -> f32 {
    let m = grid_line_dist(x_mm, GRID_MAJOR_MM).min(grid_line_dist(y_mm, GRID_MAJOR_MM));
    1.0 - smoothstep(0.0, GRID_MAJOR_HALF_CELLS, m)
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
    fn minor_grid_pins_on_line_and_center() {
        // x = 20 sits on a 10 mm line, z = 25 at a cell center: full weight.
        assert_eq!(grid_minor_weight(20.0, 25.0), 1.0);
        // Both at cell centers: no line.
        assert_eq!(grid_minor_weight(25.0, 35.0), 0.0);
        // 0.3 mm off the line = half the 0.06-cell edge: ~half weight.
        let w = grid_minor_weight(20.3, 25.0);
        assert!((w - 0.5).abs() < 1e-5, "half weight, got {w}");
    }

    #[test]
    fn major_grid_pins_on_50mm_lines() {
        assert_eq!(grid_major_weight(50.0, 33.0), 1.0);
        assert_eq!(grid_major_weight(25.0, 25.0), 0.0);
        // 50 mm lines coincide with minor lines: both weights agree there.
        assert_eq!(grid_minor_weight(50.0, 100.0), 1.0);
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
}
