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

// Per-axis line coverage. `g` is the bed coordinate in cells (NOT folded):
// its screen derivative is exact at any sampling rate, unlike fwidth of
// the folded sawtooth, which aliases to ~0 exactly when cells-per-pixel
// goes integral (the horizon) and would leave full-bright moire. Each
// axis gets its own width, then the caller takes the nearer line.
fn axis_cov(g: f32) -> f32 {
    let w = fwidth(g);
    let d = abs(fract(g - 0.5) - 0.5);
    return line_cov(d, w) * aa_fade(w);
}

// Coverage of a hairline at cell-distance `d` with screen-space width `w`
// (fwidth of the distance): a 1px core feathered over 1.5px, so lines stay
// smooth at any zoom or pixel density instead of popping between whole cells.
fn line_cov(d: f32, w: f32) -> f32 {
    let fw = max(w, 1e-4) * 1.5;
    return 1.0 - smoothstep(0.0, fw, d);
}

// Screen-space fade: once a cell covers less than ~2px (`w` = fwidth of
// the cell-distance > 0.5), its line is sub-pixel and can only shimmer —
// fade it out before the far field can moire, instead of drawing noise.
fn aa_fade(w: f32) -> f32 {
    return 1.0 - smoothstep(0.35, 0.65, w);
}
// feathered over +/-1.5px exactly like the lines.
// Coverage of a filled band whose signed distance is `s` (positive inside),
// feathered over +/-1.5px exactly like the lines.
fn band_cov(s: f32, w: f32) -> f32 {
    let fw = max(w, 1e-4) * 1.5;
    return smoothstep(-fw, fw, s);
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

    let minor = max(axis_cov(in.world.x / 10.0), axis_cov(in.world.y / 10.0));
    let major = max(axis_cov(in.world.x / 50.0), axis_cov(in.world.y / 50.0));
    // Staggered distance fade (analytic, monotonic — the backstop the
    // screen-space fade cannot give): minors dissolve first, then majors,
    // both to plane color well before the far edge. Near-field framing
    // (dist < ~120 mm) keeps full lines; zoom-outs lean on aa_fade.
    let dist = length(in.world - u.camera_pos);
    let minor_dist = 1.0 - smoothstep(110.0, 170.0, dist);
    let major_dist = 1.0 - smoothstep(140.0, 200.0, dist);
    let line_col = mix(vec3<f32>(0.10, 0.12, 0.18), vec3<f32>(1.0, 0.55, 0.12), major * major_dist);
    col = mix(col, line_col, clamp(minor * minor_dist + major * major_dist, 0.0, 1.0));

    // Orange border band inside the plate edge (signed distance, AA edge).
    let b = max(abs(px), abs(py)) - 108.5;
    col = mix(col, vec3<f32>(0.95, 0.30, 0.08), band_cov(b, fwidth(b)));
    // Center cross through the bed center: X arm red (v1 X axis), Y arm
    // green (origin reads where they meet). The arm boundary is the
    // diagonal |px|=|py|, feathered like everything else so the corner
    // where the arms meet cannot sawtooth.
    let c = 0.7 - min(abs(px), abs(py));
    let adb = abs(px) - abs(py);
    let arm = band_cov(adb, fwidth(adb));
    let cross_col = mix(vec3<f32>(0.10, 0.70, 0.25), vec3<f32>(0.90, 0.12, 0.12), arm);
    col = mix(col, cross_col, band_cov(c, fwidth(c)));

    return vec4<f32>(col, 1.0);
}
