// Shared FDM bead geometry & world-space Nyquist normal helpers.
// Composed at compile time into shadow_v2, gbuffer_v2, swept_v2, and realistic_v2
// so every raster pass shares identical layer-shift displacement and world-space
// locked bead normals with zero camera-relative shading drift.

fn layer_shift_xy(z_mm: f32, bed_z_mm: f32, amount: f32) -> vec2<f32> {
    if (amount <= 1e-4) { return vec2<f32>(0.0); }
    let h = max(z_mm - bed_z_mm, 0.0);
    if (h < 0.30) { return vec2<f32>(0.0); }
    let lid = floor(h * 5.0);
    let wob = 0.032 * amount;
    var dx = wob * sin(h * 0.7853982) + (fract(sin(lid * 12.9898) * 43758.547) * 2.0 - 1.0) * 0.028 * amount;
    var dy = wob * cos(h * 0.7853982 + 1.4) + (fract(sin(lid * 78.233 + 1.7) * 43758.547) * 2.0 - 1.0) * 0.028 * amount;
    let step_amp = max((amount - 0.30) / 0.70, 0.0);
    if (h > 11.4) { dx += 0.30 * step_amp; dy -= 0.14 * step_amp; }
    if (h > 27.6) { dx -= 0.18 * step_amp; dy += 0.24 * step_amp; }
    return vec2<f32>(dx, dy);
}

fn is_horizontal_bead_role(line_type: u32) -> bool {
    return line_type == 3u || line_type == 4u || line_type == 5u || line_type == 8u || line_type == 9u;
}

// World-space locked Nyquist wall normal with smooth flat-cap zero-crossing.
// Never falls back to camera-relative view vectors so shadows and shading stay
// strictly locked in world space while orbiting.
fn resolve_bead_wall_normal(in_normal: vec3<f32>, geo_n: vec3<f32>, bead_resolve: f32) -> vec3<f32> {
    let z_damp = mix(0.0, 0.25, bead_resolve);
    let damp_n_raw = vec3<f32>(in_normal.x, in_normal.y, in_normal.z * z_damp);
    let dn_len = length(damp_n_raw);
    let wall_xy = select(geo_n, damp_n_raw / max(dn_len, 1e-6), dn_len > 1e-4);
    let cap_zero = smoothstep(0.22, 0.04, dn_len);
    let wall_n_mix = mix(wall_xy, geo_n, cap_zero);
    return wall_n_mix / max(length(wall_n_mix), 1e-6);
}
