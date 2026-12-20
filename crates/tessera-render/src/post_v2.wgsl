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
        vec3<f32>(0.9606198, 0.0105820, 0.0105939),
        vec3<f32>(0.0196084, 0.9696172, 0.0196084),
        vec3<f32>(0.0198060, 0.0197915, 0.9697857),
    );
    let agx_inv = mat3x3<f32>(
        vec3<f32>( 1.0414519, -0.0111384, -0.0111516),
        vec3<f32>(-0.0206395,  1.0319814, -0.0206405),
        vec3<f32>(-0.0208484, -0.0208334,  1.0318046),
    );
    let min_ev = -12.47393;
    let max_ev = 2.95;
    var val = agx_mat * max(linear_in, vec3<f32>(1e-6));
    val = clamp((log2(val) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    let x2 = val * val;
    let x4 = x2 * x2;
    val = 15.5 * x4 * x2 - 40.14 * x4 * val + 31.96 * x4 - 6.868 * x2 * val + 0.4298 * x2 + 0.1191 * val - 0.00232;
    val = clamp(val, vec3<f32>(0.0), vec3<f32>(1.0));
    // Punchy photographic look in AgX log-encoded space (preserves deep ruby crimson
    // saturation without salmon washout while keeping specular highlights silky).
    val = pow(max(val, vec3<f32>(1e-6)), vec3<f32>(1.23));
    let luma = dot(val, vec3<f32>(0.2126, 0.7152, 0.0722));
    val = clamp(vec3<f32>(luma) + 1.10 * (val - vec3<f32>(luma)), vec3<f32>(0.0), vec3<f32>(1.0));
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
    // Taper bilateral smoothing rapidly as completed_spp (post.dof_params.w) converges
    // and weight vertical taps (dy) tightly on PLA so 0.2mm horizontal layer lines are
    // NEVER smoothed out while Monte Carlo noise still cleans up horizontally.
    let pt_spp = post.dof_params.w;
    let spp_t = smoothstep(8.0, 64.0, pt_spp);
    let sig_scale = mix(0.85, 0.14, spp_t);
    let sig_s = mix(0.75, 1.15, dark_t) * mix(1.0, 0.45, spp_t);
    let sig_l = mix(0.022, 0.068, dark_t) * sig_scale;
    let sig_c = (mix(0.12, 0.22, dark_t) + pla_sat * 0.015) * sig_scale;
    let inv_2sig_s2 = 1.0 / (2.0 * sig_s * sig_s);
    let inv_2sig_l2 = 1.0 / (2.0 * sig_l * sig_l);
    let inv_2sig_c2 = 1.0 / (2.0 * sig_c * sig_c);
    let y_aniso = mix(1.0, 2.6, pla_sat);

    for (var dy = -2; dy <= 2; dy++) {
        let dy_w = f32(dy) * y_aniso;
        for (var dx = -2; dx <= 2; dx++) {
            if (dx == 0 && dy == 0) {
                continue;
            }
            let r2 = f32(dx * dx) + dy_w * dy_w;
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
    let denoised = max(exp2(acc / w_sum) - vec3<f32>(1.0), vec3<f32>(0.0));
    let blend = mix(1.0, 0.55, spp_t);
    return mix(center, denoised, blend);
}


// Perceptual-space FXAA edge anti-aliasing for 1x Tier 2A (Fast Photo) in-focus
// pixels: smooths 1-px stair-stepping on port-hole rims, gunwale edges, and bow
// silhouettes without blurring smooth interior shading or PEI texture.
fn fxaa_luma(c: vec3<f32>) -> f32 {
    let lg = sqrt(max(c, vec3<f32>(0.0)) / (vec3<f32>(1.0) + max(c, vec3<f32>(0.0))));
    return max(max(lg.r, lg.g), lg.b) * 0.65 + dot(lg, vec3<f32>(0.299, 0.587, 0.114)) * 0.35;
}

fn fxaa_hdr(px: vec2<i32>, vp_min: vec2<i32>, vp_max: vec2<i32>, c_m: vec3<f32>) -> vec3<f32> {
    let c_n  = textureLoad(hdr_tex, clamp(px + vec2<i32>( 0, -1), vp_min, vp_max), 0).rgb;
    let c_s  = textureLoad(hdr_tex, clamp(px + vec2<i32>( 0,  1), vp_min, vp_max), 0).rgb;
    let c_w  = textureLoad(hdr_tex, clamp(px + vec2<i32>(-1,  0), vp_min, vp_max), 0).rgb;
    let c_e  = textureLoad(hdr_tex, clamp(px + vec2<i32>( 1,  0), vp_min, vp_max), 0).rgb;
    let c_nw = textureLoad(hdr_tex, clamp(px + vec2<i32>(-1, -1), vp_min, vp_max), 0).rgb;
    let c_ne = textureLoad(hdr_tex, clamp(px + vec2<i32>( 1, -1), vp_min, vp_max), 0).rgb;
    let c_sw = textureLoad(hdr_tex, clamp(px + vec2<i32>(-1,  1), vp_min, vp_max), 0).rgb;
    let c_se = textureLoad(hdr_tex, clamp(px + vec2<i32>( 1,  1), vp_min, vp_max), 0).rgb;

    let lm  = fxaa_luma(c_m);
    let ln  = fxaa_luma(c_n);
    let ls  = fxaa_luma(c_s);
    let lw  = fxaa_luma(c_w);
    let le  = fxaa_luma(c_e);
    let lnw = fxaa_luma(c_nw);
    let lne = fxaa_luma(c_ne);
    let lsw = fxaa_luma(c_sw);
    let lse = fxaa_luma(c_se);

    let lmin = min(lm, min(min(ln, ls), min(lw, le)));
    let lmax = max(lm, max(max(ln, ls), max(lw, le)));
    let range = lmax - lmin;
    if (range < max(0.035, lmax * 0.11)) {
        return c_m;
    }

    let edge_h = abs(lnw + lne - 2.0 * ln) + 2.0 * abs(lw + le - 2.0 * lm) + abs(lsw + lse - 2.0 * ls);
    let edge_v = abs(lnw + lsw - 2.0 * lw) + 2.0 * abs(ln + ls - 2.0 * lm) + abs(lne + lse - 2.0 * le);
    let is_horiz = edge_h >= edge_v;

    // Pick the steeper normal side of the edge for FXAA 3.11 edge-span search.
    let g_pos = select(abs(le - lm), abs(ls - lm), is_horiz);
    let g_neg = select(abs(lw - lm), abs(ln - lm), is_horiz);
    let step_pos = g_pos >= g_neg;
    let edge_nb = select(
        select(c_w, c_e, step_pos),
        select(c_n, c_s, step_pos),
        is_horiz,
    );
    let l_nb = select(
        select(lw, le, step_pos),
        select(ln, ls, step_pos),
        is_horiz,
    );
    let l_edge = 0.5 * (lm + l_nb);
    let grad_scaled = max(g_pos, g_neg) * 0.25;
    let n_step = select(
        vec2<i32>(select(-1, 1, step_pos), 0),
        vec2<i32>(0, select(-1, 1, step_pos)),
        is_horiz,
    );
    let t_step = select(vec2<i32>(0, 1), vec2<i32>(1, 0), is_horiz);

    // Search along the edge tangent in both directions (1, 2, 4, 8 px) to find
    // stair-step endpoints for smooth diagonal silhouette & rim anti-aliasing.
    let offsets = array<i32, 4>(1, 2, 4, 8);
    var dist_p = 8.0;
    var end_p_luma = 0.0;
    var done_p = false;
    var dist_n = 8.0;
    var end_n_luma = 0.0;
    var done_n = false;
    for (var s = 0; s < 4; s++) {
        let off = offsets[s];
        if (!done_p) {
            let p_a = clamp(px + t_step * off, vp_min, vp_max);
            let p_b = clamp(p_a + n_step, vp_min, vp_max);
            let la = fxaa_luma(textureLoad(hdr_tex, p_a, 0).rgb);
            let lb = fxaa_luma(textureLoad(hdr_tex, p_b, 0).rgb);
            let d_luma = 0.5 * (la + lb) - l_edge;
            if (abs(d_luma) >= grad_scaled) {
                dist_p = f32(off);
                end_p_luma = d_luma;
                done_p = true;
            }
        }
        if (!done_n) {
            let n_a = clamp(px - t_step * off, vp_min, vp_max);
            let n_b = clamp(n_a + n_step, vp_min, vp_max);
            let la = fxaa_luma(textureLoad(hdr_tex, n_a, 0).rgb);
            let lb = fxaa_luma(textureLoad(hdr_tex, n_b, 0).rgb);
            let d_luma = 0.5 * (la + lb) - l_edge;
            if (abs(d_luma) >= grad_scaled) {
                dist_n = f32(off);
                end_n_luma = d_luma;
                done_n = true;
            }
        }
    }

    let is_center_smaller = lm < l_edge;
    let closest_is_p = dist_p < dist_n;
    let closer_d = min(dist_p, dist_n);
    let closer_end = select(end_n_luma, end_p_luma, closest_is_p);
    let good_span = (closer_end < 0.0) != is_center_smaller;
    let span_len = max(dist_p + dist_n, 1.0);
    let edge_blend = select(0.0, clamp(0.5 - closer_d / span_len, 0.0, 0.5), good_span) * 0.82;

    let l_avg = (2.0 * (ln + ls + lw + le) + (lnw + lne + lsw + lse)) / 12.0;
    let subpix = clamp(abs(l_avg - lm) / max(range, 1e-4), 0.0, 1.0);
    let subpix_blend = subpix * subpix * (3.0 - 2.0 * subpix) * 0.34;
    let blend = max(subpix_blend, edge_blend);
    return mix(c_m, edge_nb, blend);
}

// Full-resolution 2-px depth curvature edge definition for Tier 2A (Fast Photo):
// crisply defines the 1-2 px concave outer groove & convex crest of raised rims
// (like the Benchy port-hole collar) while staying strictly 0 on smooth curved
// hulls and depth silhouettes (zero bow banding, zero bullseye halo).
fn depth_rim_definition(px: vec2<i32>, vp_min: vec2<i32>, vp_max: vec2<i32>) -> f32 {
    let cz = linear_depth_mm(textureLoad(depth_tex, px, 0));
    if (cz >= post.depth_params.y * 0.99) {
        return 1.0;
    }
    let max_step = max(cz * 0.014, 1.15);
    let dirs = array<vec2<i32>, 4>(
        vec2<i32>(2, 0),
        vec2<i32>(0, 2),
        vec2<i32>(2, 2),
        vec2<i32>(2, -2),
    );
    var max_conc = 0.0;
    var max_conv = 0.0;
    for (var i = 0; i < 4; i++) {
        let d = dirs[i];
        let zp = linear_depth_mm(textureLoad(depth_tex, clamp(px + d, vp_min, vp_max), 0));
        let zn = linear_depth_mm(textureLoad(depth_tex, clamp(px - d, vp_min, vp_max), 0));
        if (abs(zp - cz) < max_step && abs(zn - cz) < max_step) {
            let avg_z = 0.5 * (zp + zn);
            // Smaller linear_depth_mm = closer to camera:
            // concave crease: center is farther (larger cz) than neighbor average.
            max_conc = max(max_conc, cz - avg_z);
            // convex crest: center is closer (smaller cz) than neighbor average.
            max_conv = max(max_conv, avg_z - cz);
        }
    }
    let crease = smoothstep(0.14, 0.42, max_conc) * 0.28;
    let crest = smoothstep(0.16, 0.46, max_conv) * 0.12;
    return clamp(1.0 - crease + crest, 0.68, 1.14);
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
                    let bw = w * (1.0 + min(lum * 0.08, 0.22));
                    sum_c += scol * bw;
                    sum_w += bw;
                }
                hdr = sum_c / sum_w;
            } else {
                hdr = fxaa_hdr(px, vp_min, vp_max, center_col) * depth_rim_definition(px, vp_min, vp_max);
            }
        } else {
            hdr = fxaa_hdr(px, vp_min, vp_max, center_col) * depth_rim_definition(px, vp_min, vp_max);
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
