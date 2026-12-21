// V2 line preview (CLAIM-1154 Volumetric card, off state): the same
// per-panel instance buffers as the flat-bead pass drawn as 1px
// LineList centerlines instead of swept tubes — the GPU port of the
// retired v1 `chk-volumetric` lines mode (viewer/main.js pre-CLAIM-1140,
// plain role-color lines, no tubes).
//
// Coordinate contract: world mm, Z-up, bed z = 0 — same as bead_v2.
// Display contract: Rgba8Unorm final-display colors; albedo comes from
// the shared `Globals` palette exactly like bead_v2 (same role chain,
// same tint * base_color rule, same heat override), so lines match bead
// hues pixel-for-pixel. Droop/wave/smooth flags do not apply to lines
// (a line has no cross-section to sag, rib, or shade); the mask discard
// does, so the Feature Visibility Filter hides lines too.
//
// Pipeline contract: LineList topology, no vertex buffer (endpoints come
// from the instance + `vertex_index`), instance layout identical to
// `instance_buffer_layout` (locations 3..=8). One non-indexed draw of
// 2 vertices per instance.

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    // Mirrors bead_v2.wgsl: .x = heat mode, .y = feature-visibility
    // bitmask (bit N = line_type N drawn), .z = render-effect flags
    // (LINES bit selects this pipeline; never read here), .w unused.
    // Buffer stays 352 bytes (Rust packs the same vec4).
    color_mode: vec4<u32>,
};

@group(0) @binding(0) var<uniform> u_globals: Globals;

struct InstanceInput {
    @location(3) start_pos: vec3<f32>,
    @location(4) line_type: u32,
    @location(5) end_pos: vec3<f32>,
    @location(6) extrusion_width: f32,
    @location(7) layer_height: f32,
    // Baked heat-mode albedo (linear-light RGB); zeros in role mode.
    @location(8) heat: vec3<f32>,
};

struct LineOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) line_type: u32,
    @location(1) @interpolate(flat) heat: vec3<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, instance: InstanceInput) -> LineOut {
    var out: LineOut;
    // Endpoint select: vertex 0 = start, vertex 1 = end. Any vi >= 1
    // takes the end (the draw issues exactly 2 vertices per instance).
    let world_pos = select(instance.start_pos, instance.end_pos, vi >= 1u);
    out.clip_position = u_globals.view_proj * vec4<f32>(world_pos, 1.0);
    out.line_type = instance.line_type;
    out.heat = instance.heat;
    return out;
}

// Role albedo lookup, copied verbatim from bead_v2 `role_albedo_for`
// (WGSL forbids dynamic indexing of the uniform array, hence the literal
// chain; row 12 falls through to the else like v1). Flat chrome rows
// (15..20) and brass (21) keep their hardcoded v1 colors.
// role_albedo_for shared via shaders/role_albedo.wgsl.

@fragment
fn fs_main(in: LineOut) -> @location(0) vec4<f32> {
    // CLAIM-1154 Feature Visibility Filter: bit N of color_mode.y draws
    // line_type N (Rust `line_visible`; furniture/chrome rules match).
    if (in.line_type <= 21u && ((u_globals.color_mode.y >> in.line_type) & 1u) == 0u) {
        discard;
    }
    // No lighting on lines: the v1 lines mode was plain role-color
    // LineBasicMaterial, so flat albedo is the faithful look.
    return vec4<f32>(role_albedo_for(in.line_type, in.heat), 1.0);
}
