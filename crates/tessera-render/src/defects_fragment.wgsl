// ============================================================================
// defects_fragment.wgsl
// Modular fragment-stage normal, roughness, AO, and albedo perturbation for
// FDM 3D print defects. Contains ZERO derivative calls (px_mm is computed in
// uniform control flow by the caller) so Naga and Chrome Tint validation pass
// even after non-uniform feature-mask discard.
// ============================================================================

struct SurfaceDefectOutput {
    normal: vec3<f32>,
    albedo: vec3<f32>,
    roughness: f32,
    ao: f32,
    clearcoat: f32,
    discard_frag: bool,
};

fn apply_defect_fragment_shading(
    world_pos: vec3<f32>,
    in_normal: vec3<f32>,
    in_tangent: vec3<f32>,
    in_albedo: vec3<f32>,
    in_roughness: f32,
    in_ao: f32,
    px_mm: f32,
    squish_factor: f32,
    blob_mask: f32,
    line_type: u32,
    tele_a: vec4<f32>,
    tele_b: vec4<f32>,
) -> SurfaceDefectOutput {
    let nl = length(in_normal);
    var N = select(vec3<f32>(0.0, 0.0, 1.0), in_normal / max(nl, 1e-6), nl > 1e-6);

    var albedo = in_albedo;
    var rough = in_roughness;
    var ao = in_ao;
    var clearcoat = 0.0;
    var do_discard = false;

    if (u_defects.flags.x == 0u || line_type == 0u || line_type >= 15u) {
        return SurfaceDefectOutput(N, albedo, rough, ao, clearcoat, false);
    }

    let tl = length(in_tangent);
    let T = select(vec3<f32>(1.0, 0.0, 0.0), in_tangent / max(tl, 1e-6), tl > 1e-6);
    let b_raw = cross(N, T);
    let bl = length(b_raw);
    let B = select(vec3<f32>(0.0, 0.0, 1.0), b_raw / max(bl, 1e-6), bl > 1e-6);

    let z_rel = max(world_pos.z - u_defects.bounds_min.w, 0.0);
    let layer_h = max(u_defects.baseline.x, 0.05) / max(squish_factor, 0.5);
    let nozzle_w = max(u_defects.baseline.y, 0.15);
    let tele_mix = u_defects.baseline.z;
    let layer_idx = floor(z_rel / layer_h);
    let layer_phase = fract(z_rel / layer_h);
    let wall_mask = 1.0 - abs(N.z);
    let top_mask = smoothstep(0.88, 0.96, N.z);
    let bottom_mask = smoothstep(-0.60, -0.82, N.z);

    let aa_micro = smoothstep(0.65, 0.15, px_mm / nozzle_w);

    // 1. Warping Squish-Zone Gloss
    if (defect_enabled(DEFECT_WARPING) && squish_factor > 1.05) {
        let sq = clamp((squish_factor - 1.0) * 0.8, 0.0, 1.0);
        rough = mix(rough, max(rough - 0.12, 0.12), sq);
    }

    // 2. Under-Extrusion
    if (defect_enabled(DEFECT_UNDER_EXTRUSION)) {
        let sev = u_defects.under_extrusion.x * mix(1.0, clamp((1.0 - tele_a.x) * 3.5, 0.0, 1.5), tele_mix);
        let band_f = u_defects.under_extrusion.z;
        let patch_s = max(u_defects.under_extrusion.w, 1.0);

        let weak_band = smoothstep(0.45, 0.85, defect_value_noise3(vec3<f32>(0.0, 0.0, z_rel * band_f + u_defects.baseline.w)));
        let starve_patch = defect_value_noise3(world_pos / patch_s);
        let u_mask = clamp(sev * (0.45 + 0.55 * weak_band) * (0.5 + 0.5 * starve_patch), 0.0, 1.0);

        let dist_seam = min(layer_phase, 1.0 - layer_phase);
        let gap_frac = clamp(u_defects.under_extrusion.y / layer_h, 0.05, 0.75);
        let trough = smoothstep(gap_frac, 0.0, dist_seam) * u_mask;

        ao *= (1.0 - 0.78 * trough);
        N = normalize(N + vec3<f32>(0.0, 0.0, (layer_phase - 0.5) * 1.4 * u_mask * wall_mask * aa_micro));
        rough = min(rough + 0.25 * u_mask, 0.95);

        if (trough > 0.88 && defect_hash31(floor(world_pos * 4.0)) > 0.65) {
            do_discard = true;
        }
    }

    // 3. Over-Extrusion (±45 deg plowed top-surface ridges)
    if (defect_enabled(DEFECT_OVER_EXTRUSION) && top_mask > 0.01) {
        let ridge_h = u_defects.over_extrusion.y;
        let diag_sign = select(-1.0, 1.0, (u32(max(layer_idx, 0.0)) & 1u) == 0u);
        let diag_u = (world_pos.x + diag_sign * world_pos.y) * 0.70710678;
        let phase = (diag_u / nozzle_w) * DEFECT_TWO_PI;
        let d_ridge = cos(phase) * (ridge_h / nozzle_w) * 3.5 * top_mask * aa_micro;
        let ridge_dir = vec3<f32>(0.70710678, diag_sign * 0.70710678, 0.0);
        N = normalize(N + ridge_dir * d_ridge);
        ao *= (1.0 - 0.18 * (0.5 - 0.5 * sin(phase)) * top_mask * aa_micro);
    }

    // 4. Retraction Artifacts (per-layer pit/scar + AO)
    if (defect_enabled(DEFECT_RETRACTION) && wall_mask > 0.1) {
        let sev = u_defects.retraction.x;
        let pit_w = max(u_defects.retraction.y, 0.15);
        let pit_d = u_defects.retraction.z;
        let aligned = u_defects.retraction.w;

        let center_xy = 0.5 * (u_defects.bounds_min.xy + u_defects.bounds_max.xy);
        let rel_xy = world_pos.xy - center_xy;
        let cur_ang = atan2(rel_xy.y, rel_xy.x);
        let rand_ang = (defect_hash11(layer_idx * 17.31 + u_defects.baseline.w) - 0.5) * DEFECT_TWO_PI;
        let target_ang = mix(rand_ang, u_defects.blobs_zseam.z, aligned);

        var d_ang = cur_ang - target_ang;
        d_ang -= DEFECT_TWO_PI * floor((d_ang + DEFECT_PI) * (1.0 / DEFECT_TWO_PI));
        let arc_x = d_ang * max(length(rel_xy), 1.0);
        let tele_seam = mix(0.0, tele_b.z, tele_mix);

        let pit_u = arc_x / (pit_w * 0.5);
        let pit_v = (layer_phase - 0.5) * 2.0;
        let r2 = pit_u * pit_u + pit_v * pit_v;
        if (r2 < 1.0 || tele_seam > 0.5) {
            let pit_wgt = max(1.0 - r2, tele_seam) * sev * wall_mask;
            let pit_n = normalize(vec3<f32>(-pit_u, 0.0, -pit_v) * (pit_d * 4.0) + vec3<f32>(0.0, 1.0, 0.0));
            N = normalize(N + (T * pit_n.x + B * pit_n.z) * pit_wgt);
            ao *= (1.0 - 0.65 * pit_wgt);
        }
    }

    // 5. Blobs, Zits & Z-Seam (glossy nodule + perimeter crease)
    if (defect_enabled(DEFECT_BLOBS_ZSEAM) && blob_mask > 0.01) {
        let gloss_d = u_defects.blobs_zseam_ext.z;
        rough = max(rough - gloss_d * blob_mask, 0.10);
        clearcoat = max(clearcoat, 0.35 * blob_mask);
        let edge_crease = smoothstep(0.05, 0.25, blob_mask) * smoothstep(0.55, 0.25, blob_mask);
        ao *= (1.0 - 0.35 * edge_crease * u_defects.blobs_zseam_ext.y);
    }

    // 6. Moisture / Wet Filament (pre-extrusion steam-pop voids, matte micro-foam, extreme-only slight pallor)
    if (defect_enabled(DEFECT_MOISTURE)) {
        let sev = u_defects.moisture.x;
        let pit_d = max(u_defects.moisture.y, 0.08);
        let pit_depth = u_defects.moisture.z;
        let r_boost = u_defects.moisture.w;

        let vh = defect_voronoi3(world_pos / pit_d);
        let crater = smoothstep(0.40, 0.08, vh.dist) * sev * aa_micro;
        let lip = smoothstep(0.56, 0.40, vh.dist) * smoothstep(0.28, 0.40, vh.dist) * sev * aa_micro;
        let crater_grad = normalize(vh.offset + vec3<f32>(1e-5));
        N = normalize(N + crater_grad * (lip * 0.65 - crater * 1.15) * pit_depth * 5.8);
        ao *= (1.0 - 0.24 * crater);

        // Steam-foamed plastic scatters light diffusely (matte/sandpapery, never wet/glossy).
        let micro_r = defect_value_noise3(world_pos * 12.0);
        rough = clamp(rough + r_boost * sev * (0.75 + 0.30 * micro_r), 0.32, 0.95);
        clearcoat *= (1.0 - sev * 0.90);
        // Subtle foamy/chalky lightening only in extreme moisture (> 0.70).
        let foam_ext = smoothstep(0.70, 1.0, sev);
        albedo = mix(albedo, mix(albedo, vec3<f32>(0.85), 0.16), foam_ext * (0.4 + 0.6 * micro_r));
    }

    // 7. Overhang Drooping / Bridging
    if (defect_enabled(DEFECT_OVERHANG_DROOP) && (bottom_mask > 0.01 || line_type == 5u || line_type == 7u)) {
        let freq = max(u_defects.overhang_droop.z, 0.5);
        let m = select(bottom_mask, max(bottom_mask, 0.8), line_type == 5u || line_type == 7u);
        let strand = sin(dot(world_pos.xy, vec2<f32>(0.707, 0.707)) * DEFECT_TWO_PI * freq);
        let n_jitter = defect_value_noise3(world_pos * 3.0) - 0.5;
        N = normalize(N + vec3<f32>(strand * 0.45 + n_jitter * 0.3, n_jitter * 0.3, 0.0) * m * aa_micro);
        ao *= (1.0 - 0.50 * max(-strand, 0.0) * m);
        rough = min(rough + 0.18 * m, 0.90);
    }

    // 8. Speed-Dependent Gloss Shift (Thermal Banding)
    if (defect_enabled(DEFECT_GLOSS_SHIFT)) {
        let sev = u_defects.gloss_shift.x;
        let band_h = max(u_defects.gloss_shift.y, 0.5);
        let glossy_r = u_defects.gloss_shift.z;
        let matte_r = u_defects.gloss_shift.w;

        let proc_band = defect_hash11(floor(z_rel / band_h) + u_defects.baseline.w * 0.37);
        let tele_gloss = clamp(tele_a.z * 0.6 + (1.0 - clamp(tele_b.x / 250.0, 0.0, 1.0)) * 0.4, 0.0, 1.0);
        let band_val = mix(proc_band, tele_gloss, tele_mix);

        let target_r = mix(matte_r, glossy_r, smoothstep(0.35, 0.65, band_val));
        rough = mix(rough, target_r, sev);
        clearcoat = max(clearcoat, 0.25 * sev * smoothstep(0.55, 0.85, band_val));
    }

    // 9. Ringing / Ghosting
    if (defect_enabled(DEFECT_RINGING) && wall_mask > 0.15) {
        let amp = u_defects.ringing.x;
        let lambda_proc = max(u_defects.ringing.y, 0.5);
        let decay_d = max(u_defects.ringing.z, 1.0);
        let f_res = max(u_defects.ringing.w, 10.0);

        let lambda = mix(lambda_proc, clamp(tele_b.x / f_res, 0.8, 5.0), tele_mix);
        let d_edge = mix(defect_dist_to_bbox_corner_xy(world_pos.xy), tele_a.w, tele_mix);
        let k_decay = 3.0 / decay_d;
        let k_wave = DEFECT_TWO_PI / lambda;
        let env = exp(-k_decay * d_edge);
        let slope = amp * env * (k_wave * cos(k_wave * d_edge) - k_decay * sin(k_wave * d_edge));
        N = normalize(N + T * (slope * 2.5 * wall_mask * aa_micro));
    }

    // 10. VFAs / Salmon Skin
    if (defect_enabled(DEFECT_VFA_SALMON) && wall_mask > 0.2) {
        let amp = u_defects.vfa_salmon.x;
        let lambda = max(u_defects.vfa_salmon.y, 0.25);
        let diag = u_defects.vfa_salmon.z;
        let coord = dot(world_pos.xy, vec2<f32>(1.0, 1.0)) + world_pos.z * diag;
        let k = DEFECT_TWO_PI / lambda;
        let slope = amp * k * cos(coord * k);
        N = normalize(N + T * (slope * 1.8 * wall_mask * aa_micro));
    }

    // 11. Infill Show-Through
    if (defect_enabled(DEFECT_INFILL_SHOW) && wall_mask > 0.2) {
        let amp = u_defects.infill_show.x;
        let spacing = max(u_defects.infill_show.y, 2.0);
        let atten = u_defects.infill_show.z;
        let pat = u_defects.flags.w;
        let eps = 0.25;
        let f0 = defect_eval_infill_field(world_pos, spacing, pat);
        let fx = defect_eval_infill_field(world_pos + vec3<f32>(eps, 0.0, 0.0), spacing, pat);
        let fy = defect_eval_infill_field(world_pos + vec3<f32>(0.0, eps, 0.0), spacing, pat);
        let fz = defect_eval_infill_field(world_pos + vec3<f32>(0.0, 0.0, eps), spacing, pat);
        let grad = vec3<f32>(fx - f0, fy - f0, fz - f0) / eps;
        N = normalize(N + grad * (amp * 6.0 * atten * wall_mask * aa_micro));
    }

    // 12. Pillowing (top-surface normal modulation)
    if (defect_enabled(DEFECT_PILLOWING) && top_mask > 0.01) {
        let bump_h = u_defects.pillowing.x;
        let bump_d = max(u_defects.pillowing.y, 1.0);
        let sev = u_defects.pillowing.z;
        let kx = DEFECT_PI / bump_d;
        let dx = cos(world_pos.x * kx) * sin(world_pos.y * kx) * kx;
        let dy = sin(world_pos.x * kx) * cos(world_pos.y * kx) * kx;
        N = normalize(N - vec3<f32>(dx, dy, 0.0) * (bump_h * sev * top_mask * 1.4));
    }

    // 13. Nozzle Drag / Travel Scarring (2D line-segment SDF trench)
    if (defect_enabled(DEFECT_NOZZLE_DRAG) && top_mask > 0.05) {
        let count = min(u_defects.flags.z, 2u);
        for (var i = 0u; i < count; i += 1u) {
            let xy = u_defects.drag_scar_xy[i];
            let cfg = u_defects.drag_scar_cfg[i];
            if (abs(world_pos.z - cfg.x) < layer_h * 1.5) {
                let a = xy.xy;
                let b = xy.zw;
                let sd = defect_sd_segment_2d(world_pos.xy, a, b);
                let half_w = max(cfg.y * 0.5, 0.15);
                if (sd.x < half_w) {
                    let u = sd.x / half_w;
                    let groove = 1.0 - u * u;
                    let seg_v = b - a;
                    let sl = max(length(seg_v), 1e-5);
                    let dir = seg_v / sl;
                    let perp = vec2<f32>(-dir.y, dir.x);
                    let side = sign(dot(world_pos.xy - a, perp));
                    let flat_n = normalize(vec3<f32>(perp * side * u * cfg.z * 8.0, 1.0));
                    N = normalize(mix(N, flat_n, groove * top_mask));
                    rough = max(rough - cfg.w * groove, 0.10);
                    ao *= (1.0 - 0.25 * groove);
                }
            }
        }
    }

    // 14. Support Interface Scars
    if (defect_enabled(DEFECT_SUPPORT_SCARS) && N.z < u_defects.support_scars.w) {
        let nub_h = u_defects.support_scars.x;
        let scar_r = u_defects.support_scars.y;
        let whiten = u_defects.support_scars.z;
        let s_mask = smoothstep(u_defects.support_scars.w, -0.92, N.z);

        let r0 = defect_ridged_fbm3(world_pos * 2.4);
        let rx = defect_ridged_fbm3((world_pos + vec3<f32>(0.15, 0.0, 0.0)) * 2.4);
        let ry = defect_ridged_fbm3((world_pos + vec3<f32>(0.0, 0.15, 0.0)) * 2.4);
        let grad = vec3<f32>(rx - r0, ry - r0, 0.0) * (nub_h * 12.0);
        N = normalize(N + grad * s_mask * aa_micro);
        rough = mix(rough, scar_r, s_mask);
        let luma = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
        let stress_col = mix(albedo, vec3<f32>(min(luma + 0.18, 0.92)), whiten);
        albedo = mix(albedo, stress_col, s_mask * (0.4 + 0.6 * r0));
        ao *= (1.0 - 0.35 * (1.0 - r0) * s_mask);
    }

    return SurfaceDefectOutput(N, albedo, rough, ao, clearcoat, do_discard);
}
