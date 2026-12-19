// Realistic Mode HDR post-process & display blit -> non-sRGB `Rgba8Unorm`.
//
// - Tier 2A (`is_pathtraced == 0`): reads 1x resolved `rgba16float` HDR color +
//   1x Reversed-Z `depth32float`, applies physical thin-lens 16-tap Vogel-disk
//   Bokeh Depth of Field (with foreground/background CoC separation so sharp
//   foreground prints don't bleed into the blurred PEI/backdrop).
// - Tier 2B (`is_pathtraced != 0`): reads progressive `rgba32float` path-tracer
//   accumulation buffer via `textureLoad` (already includes exact thin-lens DoF
//   and sub-pixel anti-aliasing).
// - Both paths share exposure, AgX (Punchy look) tone mapping, subtle vignette,
//   piecewise `srgb_encode`, and half-LSB dither (zero dark-backdrop banding).

const PI: f32 = 3.14159265359;

struct PostUniforms {
    // Inclusive [min_x, min_y, max_x, max_y] pixel bounds of active panel.
    vp_bounds: vec4<i32>,
    // [focus_dist_mm, aperture_radius_mm, focal_scale_y_px, dof_enabled (0/1)]
    dof_params: vec4<f32>,
    // [near_mm, far_mm, exposure, is_pathtraced (0/1)]
    depth_params: vec4<f32>,
    // [vp_x, vp_y, inv_vp_w, inv_vp_h]
    vp_uv: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post: PostUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var pt_tex: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    )[vi];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    return out;
}

fn linear_depth_mm(rev_z: f32) -> f32 {
    let near = post.depth_params.x;
    let far = post.depth_params.y;
    if (rev_z <= 0.0) {
        return far;
    }
    return (near * far) / max(rev_z * (far - near) + near, 1e-6);
}

fn signed_coc_px(z_mm: f32) -> f32 {
    let focus = max(post.dof_params.x, 1.0);
    let aperture = post.dof_params.y;
    let scale = post.dof_params.z; // 0.5 * proj[1][1] * vp_h
    // Thin-lens CoC radius in pixels (positive = behind focus, negative = in front).
    let coc = (aperture * (z_mm - focus) / max(z_mm, 1.0)) * (scale / focus);
    return clamp(coc, -12.0, 12.0);
}

fn ign(pixel: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(0.06711056 * pixel.x + 0.00583715 * pixel.y));
}

// AgX tone mapping with subtle Punchy look (smooth specular highlight roll-off).
fn agx_punchy_tonemap(linear_in: vec3<f32>) -> vec3<f32> {
    // Gentler 55% AgX inset matrix preserves vivid primary-red highlight headroom
    // (reaching sRGB ~242 without salmon/milky G+B bleed) while keeping neutral & gold PEI identical.
    let agx_mat = mat3x3<f32>(
        vec3<f32>(0.9133635, 0.0232805, 0.0233066),
        vec3<f32>(0.0431385, 0.9331578, 0.0431385),
        vec3<f32>(0.0435731, 0.0435414, 0.9335286),
    );
    let agx_inv = mat3x3<f32>(
        vec3<f32>( 1.0973390, -0.0261546, -0.0261877),
        vec3<f32>(-0.0484651,  1.0751009, -0.0484706),
        vec3<f32>(-0.0489585, -0.0489238,  1.0746875),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var val = agx_mat * max(linear_in, vec3<f32>(1e-6));
    val = clamp((log2(val) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    let x2 = val * val;
    let x4 = x2 * x2;
    val = 15.5 * x4 * x2 - 40.14 * x4 * val + 31.96 * x4 - 6.868 * x2 * val + 0.4298 * x2 + 0.1191 * val - 0.00232;
    val = clamp(val, vec3<f32>(0.0), vec3<f32>(1.0));
    // Punchy photographic look in AgX log-encoded space (preserves deep ruby crimson
    // saturation without salmon washout while keeping specular highlights silky).
    val = pow(max(val, vec3<f32>(1e-6)), vec3<f32>(1.10));
    let luma = dot(val, vec3<f32>(0.2126, 0.7152, 0.0722));
    val = clamp(vec3<f32>(luma) + 1.14 * (val - vec3<f32>(luma)), vec3<f32>(0.0), vec3<f32>(1.0));
    return clamp(agx_inv * pow(max(val, vec3<f32>(1e-6)), vec3<f32>(2.2)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_encode(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    let lo = x * 12.92;
    let hi = vec3<f32>(1.055) * pow(max(x, vec3<f32>(0.0031308)), vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn dither_lsb(px: u32, py: u32) -> f32 {
    var h = (px * 0x85EBCA6Bu) ^ (py * 0xC2B2AE35u);
    h = h ^ (h >> 13u);
    h = h * 0x5BD1E995u;
    h = h ^ (h >> 15u);
    return (f32(h >> 8u) / 16777216.0 - 0.5) / 255.0;
}

// Edge-preserving HDR firefly suppression + 5x5 log-space bilateral denoiser
// for progressive path-traced frames. Eliminates residual Monte Carlo grain
// in dark crevices and DoF bokeh while keeping bead layer lines, specular
// highlights, and the PEI cyan LED perimeter razor-sharp.
fn pt_luma(c: vec3<f32>) -> f32 {
    return max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0);
}

fn denoise_pt_hdr(px: vec2<i32>, vp_min: vec2<i32>, vp_max: vec2<i32>) -> vec3<f32> {
    var center = max(textureLoad(pt_tex, px, 0).rgb, vec3<f32>(0.0));
    let c_lum = pt_luma(center);

    // Stage 1: 3x3 RGB-channel & luminance outlier/firefly clamp (catches both
    // bright white spikes and isolated chromatic bounce fireflies on the PEI plate).
    var nb_max_rgb = vec3<f32>(0.0);
    var nb_sum = vec3<f32>(0.0);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            if (dx == 0 && dy == 0) {
                continue;
            }
            let s = max(textureLoad(pt_tex, clamp(px + vec2<i32>(dx, dy), vp_min, vp_max), 0).rgb, vec3<f32>(0.0));
            nb_max_rgb = max(nb_max_rgb, s);
            nb_sum += s;
        }
    }
    let nb_avg = nb_sum * 0.125;
    // Clamp only extreme Monte Carlo firefly outliers so crisp 1-2px powder-coated
    // PEI metallic specular glints survive intact.
    let rgb_cap = max(nb_max_rgb * 2.4, nb_avg * 4.2) + vec3<f32>(0.14);
    center = min(center, rgb_cap);

    // Stage 2: 5x5 edge-preserving bilateral filter in perceptual log2(1 + HDR) space.
    let c_log = log2(vec3<f32>(1.0) + center);
    let c_ll = pt_luma(c_log);
    let c_max = max(c_log.r, max(c_log.g, c_log.b));
    let c_chr = c_log / max(c_max + 0.06, 0.06);

    var acc = c_log;
    var w_sum = 1.0;
    // Shadow & filament-chroma adaptive bilateral sigmas: razor-tight on metallic
    // PEI glints and sharp layer-line edges, smoother on satin-red PLA midtones and
    // dark interior-hull shadows so printed walls look silky instead of speckled.
    let dark_t = 1.0 - smoothstep(0.04, 0.22, c_ll);
    let pla_sat = smoothstep(0.30, 0.72, (center.r - max(center.g, center.b)) / max(center.r, 0.04));
    let sig_s = mix(0.82, 1.35, dark_t);
    let sig_l = mix(0.048, 0.130, dark_t) + pla_sat * 0.005;
    let sig_c = mix(0.14, 0.26, dark_t) + pla_sat * 0.025;
    let inv_2sig_s2 = 1.0 / (2.0 * sig_s * sig_s);
    let inv_2sig_l2 = 1.0 / (2.0 * sig_l * sig_l);
    let inv_2sig_c2 = 1.0 / (2.0 * sig_c * sig_c);

    for (var dy = -2; dy <= 2; dy++) {
        for (var dx = -2; dx <= 2; dx++) {
            if (dx == 0 && dy == 0) {
                continue;
            }
            let r2 = f32(dx * dx + dy * dy);
            let spx = clamp(px + vec2<i32>(dx, dy), vp_min, vp_max);
            let s_raw = max(textureLoad(pt_tex, spx, 0).rgb, vec3<f32>(0.0));
            let s_log = log2(vec3<f32>(1.0) + s_raw);
            let s_ll = pt_luma(s_log);
            let s_max = max(s_log.r, max(s_log.g, s_log.b));
            let s_chr = s_log / max(s_max + 0.06, 0.06);
            let dl = s_ll - c_ll;
            let dc = s_chr - c_chr;
            let w = exp(-r2 * inv_2sig_s2 - (dl * dl) * inv_2sig_l2 - dot(dc, dc) * inv_2sig_c2);
            acc += s_log * w;
            w_sum += w;
        }
    }
    return max(exp2(acc / w_sum) - vec3<f32>(1.0), vec3<f32>(0.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let vp_min = post.vp_bounds.xy;
    let vp_max = post.vp_bounds.zw;
    let px = clamp(vec2<i32>(floor(in.pos.xy)), vp_min, vp_max);
    let puv = (in.pos.xy - post.vp_uv.xy) * post.vp_uv.zw;

    var hdr = vec3<f32>(0.0);
    if (post.depth_params.w > 1.5) {
        // Dynamic Tier 3 scaled Render blit: bilinearly sample the scaled panel
        // sub-rect [dof_params.xy .. dof_params.zw] inside `hdr_tex`.
        let s_min = post.dof_params.xy;
        let s_max = post.dof_params.zw;
        let s_lo = vec2<i32>(s_min);
        let s_hi = max(vec2<i32>(s_max) - vec2<i32>(1), s_lo);
        let fcoord = s_min + puv * max(s_max - s_min, vec2<f32>(1.0)) - vec2<f32>(0.5);
        let p0 = clamp(vec2<i32>(floor(fcoord)), s_lo, s_hi);
        let p1 = clamp(p0 + vec2<i32>(1), s_lo, s_hi);
        let fr = clamp(fcoord - vec2<f32>(p0), vec2<f32>(0.0), vec2<f32>(1.0));
        let c00 = textureLoad(hdr_tex, p0, 0).rgb;
        let c10 = textureLoad(hdr_tex, vec2<i32>(p1.x, p0.y), 0).rgb;
        let c01 = textureLoad(hdr_tex, vec2<i32>(p0.x, p1.y), 0).rgb;
        let c11 = textureLoad(hdr_tex, p1, 0).rgb;
        hdr = mix(mix(c00, c10, fr.x), mix(c01, c11, fr.x), fr.y);
    } else if (post.depth_params.w > 0.5) {
        hdr = denoise_pt_hdr(px, vp_min, vp_max);
    } else {
        let center_col = textureLoad(hdr_tex, px, 0).rgb;
        if (post.dof_params.w > 0.25 && post.dof_params.y > 0.0) {
            let cz = linear_depth_mm(textureLoad(depth_tex, px, 0));
            let c_coc = signed_coc_px(cz);
            let max_r = abs(c_coc);
            if (max_r > 0.35) {
                let phi0 = ign(vec2<f32>(px)) * (2.0 * PI);
                var dir = vec2<f32>(cos(phi0), sin(phi0));
                const CG: f32 = -0.73736888; // cos(golden_angle)
                const SG: f32 =  0.67549029; // sin(golden_angle)
                let tap_count = select(8u, 16u, post.dof_params.w > 0.75);
                let inv_taps = 1.0 / f32(tap_count);
                var sum_c = center_col;
                var sum_w = 1.0;
                for (var i = 0u; i < tap_count; i++) {
                    let frac = sqrt((f32(i) + 0.5) * inv_taps);
                    let r = frac * max_r;
                    let spx = clamp(px + vec2<i32>(round(dir * r)), vp_min, vp_max);
                    dir = vec2<f32>(dir.x * CG - dir.y * SG, dir.x * SG + dir.y * CG);
                    let sz = linear_depth_mm(textureLoad(depth_tex, spx, 0));
                    let s_coc = signed_coc_px(sz);
                    // Reject sharp foreground samples when blurring a background pixel.
                    var w = smoothstep(r - 0.8, r + 0.8, abs(s_coc));
                    if (sz < cz - 1.5 && abs(s_coc) < max_r * 0.5) {
                        w = 0.0;
                    }
                    if (w <= 1e-4) {
                        continue;
                    }
                    // Slight HDR specular bokeh highlight lift.
                    let scol = textureLoad(hdr_tex, spx, 0).rgb;
                    let lum = max(dot(scol, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0);
                    let bw = w * (1.0 + min(lum * 0.25, 0.75));
                    sum_c += scol * bw;
                    sum_w += bw;
                }
                hdr = sum_c / sum_w;
            } else {
                hdr = center_col;
            }
        } else {
            hdr = center_col;
        }
    }

    // Subtle photographic lens vignette.
    let vd = (puv - vec2<f32>(0.5)) * 1.414;
    let vig = 1.0 - dot(vd, vd) * 0.14;
    let exposed = max(hdr * post.depth_params.z * vig, vec3<f32>(0.0));
    let mapped = srgb_encode(agx_punchy_tonemap(exposed));
    let dith = dither_lsb(u32(px.x), u32(px.y));
    return vec4<f32>(clamp(mapped + vec3<f32>(dith), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
