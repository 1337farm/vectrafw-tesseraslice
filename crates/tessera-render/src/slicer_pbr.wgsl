struct Globals {
    view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    _pad0: f32,
    base_color: vec3<f32>,
    subsurface_strength: f32,
    role_color: array<vec4<f32>, 15>,
    // Visualization heatmap mode: 0 = role/feature colors, 1..7 = heat
    // modes (velocity, thermal, fan, Z-layer, vol. flow, weld healing,
    // backpressure). vec4<u32> so Rust repr(C) and WGSL agree on offsets;
    // only .x is read.
    // CLAIM-1154: .y = feature-visibility bitmask (see `shade()` discard);
    // .z render flags are v2-only. Buffer stays 352 bytes either way.
    color_mode: vec4<u32>,
};

@group(0) @binding(0) var<uniform> u_globals: Globals;

struct VertexInput {
    @location(0) local_pos: vec3<f32>,   // Unit tube: xy in [-0.5, 0.5], z in [0.0, 1.0]
    @location(1) local_normal: vec3<f32>,
    @location(2) bead_profile: f32,      // -1.0 (layer bottom) to 1.0 (layer top)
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

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) segment_dir: vec3<f32>,
    @location(3) bead_profile: f32,
    @location(4) @interpolate(flat) line_type: u32,
    @location(5) @interpolate(flat) heat: vec3<f32>,
};

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    let seg_vec = instance.end_pos - instance.start_pos;
    let seg_len = max(length(seg_vec), 0.0001);
    let forward = seg_vec / seg_len;

    // Build orthonormal basis along the G-code toolpath segment (Z-up world)
    let up_ref = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(forward.z) > 0.99);
    let right = normalize(cross(forward, up_ref));
    let up = normalize(cross(right, forward));

    // Scale unit tube cross-section by extrusion width and layer height.
    // Vertical overlap (interpenetration, not exact touch): adjacent layers'
    // tube caps are spaced exactly one layer height apart with half-height
    // h/2, so without overlap the cap planes are coplanar across the whole
    // contact patch — z-fighting everywhere they meet plus hairline light
    // leaks from float error. 18% extra height (~0.04 mm at h=0.228) buries
    // each cap inside its neighbour like real extrudate squish; faces are no
    // longer coplanar so neither artifact can form. Normals stay on the true
    // (unscaled) shape so lighting does not change, only occupancy.
    const VERTICAL_OVERLAP: f32 = 1.18;
    let radial_offset = (right * (vertex.local_pos.x * instance.extrusion_width))
                      + (up * (vertex.local_pos.y * instance.layer_height * VERTICAL_OVERLAP));
    let world_pos = instance.start_pos + (forward * (vertex.local_pos.z * seg_len)) + radial_offset;

    // End-cap centers (`unit_tube_ngon` cap fans, `local_pos.xy == 0`) carry
    // axial normals, not radial ones: the inverse-transpose rescale below
    // would normalize a zero vector (NaN lighting on every sealed joint).
    // Start cap (`z == 0`) faces back along the segment, end cap (`z == 1`)
    // faces forward — exactly closing the tube the packet sweep leaves open.
    let is_cap_center = dot(vertex.local_pos.xy, vertex.local_pos.xy) < 1e-12;
    let cap_normal = forward * (select(-1.0, 1.0, vertex.local_pos.z > 0.5));
    let world_normal = select(
        normalize(
            (right * (vertex.local_normal.x / max(instance.extrusion_width, 0.001))) +
            (up * (vertex.local_normal.y / max(instance.layer_height, 0.001)))
        ),
        cap_normal,
        is_cap_center
    );

    out.clip_position = u_globals.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_normal;
    out.segment_dir = forward;
    out.bead_profile = vertex.bead_profile;
    out.line_type = instance.line_type;
    out.heat = instance.heat;
    return out;
}

// ACES Filmic Tone Mapping
fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Linear-light -> sRGB display encode (piecewise exact transfer). Every
// target we render to is non-sRGB (web pinned off sRGB in CLAIM-1006,
// headless Rgba8Unorm) so there is no HW encode on store: lit color must
// be encoded here, after ACES, or web double-encodes and headless ships
// dark linear bytes. Derivation: the exact inverse of viz::srgb_to_linear.
fn srgb_encode(x: vec3<f32>) -> vec3<f32> {
    let lo = x * 12.92;
    let hi = vec3<f32>(1.055) * pow(x, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

// Pipeline switch: direct-to-swapchain (tonemap here) vs HDR pipeline (linear
// out, tonemap applied by the fullscreen pass in tonemap.wgsl). Set at
// pipeline creation; default keeps the original direct behavior.
override TONEMAP_DIRECT: bool = true;

// LSB dither (CLAIM-1024 tonal-banding fix): the PBR + ACES + sRGB chain
// emits smooth gradients (rim/spec falloff on curved beads) that quantize
// to 8-bit UNORM as visible concentric contour rings ("target circles").
// Adding +/-0.5 LSB of dither before the store breaks the contours into
// invisible noise. Derivation: 1 LSB = 1/255; (h-0.5)/255 with h~U[0,1)
// centers the error at zero so mean brightness is unchanged. Integer hash
// (no sin/fract: screen coords up to 8k lose precision in
// fract(sin(dot)*k), the same trap the drag striations avoid at bed
// coords). Mirrors tessera_render::dither_offset (same constants, same
// ops) so the host test pins the numeric fence without a GPU.
fn dither_lsb(px: u32, py: u32) -> f32 {
    var h = (px * 0x85EBCA6Bu) ^ (py * 0xC2B2AE35u);
    h = h ^ (h >> 13u);
    h = h * 0x5BD1E995u;
    h = h ^ (h >> 15u);
    return (f32(h >> 8u) / 16777216.0 - 0.5) / 255.0;
}

// Shared PBR body: both the meshed hero entry (`fs_main`) and the LOD
// impostor entry (`fs_impostor`) shade through here, so the studio look,
// MSAA resolve behavior and output encode are identical by construction.
// `clip_pos` feeds only the LSB dither hash (pixel coords), never lighting.
fn shade(
    world_pos: vec3<f32>,
    world_normal: vec3<f32>,
    segment_dir: vec3<f32>,
    bead_profile: f32,
    line_type: u32,
    heat: vec3<f32>,
    clip_pos: vec4<f32>,
) -> vec4<f32> {
    // CLAIM-1154 Feature Visibility Filter (v1 path): same mask rule as the
    // v2 bead shader — bit N of color_mode.y draws line_type N. Both v1
    // entries (meshed hero + LOD impostor) funnel through `shade()`, so one
    // discard covers them. Render-effect flags (.z) are v2-only: v1 keeps
    // its PBR look (smooth by construction; droop/wave were never baked
    // into the v1 vertex stage).
    if (line_type <= 21u && ((u_globals.color_mode.y >> line_type) & 1u) == 0u) {
        discard;
    }
    let V = normalize(u_globals.camera_pos - world_pos);
    let T = normalize(segment_dir);

    // 1. Layer-line normal emphasis, faded when the bead is subpixel
    // (banding fix: bead_profile swings -1..1 across one 0.228 mm layer,
    // so when a layer projects to only a few pixels, per-pixel profile
    // phase jumps alias into normal sparkle = the hull striping in the
    // user snapshot. Same Nyquist fade precedent as the CLAIM-1006
    // drag-octave guard: fwidth(profile) is cycles/px (span 2.0 per
    // layer). The exact law is derived at the fade below (CLAIM-1068).
    let prof_w = fwidth(bead_profile);
    // Fade law (CLAIM-1068): prof_w is in profile-cycles/px and the profile
    // spans 2.0 per layer, so prof_w = 2.0 / layer_px. The old law
    // 0.5/(prof_w*0.5) reduced to layer_px/2 — full emphasis down to a
    // 2 px layer and still 0.5 at 1 px, which is the hull striping in the
    // user snapshot: a phone-zoom hull puts a layer at ~0.25-0.5 px, and a
    // 0.65*0.25 normal kick still aliases into lengthwise streaks. Square
    // the ratio so the tail falls off fast: fade = min(1, 0.25/prof_w^2).
    // At layer_px = 2 (prof_w 1.0) -> 0.25, at 1 px -> 0.0625, at 0.5 px ->
    // 0.0156, while a 4+ px layer stays fully emphasized.
    let prof_fade = clamp(0.25 / max(prof_w * prof_w, 1e-4), 0.0, 1.0);
    // Nyquist anti-aliasing for tube curvature: at <= ~2.7 px/layer (prof_w >= 0.75)
    // a per-bead +/-90 deg normal swing + seam AO aliases against the pixel grid
    // into concentric circular moire rings on curved hulls (Benchy bow) and bands
    // on flat walls. Smoothly flatten wall-bead Z oscillation and seam AO before
    // aliasing begins, while keeping full 3D bead relief when zoomed in (>= 8 px/layer).
    let aa_fade = smoothstep(0.75, 0.25, prof_w);
    let macro_n = normalize(vec3<f32>(
        world_normal.x,
        world_normal.y,
        world_normal.z * 0.02 + select(-1e-4, 1e-4, world_normal.z >= 0.0)
    ));
    var N = normalize(
        mix(macro_n, world_normal, aa_fade)
        + vec3<f32>(0.0, 0.0, bead_profile * 0.65 * prof_fade * aa_fade)
    );
    let n_deriv = fwidth(world_normal);
    let n_var = clamp(dot(n_deriv, n_deriv), 0.0, 1.0);

    // 1b. Plastic drag striations: the nozzle drags micro-grooves along the
    // travel direction. Striations run ALONG T and vary ACROSS the bead, so
    // the lateral axis is cross(N, T) and the phase comes from world position
    // (continuous across segment joints — no seams at instance boundaries).
    // Triangle waves (not sin) keep full precision at print-bed coordinates.
    // Machined brass (row 21) is exempt: it never saw extrusion, so it gets
    // the analytic tube normal with no striation perturbation (CLAIM-1004).
    let drag_axis = normalize(cross(N, T) + vec3<f32>(1e-6, 0.0, 0.0));
    let drag_u = dot(world_pos, drag_axis);
    // Subpixel guard (CLAIM-1006): the octaves run at 23/mm (0.043 mm
    // period) and 7/mm (0.143 mm) in world units, but a phone-zoom pixel
    // footprint is ~0.17 mm — the fine octave is subpixel, so per-pixel
    // phase jumps alias into normal sparkle (the grain/moire banding).
    // Fade each octave out as its screen-space period approaches Nyquist:
    // r = phase cycles per pixel = fwidth(drag_u) * freq; fade holds 1.0
    // while the octave spans 2+ px (r <= 0.5) and falls as 0.5/r past that.
    // Coarser context (seam AO, roughness bucket) is untouched, so zoomed
    // prints keep their layer lines while distant beads go smooth.
    let drag_w = fwidth(drag_u);
    let fade1 = clamp(0.5 / max(drag_w * 23.0, 1e-4), 0.0, 1.0);
    let fade2 = clamp(0.5 / max(drag_w * 7.0, 1e-4), 0.0, 1.0);
    let drag_ph1 = fract(drag_u * 23.0);
    let drag_ph2 = fract(drag_u * 7.0 + 0.37);
    let drag = (abs(drag_ph1 * 2.0 - 1.0) - 0.5) * 0.7 * fade1
            + (abs(drag_ph2 * 2.0 - 1.0) - 0.5) * 0.3 * fade2;
    let drag_gain = select(1.0, 0.0, line_type == 21u);
    let drag_eff = drag * drag_gain * aa_fade;
    N = normalize(N + drag_axis * (drag_eff * 0.06));

    // 2. Dynamic Roughness per Slicer Bucket (derived from role code).
    // Role code -> bucket: 1/3/8/9/10/11 outer (glossy), 2/12 inner (smooth),
    // 4/6 infill (matte), 5/7 bridge (dull), 21 brass (glossy machined metal).
    // Unknown (0) uses infill/matte default.
    var bucket: u32 = 2u; // default infill/matte (unknown role 0)
    if (line_type == 1u || line_type == 3u || line_type == 8u || line_type == 9u || line_type == 10u || line_type == 11u || line_type == 21u) {
        bucket = 0u; // outer wall / brass: glossy
    } else if (line_type == 4u || line_type == 6u) {
        bucket = 2u; // infill: matte
    } else if (line_type == 5u || line_type == 7u) {
        bucket = 3u; // bridge/overhang: dull
    } else if (line_type == 2u || line_type == 12u) {
        bucket = 1u; // inner wall: smooth
    }
    var roughness: f32 = 0.35;
    if (bucket == 0u) {
        roughness *= 0.85; // Outer Wall: Slower print speed = smoother, glossier
    } else if (bucket == 2u) {
        roughness = clamp(roughness * 1.6, 0.0, 1.0); // Infill: Fast extrusion = matte/rough
    } else if (bucket == 3u) {
        roughness *= 1.25; // Overhang / Bridge: High cooling = slightly duller
    }
    // Drag chatter roughens along the striations, and subpixel normal variance
    // widens the specular lobe (Toksvig-style AA) to kill circular moire rings.
    roughness = clamp(roughness + drag_eff * 0.03 + (1.0 - aa_fade) * 0.35 + n_var * 0.45, 0.05, 1.0);

    // 2b. Per-role albedo from the role palette (13 `.vir` codes + 2
    // nozzle-furniture rows: 13 orifice, 14 reticle) plus flat legacy-bed
    // rows 15..=20 plus shaded brass row 21. Derivation (CLAIM-1002): the legacy three.js bed drew
    // 1px unlit lines — GridHelper(220,22,0x00d26a,0x1f2738) at 0..220,
    // border 0x3d4b66, AxesHelper(30) — while the native port rendered the
    // plate as PBR-lit tubes tinted by palette row 0 (light grey), which
    // read as "not similar at all". Rows 15/16/17 carry the legacy hex
    // decoded to linear light (sRGB->linear per channel, same formula as
    // viz::srgb_to_linear: grid 0x1f2738 -> (0.0137,0.0203,0.0395), border
    // 0x3d4b66 -> (0.0467,0.0704,0.1329), green 0x00d26a -> (0.0,0.6445,
    // 0.1441)) and 18/19/20 the RGB axes (0/1 map to themselves); all six
    // bypass panel tint, seam-AO and studio lighting below (flat return)
    // but DO pass through ACES + sRGB encode at output, matching the legacy
    // three.js pipeline (tone-mapped LineBasicMaterial + sRGB canvas).
    // WGSL forbids indexing a uniform array with a dynamic value, so each
    // role resolves through a literal index on the flat role_code.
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
        // Tron neon cyan minor grid
        role_albedo = vec3<f32>(0.015, 0.30, 0.56);
        flat_chrome = true;
    } else if (line_type == 16u) {
        // Tron bright neon cyan bed border
        role_albedo = vec3<f32>(0.035, 0.62, 0.98);
        flat_chrome = true;
    } else if (line_type == 17u) {
        // Neon laser green center cross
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
        // E3D-V6 brass 0xc8a44d decoded to linear light (0.5776, 0.3712,
        // 0.0742) for the linear shader math (CLAIM-1004/1006): shaded PBR
        // in the glossy bucket, NOT flat_chrome — machined metal keeps the
        // studio response. Tint-exempt by construction: hardcoded here, never
        // read from the tinted role_color uniform.
        role_albedo = vec3<f32>(0.5776, 0.3712, 0.0742);
    } else {
        role_albedo = u_globals.role_color[12].rgb;
    }
    // Global tint multiplies the role albedo (preview uploads near-white).
    // Flat bed/axes chrome skips the tint so the plate stays legacy-exact
    // in compare view.
    var albedo = u_globals.base_color * role_albedo;
    if (flat_chrome) {
        albedo = role_albedo;
    }
    // Heatmap override: baked per-instance albedo (already linear light)
    // replaces the role path on toolpath roles only (line_type <= 12).
    // Plate/grid/axes/nozzle furniture keeps the role path so the bed
    // stays readable in every mode; heat colors still ride the PBR
    // lighting + seam AO below like normal plastic.
    if (u_globals.color_mode.x != 0u && line_type <= 12u) {
        albedo = heat;
    }

    // 3. Procedural Micro-Groove Self-Occlusion (shadow in the seam between layers)
    // Asymmetric by design: the deep groove sits at the layer-bottom contact
    // (p -> -1); the crown (p -> +1) keeps 80% so flat top skins stay bright.
    // Derivation (CLAIM-1002): the old 0.35 bottom floor striped black on real
    // prints — worst case is a vertical wall under the steep key light, where
    // direct ≈ albedo * NdotL(0.25) * key(2.0) * floor: 0.35 dips the groove
    // ~2.8x against the crown (visible banding), 0.70 dips ~1.35x (a layer
    // line, not a black bar). Pinned by seam_ao_groove_floor_stays_readable.
    let ao_bot = mix(0.70, 1.0, 1.0 - pow(abs(min(bead_profile, 0.0)), 2.5));
    let ao_top = mix(0.80, 1.0, 1.0 - pow(abs(max(bead_profile, 0.0)), 2.5));
    // Machined brass (row 21) is exempt: no layer seams on a turned nozzle
    // cone, so stacked cone rings shade as one smooth surface (CLAIM-1004).
    var seam_ao = ao_bot * ao_top;
    // Subpixel fade (same prof_fade as the normal emphasis above): the
    // groove is a bead_profile function too, so ease it toward 1.0 when
    // the bead is subpixel instead of striping.
    seam_ao = mix(1.0, seam_ao, prof_fade * aa_fade);
    if (line_type == 21u) {
        seam_ao = 1.0;
    }

    // 4. Studio Lighting Setup (de-hazed 2026-11-03: the old 3-4.5x light
    // colors drove every pixel into the ACES shoulder, and the 0.35 SSS +
    // 0.15 rim + blue-tilted ambient wrapped everything in a white veil):
    //    - Key Light: Steep grazing raking angle from above to catch layer ridges
    //    - Back Light: rim drive for subsurface glow (kept modest now)
    let key_dir = normalize(vec3<f32>(0.25, 0.15, 0.95));
    let key_color = vec3<f32>(2.0, 1.95, 1.9);

    let back_dir = normalize(vec3<f32>(-0.2, -0.85, 0.25));
    let back_color = vec3<f32>(2.6, 2.2, 1.8);

    // Grazing Key Light Evaluation (Diffuse + Anisotropic Specular along extrusion path)
    let NdotL_key = max(dot(N, key_dir), 0.0);
    let H_key = normalize(V + key_dir);
    let TdotH = dot(T, H_key);
    let aniso_spec = sqrt(max(0.0, 1.0 - TdotH * TdotH));
    let spec_power = mix(64.0, 8.0, roughness);
    let spec_key = pow(max(dot(N, H_key), 0.0) * aniso_spec, spec_power) * (1.0 - roughness * 0.6);

    let direct_key = (albedo * NdotL_key + vec3<f32>(spec_key * 0.25)) * key_color * seam_ao;

    // Backlight Subsurface Scattering (SSS) / Plastic Translucency
    let sss_wrap = max(0.0, dot(-V, back_dir + N * 0.45));
    let sss_glow = pow(sss_wrap, 3.0) * u_globals.subsurface_strength * albedo * back_color;

    // Soft Rim Highlight (kept whisper-thin: it is a cool-white halo on
    // every silhouette and was a major haze contributor at 0.15)
    let rim = pow(1.0 - max(dot(N, V), 0.0), 4.0) * max(dot(N, back_dir), 0.0);
    let rim_light = rim * back_color * 0.05;

    // Low-intensity neutral studio ambient fill (was blue-tilted grey that
    // lifted every shadow toward milk; neutral + dim keeps blacks black)
    let ambient = albedo * vec3<f32>(0.05, 0.05, 0.055) * seam_ao;

    // Flat bed/axes chrome: unlit legacy line color, no AO/studio response.
    if (flat_chrome) {
        if (TONEMAP_DIRECT) {
            let dith = dither_lsb(u32(clip_pos.x), u32(clip_pos.y));
            return vec4<f32>(srgb_encode(aces_tonemap(albedo)) + vec3<f32>(dith), 1.0);
        }
        return vec4<f32>(albedo, 1.0);
    }
    // Combine and output. Direct path tonemaps + encodes here; the HDR pipeline
    // (TONEMAP_DIRECT=false) emits linear color for the fullscreen pass.
    let linear_color = ambient + direct_key + sss_glow + rim_light;
    if (TONEMAP_DIRECT) {
        let dith = dither_lsb(u32(clip_pos.x), u32(clip_pos.y));
        return vec4<f32>(srgb_encode(aces_tonemap(linear_color)) + vec3<f32>(dith), 1.0);
    }
    return vec4<f32>(linear_color, 1.0);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return shade(
        in.world_pos, in.world_normal, in.segment_dir,
        in.bead_profile, in.line_type, in.heat, in.clip_position
    );
}

// LOD impostor entries: frozen inner/infill instances draw as one
// camera-facing ribbon quad (4 verts / 2 tris) instead of the 6-sided tube
// (14 verts / 24 tris). The vertex stage rebuilds the exact meshed-tube
// frame (right/up/forward + VERTICAL_OVERLAP, same as `vs_main`) and
// expands the quad to the ellipse support radius in the camera-facing side
// direction (+2% margin), so the ribbon conservatively bounds the tube
// silhouette for every view except exact end-on cap discs (rare, subpixel
// matte plastic — see plan). The fragment ray-casts the analytic elliptical
// cylinder + flat cap discs in unit space, derives the normal / profile
// from the hit, shades via `shade()`, and writes the hit depth so the
// impostor sorts against hero geometry exactly like meshed tubes.
struct ImpostorVOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) seg_start: vec3<f32>,
    @location(2) axis: vec3<f32>,
    @location(3) basis_r: vec3<f32>,
    @location(4) basis_u: vec3<f32>,
    @location(5) radii: vec3<f32>,
    @location(6) @interpolate(flat) line_type: u32,
    @location(7) @interpolate(flat) heat: vec3<f32>,
};

@vertex
fn vs_impostor(vertex: VertexInput, instance: InstanceInput) -> ImpostorVOut {
    var out: ImpostorVOut;
    let seg_vec = instance.end_pos - instance.start_pos;
    let seg_len = max(length(seg_vec), 0.0001);
    let forward = seg_vec / seg_len;
    let up_ref = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(forward.z) > 0.99);
    let right = normalize(cross(forward, up_ref));
    let up = normalize(cross(right, forward));
    const VERTICAL_OVERLAP: f32 = 1.18;
    let w = instance.extrusion_width;
    let h = instance.layer_height * VERTICAL_OVERLAP;
    let center = instance.start_pos + forward * (vertex.local_pos.z * seg_len);
    // Camera-facing ribbon side; the meshed-tube `right` is the degenerate
    // fallback (segment aimed straight at the camera).
    var side = cross(forward, u_globals.camera_pos - center);
    let sl = length(side);
    side = select(right, side / max(sl, 1e-9), sl > 1e-6);
    // Ellipse support radius along `side` (+2% margin against float error
    // so the ribbon never clips the tube silhouette mid-orbit).
    let sa = dot(side, right);
    let sb = dot(side, up);
    let r = 0.5 * sqrt(w * w * sa * sa + h * h * sb * sb) * 1.02;
    let corner = center + side * (vertex.local_pos.x * 2.0 * r);
    out.clip_position = u_globals.view_proj * vec4<f32>(corner, 1.0);
    out.world_pos = corner;
    out.seg_start = instance.start_pos;
    out.axis = forward;
    out.basis_r = right;
    out.basis_u = up;
    out.radii = vec3<f32>(w, h, seg_len);
    out.line_type = instance.line_type;
    out.heat = instance.heat;
    return out;
}

struct ImpostorFOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_impostor(in: ImpostorVOut) -> ImpostorFOut {
    var fout: ImpostorFOut;
    let ro = u_globals.camera_pos;
    let rd = normalize(in.world_pos - ro);
    let w = in.radii.x;
    let h = in.radii.y;
    let seg_len = in.radii.z;
    // Ray in unit-cylinder space (origin at the seg start, x/w, y/h, z raw).
    let rel = ro - in.seg_start;
    let ox = dot(rel, in.basis_r) / w;
    let oy = dot(rel, in.basis_u) / h;
    let oz = dot(rel, in.axis);
    let dx = dot(rd, in.basis_r) / w;
    let dy = dot(rd, in.basis_u) / h;
    let dz = dot(rd, in.axis);
    // Infinite-cylinder hit: (ox + t*dx)^2 + (oy + t*dy)^2 = 0.25.
    let cyl_a = dx * dx + dy * dy;
    let cyl_b = ox * dx + oy * dy;
    let cyl_c = ox * ox + oy * oy - 0.25;
    var t_best = 1e30;
    var hit_n = vec3<f32>(0.0, 0.0, 1.0);
    var hit_prof = 0.0;
    let disc = cyl_b * cyl_b - cyl_a * cyl_c;
    if (disc > 0.0 && cyl_a > 1e-12) {
        let sq = sqrt(disc);
        var t = (-cyl_b - sq) / cyl_a;
        if (t < 0.0) {
            t = (-cyl_b + sq) / cyl_a;
        }
        if (t > 0.0) {
            let z = oz + t * dz;
            if (z >= 0.0 && z <= seg_len) {
                let ux = ox + t * dx;
                let uy = oy + t * dy;
                t_best = t;
                // Inverse-transpose world normal (mirrors `vs_main`).
                hit_n = normalize(
                    in.basis_r * (ux / max(w, 0.001)) +
                    in.basis_u * (uy / max(h, 0.001))
                );
                hit_prof = clamp(2.0 * uy, -1.0, 1.0);
            }
        }
    }
    // Flat cap discs at z = 0 / seg_len (match the meshed cap fans).
    if (abs(dz) > 1e-9) {
        var t = -oz / dz;
        if (t > 0.0 && t < t_best) {
            let hx = ox + t * dx;
            let hy = oy + t * dy;
            if (hx * hx + hy * hy <= 0.25) {
                t_best = t;
                hit_n = -in.axis;
                hit_prof = clamp(2.0 * hy, -1.0, 1.0);
            }
        }
        t = (seg_len - oz) / dz;
        if (t > 0.0 && t < t_best) {
            let hx = ox + t * dx;
            let hy = oy + t * dy;
            if (hx * hx + hy * hy <= 0.25) {
                t_best = t;
                hit_n = in.axis;
                hit_prof = clamp(2.0 * hy, -1.0, 1.0);
            }
        }
    }
    if (t_best >= 1e29) {
        discard;
    }
    let hit = ro + rd * t_best;
    let hit_clip = u_globals.view_proj * vec4<f32>(hit, 1.0);
    fout.color = shade(hit, hit_n, in.axis, hit_prof, in.line_type, in.heat, hit_clip);
    fout.depth = hit_clip.z / hit_clip.w;
    return fout;
}
