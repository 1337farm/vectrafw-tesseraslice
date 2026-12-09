// V2 step 1 (CLAIM-1115): plate-only visibility probe.
//
// The v1 PBR stack boots clean and draws on desktop/headless, but the phone
// shows a black viewport with no error. Layer the renderer back on one part
// at a time: this shader draws ONLY the build plate (bright base, dark grid,
// orange border, red/green center cross) with flat direct colors — no
// lighting, no ACES, no tonemap. If the phone shows this plate, the surface /
// present path is healthy and the fault is in scene content or exposure; if
// the phone is still black, the fault is below the scene (surface, swapchain,
// present).
//
// Coordinate contract: world units are millimetres, Z-up like the v1
// plate chrome: the bed plane is z = 0 with x/y in 0..220 (bed center
// 110, 110). Display contract: the surface is Rgba8Unorm (no HW sRGB re-encode), so
// these constants are authored as final display colors, not linear light.

struct V2Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad: f32,
};

@group(0) @binding(0) var<uniform> u: V2Globals;

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec3<f32>) -> VertexOut {
    var out: VertexOut;
    out.world = pos;
    out.clip_position = u.view_proj * vec4<f32>(pos, 1.0);
    return out;
}

// Distance of point p from the nearest grid line, in cells: 0 on a line,
// 0.5 at a cell center. fract(p/cell - 0.5) folds every cell onto [-0.5, 0.5)
// with the line at 0; abs + min over axes keeps the nearer of the two lines.
fn line_d(p: vec2<f32>, cell: f32) -> f32 {
    let g = p / cell;
    let d = abs(fract(g - vec2<f32>(0.5)) - vec2<f32>(0.5));
    return min(d.x, d.y);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let wx = in.world.x;
    let wy = in.world.y;
    // Bed-centered coords: plate spans 0..220, center (110, 110).
    let px = wx - 110.0;
    let py = wy - 110.0;

    // Bright warm-gray bed: unmissable on a phone screen, dark grid reads on it.
    var col = vec3<f32>(0.75, 0.73, 0.70);

    let minor = 1.0 - smoothstep(0.0, 0.06, line_d(in.world.xy, 10.0));
    let major = 1.0 - smoothstep(0.0, 0.016, line_d(in.world.xy, 50.0));
    // Fade lines with camera distance so the far field cannot moire; the
    // plate base stays full bright to the horizon.
    let dist = length(in.world - u.camera_pos);
    let fade = clamp(1.0 - dist / 500.0, 0.0, 1.0);
    let line_col = mix(vec3<f32>(0.10, 0.12, 0.18), vec3<f32>(1.0, 0.55, 0.12), major);
    col = mix(col, line_col, clamp(minor + major, 0.0, 1.0) * fade);

    // Orange border band inside the plate edge.
    let edge = max(abs(px), abs(py));
    if (edge > 108.5) {
        col = vec3<f32>(0.95, 0.30, 0.08);
    }
    // Center cross through the bed center: X arm red (v1 X axis), Y arm
    // green (origin reads where they meet).
    if (min(abs(px), abs(py)) < 0.7) {
        if (abs(py) <= abs(px)) {
            col = vec3<f32>(0.90, 0.12, 0.12);
        } else {
            col = vec3<f32>(0.10, 0.70, 0.25);
        }
    }

    return vec4<f32>(col, 1.0);
}
