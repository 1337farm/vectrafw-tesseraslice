// V2 step 2 (beads): flat-shaded scene content over the V2 plate.
//
// The phone showed a black viewport with the v1 PBR stack while the V2
// plate probe draws fine (same surface / MSAA / depth / present path), so
// the prime suspect is the giant PBR shader (grazing geometry terms +
// ACES + dither: heavy register pressure, Tint/ANGLE compile risk), with
// the HDR resolve chain second. This shader draws the SAME per-panel
// instance buffers as v1 (same unit-tube mesh, same sweep frame math) but
// emits the role albedo flat: no lighting, no AO, no ACES, no tonemap.
// If flat beads show on the phone, the fault is the PBR shader compile
// (keep growing the flat V2 renderer); if not, it is in geometry/upload.
//
// Coordinate contract: world mm, Z-up, bed z = 0. Display contract: the
// surface is Rgba8Unorm (no HW sRGB re-encode); role colors come from the
// shared `Globals` uniform exactly like v1, so flat beads match v1 albedo
// choices (including the tint * base_color rule and flat-chrome rows).

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    // Visualization heatmap mode (mirrors slicer_pbr.wgsl): 0 = role
    // colors, 1..7 = baked per-instance heat albedo. Only .x is read.
    color_mode: vec4<u32>,
};

@group(0) @binding(0) var<uniform> u_globals: Globals;

struct VertexInput {
    @location(0) local_pos: vec3<f32>,
    // Locations 1 (normal) and 2 (bead profile) exist in the shared
    // unit-tube layout but the flat shader never reads them: undeclared
    // locations are simply not pulled.
};

struct InstanceInput {
    @location(3) start_pos: vec3<f32>,
    @location(4) line_type: u32,
    @location(5) end_pos: vec3<f32>,
    @location(6) extrusion_width: f32,
    @location(7) layer_height: f32,
    // Baked heat-mode albedo (linear-light RGB); zeros in role mode.
    @location(8) heat: vec3<f32>,
};

struct BeadOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) @interpolate(flat) line_type: u32,
    @location(1) @interpolate(flat) heat: vec3<f32>,
};

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> BeadOut {
    var out: BeadOut;

    // Same sweep frame as v1 `vs_main`: orthonormal basis along the
    // toolpath segment, unit-tube cross-section scaled by extrusion width
    // x layer height (with the 18% vertical overlap so stacked caps
    // interpenetrate instead of z-fighting).
    let seg_vec = instance.end_pos - instance.start_pos;
    let seg_len = max(length(seg_vec), 0.0001);
    let forward = seg_vec / seg_len;

    let up_ref = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(forward.z) > 0.99);
    let right = normalize(cross(forward, up_ref));
    let up = normalize(cross(right, forward));

    const VERTICAL_OVERLAP: f32 = 1.18;
    let radial_offset = (right * (vertex.local_pos.x * instance.extrusion_width))
                      + (up * (vertex.local_pos.y * instance.layer_height * VERTICAL_OVERLAP));
    let world_pos = instance.start_pos + (forward * (vertex.local_pos.z * seg_len)) + radial_offset;

    out.clip_position = u_globals.view_proj * vec4<f32>(world_pos, 1.0);
    out.line_type = instance.line_type;
    out.heat = instance.heat;
    return out;
}

// Role albedo lookup, copied verbatim from v1 `slicer_pbr.wgsl` (WGSL
// forbids dynamic indexing of the uniform array, hence the literal
// chain; row 12 falls through to the else like v1). Flat chrome rows
// (15..20) and brass (21) keep their hardcoded v1 colors.
fn role_albedo_for(line_type: u32, heat: vec3<f32>) -> vec3<f32> {
    var role_albedo: vec3<f32>;
    var flat_chrome = false;
    if (line_type == 0u) {
        role_albedo = u_globals.role_color[0].rgb;
    } else if (line_type == 1u) {
        role_albedo = u_globals.role_color[1].rgb;
    } else if (line_type == 2u) {
        role_albedo = u_globals.role_color[2].rgb;
    } else if (line_type == 3u) {
        role_albedo = u_globals.role_color[3].rgb;
    } else if (line_type == 4u) {
        role_albedo = u_globals.role_color[4].rgb;
    } else if (line_type == 5u) {
        role_albedo = u_globals.role_color[5].rgb;
    } else if (line_type == 6u) {
        role_albedo = u_globals.role_color[6].rgb;
    } else if (line_type == 7u) {
        role_albedo = u_globals.role_color[7].rgb;
    } else if (line_type == 8u) {
        role_albedo = u_globals.role_color[8].rgb;
    } else if (line_type == 9u) {
        role_albedo = u_globals.role_color[9].rgb;
    } else if (line_type == 10u) {
        role_albedo = u_globals.role_color[10].rgb;
    } else if (line_type == 11u) {
        role_albedo = u_globals.role_color[11].rgb;
    } else if (line_type == 13u) {
        role_albedo = u_globals.role_color[13].rgb;
    } else if (line_type == 14u) {
        role_albedo = u_globals.role_color[14].rgb;
    } else if (line_type == 15u) {
        role_albedo = vec3<f32>(0.015, 0.30, 0.56);
        flat_chrome = true;
    } else if (line_type == 16u) {
        role_albedo = vec3<f32>(0.035, 0.62, 0.98);
        flat_chrome = true;
    } else if (line_type == 17u) {
        role_albedo = vec3<f32>(0.0, 1.45, 0.45);
        flat_chrome = true;
    } else if (line_type == 18u) {
        role_albedo = vec3<f32>(1.0, 0.0, 0.0);
        flat_chrome = true;
    } else if (line_type == 19u) {
        role_albedo = vec3<f32>(0.0, 1.0, 0.0);
        flat_chrome = true;
    } else if (line_type == 20u) {
        role_albedo = vec3<f32>(0.0, 0.0, 1.0);
        flat_chrome = true;
    } else if (line_type == 21u) {
        role_albedo = vec3<f32>(0.5776, 0.3712, 0.0742);
    } else {
        role_albedo = u_globals.role_color[12].rgb;
    }
    var albedo = u_globals.base_color * role_albedo;
    if (flat_chrome) {
        albedo = role_albedo;
    }
    // Heatmap override (mirrors v1): baked albedo on toolpath roles.
    if (u_globals.color_mode.x != 0u && line_type <= 12u) {
        albedo = heat;
    }
    return albedo;
}

@fragment
fn fs_main(in: BeadOut) -> @location(0) vec4<f32> {
    return vec4<f32>(role_albedo_for(in.line_type, in.heat), 1.0);
}
