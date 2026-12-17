// Swept-tube v2 bead shader: renders continuous parallel-transport swept
// hulls (`sweep::SweptVertex`) with smooth normals, feature-mask discard,
// and role/heat albedo matching `bead_v2.wgsl`.
//
// IMPORTANT: `Globals` MUST match `tessera_render::Globals` (352 bytes) and
// `bead_v2.wgsl` field-for-field so `role_color` (offset 96) and `color_mode`
// (offset 336) align with the uniform buffer uploaded by `make_globals`.

struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    // .x = heat mode (0 = role colors, 1..7 = heat),
    // .y = feature-visibility bitmask (bit N = line_type N drawn),
    // .z = render-effect flags (bit 0 = smooth lambert),
    // .w = unused.
    color_mode: vec4<u32>,
};

@group(0) @binding(0)
var<uniform> u_globals: Globals;

struct SweptVertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) heat: vec3<f32>,
    @location(3) line_type: u32,
};

struct SweptOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) heat: vec3<f32>,
    @location(2) @interpolate(flat) line_type: u32,
    @location(3) world_pos: vec3<f32>,
};

@vertex
fn vs_main(v: SweptVertexInput) -> SweptOut {
    var out: SweptOut;
    out.clip_position = u_globals.view_proj * vec4<f32>(v.pos, 1.0);
    out.normal = v.normal;
    out.heat = v.heat;
    out.line_type = v.line_type;
    out.world_pos = v.pos;
    return out;
}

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
        role_albedo = vec3<f32>(1.10, 0.52, 0.08);
        flat_chrome = true;
    } else if (line_type == 19u) {
        role_albedo = vec3<f32>(1.50, 0.14, 0.10);
        flat_chrome = true;
    } else if (line_type == 20u) {
        role_albedo = vec3<f32>(0.08, 0.10, 0.12);
        flat_chrome = true;
    } else if (line_type == 21u) {
        role_albedo = vec3<f32>(0.90, 0.72, 0.28);
        flat_chrome = true;
    } else {
        role_albedo = u_globals.role_color[0].rgb;
    }
    if (u_globals.color_mode.x != 0u && line_type <= 12u) {
        return heat;
    }
    return role_albedo;
}

@fragment
fn fs_main(in: SweptOut) -> @location(0) vec4<f32> {
    // Compute screen-space normal variation in uniform control flow (before
    // discard) so Tint/WebGPU uniformity validation is satisfied. Rapid normal
    // change across tight bead seams and Gyroid saddle pockets drives subtle
    // micro-crevice ambient occlusion.
    let n_fw = length(fwidth(in.normal));

    if (in.line_type <= 21u && ((u_globals.color_mode.y >> in.line_type) & 1u) == 0u) {
        discard;
    }
    let albedo = role_albedo_for(in.line_type, in.heat);

    // Keep UI chrome (15..=21: bed chrome, nozzle reticle, brass tip) and
    // flat-shaded mode (Smooth toggle off) crisp and unlit.
    if (in.line_type >= 15u || (u_globals.color_mode.z & 1u) == 0u) {
        return vec4<f32>(albedo, 1.0);
    }

    let nl = length(in.normal);
    let n = select(vec3<f32>(0.0, 0.0, 1.0), in.normal / max(nl, 1e-6), nl > 1e-6);
    let v_vec = u_globals.camera_pos - in.world_pos;
    let vl = length(v_vec);
    let v = select(vec3<f32>(0.0, 0.0, 1.0), v_vec / max(vl, 1e-6), vl > 1e-6);

    // 1. Analytic multi-scale Ambient Occlusion (zero extra GPU passes):
    //    - Underside self-occlusion: downward-facing bead halves sit in the
    //      shadow of the bead above and the layer stack below.
    //    - Micro-crevice AO: normal convergence at stacked layer grooves and
    //      tight Gyroid saddle pinches darkens crevices softly.
    //    - Bed-contact AO: gentle grounding shadow near z = 0..4.5 mm.
    //    - Cavity AO: interior infill/inner walls receive slightly less sky.
    let under_ao = mix(0.52, 1.0, smoothstep(-0.95, 0.45, n.z));
    let crevice_ao = 1.0 - clamp(n_fw * 0.16, 0.0, 0.24);
    let bed_ao = mix(0.82, 1.0, smoothstep(0.0, 4.5, in.world_pos.z));
    let cavity_ao = select(
        1.0,
        select(0.92, 0.86, in.line_type == 4u),
        in.line_type == 2u || in.line_type == 4u || in.line_type == 11u,
    );
    let ao = under_ao * crevice_ao * bed_ao * cavity_ao;

    // 2. Three-point studio lighting with soft wrapped key shadow:
    //    - Warm overhead key light with soft wrap (mimics diffused softbox +
    //      slight polymer translucency so shadow terminators aren't harsh).
    let l_key = normalize(vec3<f32>(0.42, -0.52, 0.74));
    let ndl_key = dot(n, l_key);
    let soft_key = clamp((ndl_key + 0.28) / 1.28, 0.0, 1.0);
    // Soft self-shadow ramp that deepens smoothly on faces turned away from key
    let key_shadow = mix(0.26, 1.0, smoothstep(0.0, 0.85, soft_key));
    let key_light = vec3<f32>(1.04, 0.99, 0.94) * (soft_key * key_shadow * 0.78);

    //    - Cool hemisphere sky / warm bed-bounce ambient (tinted by AO)
    let hemi_t = clamp(n.z * 0.5 + 0.5, 0.0, 1.0);
    let hemi_light = mix(vec3<f32>(0.16, 0.17, 0.21), vec3<f32>(0.38, 0.42, 0.49), hemi_t) * ao;

    //    - Soft cool back-rim fill to carve 3D depth on curved walls & gyroids
    let l_rim = normalize(vec3<f32>(-0.62, 0.58, 0.42));
    let ndl_rim = max(dot(n, l_rim), 0.0);
    let rim_light = vec3<f32>(0.20, 0.25, 0.34) * (ndl_rim * 0.38 * ao);

    // 3. Satin PLA/PETG specular highlight (Blinn-Phong + Schlick Fresnel)
    let h_key = normalize(l_key + v);
    let ndh = max(dot(n, h_key), 0.0);
    let ndv = max(dot(n, v), 0.0);
    let fresnel = 0.04 + 0.24 * pow(1.0 - ndv, 4.0);
    let spec_lobe = pow(ndh, 38.0) * key_shadow * ao;
    let specular = vec3<f32>(1.0, 0.98, 0.95) * (spec_lobe * (0.22 + fresnel * 0.8));

    // 4. Subtle polymer rim sheen / subsurface edge scatter
    let sss = pow(max(dot(v, -l_key), 0.0), 3.0) * (1.0 - ndv) * 0.07 * ao;

    var lit = albedo * (key_light + hemi_light + rim_light + vec3<f32>(sss)) + specular;
    // Soft highlight rolloff so bright specular peaks never clip harshly
    lit = lit / (vec3<f32>(1.0) + max(lit - vec3<f32>(0.85), vec3<f32>(0.0)) * 0.55);
    return vec4<f32>(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
