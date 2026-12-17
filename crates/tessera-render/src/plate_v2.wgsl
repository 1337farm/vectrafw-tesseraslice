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

struct ShadowUniforms {
    light_view_proj: mat4x4<f32>,
    params: vec4<f32>,
    flags: vec4<u32>,
};

@group(1) @binding(0) var<uniform> u_shadow: ShadowUniforms;
@group(1) @binding(1) var shadow_map: texture_depth_2d;
@group(1) @binding(2) var shadow_sampler: sampler_comparison;

fn sample_plate_shadow(world_pos: vec3<f32>) -> f32 {
    if (u_shadow.params.w < 0.5) {
        return 1.0;
    }
    let clip = u_shadow.light_view_proj * vec4<f32>(world_pos + vec3<f32>(0.0, 0.0, 0.08), 1.0);
    let ndc = clip.xyz / max(clip.w, 1e-6);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z <= 0.0 || ndc.z >= 1.0) {
        return 1.0;
    }
    let cmp_z = ndc.z - u_shadow.params.y;
    let r = u_shadow.params.x * 2.0;
    var sum = 0.0;
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv, cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( r,  0.0), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(-r,  0.0), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0,  r), cmp_z);
    sum += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>( 0.0, -r), cmp_z);
    return sum / 5.0;
}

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
    return line_cov(d, w);
}

// Coverage of a hairline at cell-distance `d` with screen-space width `w`
// (fwidth of the distance): a 1px core feathered over 1.5px, so lines stay
// smooth at any zoom or pixel density instead of popping between whole cells.
fn line_cov(d: f32, w: f32) -> f32 {
    let fw = max(w, 1e-4) * 1.5;
    return 1.0 - smoothstep(0.0, fw, d);
}

// No screen-space fade (CLAIM-1121): every line holds full strength at any
// distance or angle. Sub-pixel far-field cells may shimmer instead of
// moire-fading, per the no-fade preference: coverage is truth, not comfort.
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

    // Dark studio bed matching v1 background, so Tron neon grid lines pop.
    var col = vec3<f32>(0.035, 0.043, 0.063);

    let minor = max(axis_cov(in.world.x / 10.0), axis_cov(in.world.y / 10.0));
    // Shift 50 mm major grid by 10 mm (centered at 110, 110 -> lines at 10, 60, 110, 160, 210).
    let major = max(axis_cov(px / 50.0), axis_cov(py / 50.0));
    let kept = minor * (1.0 - major);
    col = mix(col, vec3<f32>(0.08, 0.52, 0.78), kept);
    col = mix(col, vec3<f32>(0.16, 0.82, 1.00), major);

    // Bright Tron neon cyan-white border band inside the plate edge (signed distance, AA edge).
    let b = max(abs(px), abs(py)) - 108.2;
    col = mix(col, vec3<f32>(0.35, 0.92, 1.00), band_cov(b, fwidth(b)));
    // Center cross through the bed center: X arm red (v1 X axis), Y arm
    // neon laser green (origin reads where they meet). The arm boundary is
    // a crisp X-wins-ties step (CLAIM-1153): the old smooth band_cov blend
    // painted a red-green gradient diamond at the center, so the middle
    // line read red AND green. `adb >= 0` matches the Rust mirror
    // `cross_is_red` (|y|<=|x|) exactly, ties included.
    let c = 0.7 - min(abs(px), abs(py));
    let adb = abs(px) - abs(py);
    let arm: f32 = select(0.0, 1.0, adb >= 0.0);
    let cross_col = mix(vec3<f32>(0.05, 0.95, 0.42), vec3<f32>(0.90, 0.22, 0.28), arm);
    col = mix(col, cross_col, band_cov(c, fwidth(c)));

    // Soft cast shadow from the printed model onto the build plate
    let plate_shadow = sample_plate_shadow(in.world);
    col *= mix(0.42, 1.0, plate_shadow);

    return vec4<f32>(col, 1.0);
}

// Below-plate look-through grid + axes: the one-sided plate culls its back
// faces, so looking up from underneath is completely transparent between lines
// while keeping the full minor/major Tron cyan grid, border, and red/green
// center cross visible over the clear color so Layer 0 can be inspected from below.
@fragment
fn fs_axes_below(in: VertexOut) -> @location(0) vec4<f32> {
    let px = in.world.x - 110.0;
    let py = in.world.y - 110.0;

    let minor = max(axis_cov(in.world.x / 10.0), axis_cov(in.world.y / 10.0));
    let major = max(axis_cov(px / 50.0), axis_cov(py / 50.0));

    let b = max(abs(px), abs(py)) - 108.2;
    let border_cov = band_cov(b, fwidth(b));

    let c = 0.7 - min(abs(px), abs(py));
    let cross_cov = band_cov(c, fwidth(c));

    let alpha = max(max(minor * 0.65, major * 0.85), max(border_cov * 0.90, cross_cov));
    if (alpha <= 0.01) { discard; }

    var col = vec3<f32>(0.08, 0.52, 0.78);
    col = mix(col, vec3<f32>(0.16, 0.82, 1.00), major);
    col = mix(col, vec3<f32>(0.35, 0.92, 1.00), border_cov);
    let adb = abs(px) - abs(py);
    let arm: f32 = select(0.0, 1.0, adb >= 0.0);
    let cross_col = mix(vec3<f32>(0.05, 0.95, 0.42), vec3<f32>(0.90, 0.22, 0.28), arm);
    col = mix(col, cross_col, cross_cov);
    return vec4<f32>(col, alpha);
}
