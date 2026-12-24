// ============================================================================
// defects_vertex.wgsl
// Modular vertex-stage geometric displacement for FDM 3D print defects.
// Shared between swept_v2.wgsl and shadow_v2.wgsl so cast shadows match
// displaced silhouettes.
// ============================================================================

struct VertexDefectResult {
    world_pos: vec3<f32>,
    world_normal: vec3<f32>,
    squish_factor: f32,
    blob_mask: f32,
};

fn apply_defect_vertex_displacement(
    in_pos: vec3<f32>,
    in_normal: vec3<f32>,
    line_type: u32,
    tele_a: vec4<f32>,
) -> VertexDefectResult {
    var pos = in_pos;
    let nl = length(in_normal);
    var nrm = select(vec3<f32>(0.0, 0.0, 1.0), in_normal / max(nl, 1e-6), nl > 1e-6);
    var squish = 1.0;
    var blob_m = 0.0;

    if (u_defects.flags.x == 0u || line_type == 0u || line_type >= 15u) {
        return VertexDefectResult(pos, nrm, squish, blob_m);
    }

    let z_rel = max(pos.z - u_defects.bounds_min.w, 0.0);
    let layer_h = max(u_defects.baseline.x, 0.05);
    let tele_mix = u_defects.baseline.z;
    let flow_ratio = mix(1.0, max(tele_a.x, 0.2), tele_mix);
    let pressure_n = mix(0.5, clamp(tele_a.y, 0.0, 2.0), tele_mix);

    // 1. Elephant's Foot: exponential outward flare near Z = 0
    if (defect_enabled(DEFECT_ELEPHANTS_FOOT)) {
        let flare_amp = u_defects.elephants_foot.x;
        let falloff_h = max(u_defects.elephants_foot.y, 0.1);
        let horiz_n = vec2<f32>(nrm.x, nrm.y);
        let h_len = length(horiz_n);
        if (h_len > 1e-4) {
            let w = exp(-z_rel / falloff_h);
            pos.x += (horiz_n.x / h_len) * flare_amp * w;
            pos.y += (horiz_n.y / h_len) * flare_amp * w;
        }
    }

    var cached_d_corner = -1.0;
    // 2. Warping & Curling: corner Z-lift + vertical squish zone above corner
    if (defect_enabled(DEFECT_WARPING)) {
        let lift_mm = u_defects.warping.x;
        let decay_r = max(u_defects.warping.y, 1.0);
        let squish_h = max(u_defects.warping.z, 0.5);
        let curl_mm = u_defects.warping.w;

        let d_corner = defect_dist_to_bbox_corner_xy(pos.xy);
        cached_d_corner = d_corner;
        let corner_w = exp(-(d_corner * d_corner) / (decay_r * decay_r));
        let z_fade = exp(-z_rel / squish_h);
        let lift = lift_mm * corner_w * z_fade;
        pos.z += lift;
        squish = 1.0 + (lift / squish_h) * 1.5;

        if (nrm.z < -0.5 && curl_mm > 0.0) {
            let overhang_w = smoothstep(-0.5, -0.85, nrm.z);
            pos.z += curl_mm * overhang_w * corner_w;
        }
    }

    // 3. Z-Wobble / Z-Banding: periodic lead-screw XY displacement
    if (defect_enabled(DEFECT_Z_WOBBLE)) {
        let amp = u_defects.z_wobble.x;
        let pitch = max(u_defects.z_wobble.y, 0.5);
        let mode = u_defects.z_wobble.z;
        let phase = (z_rel / pitch) * DEFECT_TWO_PI + u_defects.z_wobble.w;
        if (mode < 0.5) {
            pos.x += sin(phase) * amp;
            pos.y += cos(phase) * amp;
        } else {
            pos.x += nrm.x * sin(phase) * amp;
            pos.y += nrm.y * sin(phase) * amp;
        }
    }

    // 4. Over-Extrusion: curvature / pressure-weighted outward wall bulge
    if (defect_enabled(DEFECT_OVER_EXTRUSION)) {
        let bulge_mm = u_defects.over_extrusion.x * mix(1.0, max(flow_ratio - 0.85, 0.0) * 3.0, tele_mix);
        let corner_w = u_defects.over_extrusion.z;
        let d_corner = select(defect_dist_to_bbox_corner_xy(pos.xy), cached_d_corner, cached_d_corner >= 0.0);
        let corner_boost = 1.0 + corner_w * exp(-d_corner / 6.0);
        let layer_idx = floor(z_rel / layer_h);
        let layer_var = 0.75 + 0.5 * defect_hash11(layer_idx + u_defects.baseline.w);
        pos += vec3<f32>(nrm.x, nrm.y, 0.0) * (bulge_mm * corner_boost * layer_var);
    }

    // 5. Blobs, Zits & Z-Seam: silhouette-breaking outward nodules
    if (defect_enabled(DEFECT_BLOBS_ZSEAM)) {
        let amp = u_defects.blobs_zseam.x * mix(1.0, pressure_n, tele_mix * 0.6);
        let width_mm = max(u_defects.blobs_zseam.y, 0.2);
        let seam_angle = u_defects.blobs_zseam.z;
        let seam_band = max(u_defects.blobs_zseam.w, 0.2);
        let zit_dens = u_defects.blobs_zseam_ext.x;

        let center_xy = 0.5 * (u_defects.bounds_min.xy + u_defects.bounds_max.xy);
        let rel_xy = pos.xy - center_xy;
        let angle = atan2(rel_xy.y, rel_xy.x);
        var d_ang = abs(angle - seam_angle);
        d_ang = min(d_ang, DEFECT_TWO_PI - d_ang);
        let arc_dist = d_ang * max(length(rel_xy), 1.0);

        let wall_mask = 1.0 - abs(nrm.z);
        let seam_profile = exp(-(arc_dist * arc_dist) / (seam_band * seam_band * 0.25)) * wall_mask;

        var zit_profile = 0.0;
        if (zit_dens > 0.01) {
            let cell_scale = 1.0 / max(width_mm * 2.5, 1.0);
            let vh = defect_voronoi3(pos * cell_scale + vec3<f32>(u_defects.baseline.w));
            if (vh.cell_id < zit_dens * 0.28) {
                zit_profile = smoothstep(0.38, 0.0, vh.dist) * wall_mask;
            }
        }

        let total_blob = clamp(seam_profile * 0.75 + zit_profile, 0.0, 1.0);
        pos += nrm * (total_blob * amp);
        blob_m = total_blob;
    }

    // 6. Overhang Drooping / Sagging
    if (defect_enabled(DEFECT_OVERHANG_DROOP)) {
        let sag_amp = u_defects.overhang_droop.x;
        let trigger_dot = u_defects.overhang_droop.y;
        let down_dot = -nrm.z;
        if (down_dot > trigger_dot || line_type == 5u || line_type == 7u) {
            let mask = select(
                smoothstep(trigger_dot, 0.95, down_dot),
                max(smoothstep(trigger_dot, 0.95, down_dot), 0.75),
                line_type == 5u || line_type == 7u
            );
            let droop_wave = defect_value_noise3(vec3<f32>(pos.xy * 0.45, z_rel * 0.2));
            pos.z -= sag_amp * mask * (0.35 + 0.65 * droop_wave);
        }
    }

    // 7. Pillowing: dome lift on flat top surfaces (N.z > 0.9)
    if (defect_enabled(DEFECT_PILLOWING) && nrm.z > 0.9) {
        let bump_h = u_defects.pillowing.x;
        let bump_d = max(u_defects.pillowing.y, 1.0);
        let sev = u_defects.pillowing.z;
        let top_mask = smoothstep(0.9, 0.98, nrm.z);
        let cell = abs(sin(pos.x * DEFECT_PI / bump_d) * sin(pos.y * DEFECT_PI / bump_d));
        let dome = pow(cell, 1.6) * (0.65 + 0.35 * defect_hash21(floor(pos.xy / bump_d)));
        pos.z += bump_h * sev * top_mask * dome;
    }

    // 8. Layer Shifting: rigid XY step function above discrete Z heights (applied last)
    if (defect_enabled(DEFECT_LAYER_SHIFT)) {
        let count = min(u_defects.flags.y, 4u);
        for (var i = 0u; i < count; i += 1u) {
            let ev = u_defects.shift_events[i];
            if (ev.w > 0.5 && in_pos.z > ev.x) {
                pos.x += ev.y;
                pos.y += ev.z;
            }
        }
    }

    return VertexDefectResult(pos, nrm, squish, blob_m);
}
