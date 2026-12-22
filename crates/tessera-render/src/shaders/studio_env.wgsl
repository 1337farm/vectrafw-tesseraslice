// Shared studio cyclorama backdrop & procedural studio environment reflection.
// Composed into Fast Photo (`realistic_v2`) and Render Photo (`pathtrace_v2`)
// so both modes share identical sky/horizon/IBL lighting.

fn eval_studio_backdrop(uv: vec2<f32>) -> vec3<f32> {
    let top_col = vec3<f32>(0.008, 0.014, 0.023);
    let mid_col = vec3<f32>(0.001, 0.004, 0.008);
    let bot_col = vec3<f32>(0.001, 0.004, 0.008);
    let t_hi = smoothstep(0.0, 0.56, uv.y);
    let t_lo = smoothstep(0.56, 1.0, uv.y);
    var col = mix(top_col, mid_col, t_hi);
    col = mix(col, bot_col, t_lo);
    // Subtle overhead studio softbox falloff on the dark seamless cyclorama.
    let d = (uv - vec2<f32>(0.48, 0.36)) * vec2<f32>(1.15, 1.50);
    col += vec3<f32>(0.005, 0.013, 0.021) * exp(-dot(d, d) * 3.2);
    // Restrained cool horizon separation behind the build plate (photographic parity).
    let hy = (uv.y - 0.54) * 4.0;
    let hx = (uv.x - 0.50) * 1.35;
    col += vec3<f32>(0.000, 0.002, 0.004) * exp(-(hy * hy + hx * hx));
    return col;
}

// Procedural workshop/studio environment reflection.
// Uses Chebyshev triple-angle `cos(3*az + 0.6)` (zero `atan2`).
fn eval_studio_env(dir: vec3<f32>) -> vec3<f32> {
    let d = normalize(dir);
    let up = clamp(d.z * 0.5 + 0.5, 0.0, 1.0);
    let zenith = vec3<f32>(0.46, 0.56, 0.72);
    let horizon = vec3<f32>(0.15, 0.25, 0.38);
    let nadir = vec3<f32>(0.04, 0.05, 0.07);
    var col = select(
        mix(nadir, horizon, smoothstep(0.0, 0.5, up)),
        mix(horizon, zenith, smoothstep(0.5, 1.0, up)),
        up >= 0.5,
    );
    let xy2 = d.x * d.x + d.y * d.y;
    var cos3p = 0.8253356;
    if (xy2 > 1e-12) {
        let inv_xy = inverseSqrt(xy2);
        let c = d.x * inv_xy;
        let s = d.y * inv_xy;
        let c3 = c * (4.0 * c * c - 3.0);
        let s3 = s * (3.0 - 4.0 * s * s);
        cos3p = c3 * 0.8253356 - s3 * 0.5646425;
    }
    col *= 0.72 + 0.28 * cos3p * cos(d.z * 4.5);
    return col * u_real.params.z;
}
