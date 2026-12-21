// Shared role/heat albedo lookup for bead_v2.wgsl and line_v2.wgsl.
// Requires `u_globals` (`role_color`, `base_color`, `color_mode`) in scope.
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
        role_albedo = vec3<f32>(1.0, 0.0, 0.0);
        flat_chrome = true;
    } else if (line_type == 19u) {
        role_albedo = vec3<f32>(0.0, 1.0, 0.0);
        flat_chrome = true;
    } else if (line_type == 20u) {
        role_albedo = vec3<f32>(0.0, 0.0, 1.0);
        flat_chrome = true;
    } else if (line_type == 21u) {
        role_albedo = vec3<f32>(0.5776, 0.3712, 0.0742);
    } else {
        role_albedo = u_globals.role_color[12].rgb;
    }
    var albedo = u_globals.base_color * role_albedo;
    if (flat_chrome) {
        albedo = role_albedo;
    }
    // Heatmap override (mirrors v1): baked albedo on toolpath roles.
    if (u_globals.color_mode.x != 0u && line_type <= 12u) {
        albedo = heat;
    }
    return albedo;
}
