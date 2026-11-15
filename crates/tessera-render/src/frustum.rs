//! CPU frustum culling for layer-chunk buckets.
//!
//! The GPU draws 4 instanced ranges per frame ([`build_layer_instances`]).
//! Skipping whole layer slabs whose bounding box sits outside the view
//! frustum keeps overdraw proportional to the visible print instead of the
//! whole model. Planes are extracted from the column-major view-projection
//! matrix the caller already uploads in `Globals::view_proj`, so no second
//! math library is needed. Depth is WebGPU's `0..1` convention.

/// Six normalized half-space planes in `[a, b, c, d]` form: a point `p` is
/// inside when `a*x + b*y + c*z + d >= 0`. Order: left, right, bottom, top,
/// near, far.
pub fn frustum_planes(view_proj: [[f32; 4]; 4]) -> [[f32; 4]; 6] {
    // Column-major: row i = (m[0][i], m[1][i], m[2][i], m[3][i]).
    let row = |i: usize| {
        [
            view_proj[0][i],
            view_proj[1][i],
            view_proj[2][i],
            view_proj[3][i],
        ]
    };
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let combine = |a: [f32; 4], b: [f32; 4], s: f32| {
        let p = [
            a[0] + s * b[0],
            a[1] + s * b[1],
            a[2] + s * b[2],
            a[3] + s * b[3],
        ];
        let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-12);
        [p[0] / l, p[1] / l, p[2] / l, p[3] / l]
    };
    [
        combine(r3, r0, 1.0),  // left
        combine(r3, r0, -1.0), // right
        combine(r3, r1, 1.0),  // bottom
        combine(r3, r1, -1.0), // top
        // wgpu/WebGPU depth is 0..1 (not OpenGL's -w..w): the near plane is
        // clip z >= 0, i.e. row 2 itself. row3+row2 would be the looser
        // OpenGL near plane and under-cull geometry behind the camera.
        combine(r2, [0.0; 4], 0.0), // near = unit(r2)
        combine(r3, r2, -1.0),      // far
    ]
}

/// True when the axis-aligned box intersects the frustum (p-vertex test:
/// a box is outside only if ALL of one plane's half-space misses it).
/// Empty or inverted boxes (`min > max` on any axis) report invisible.
pub fn aabb_visible(planes: &[[f32; 4]; 6], min: [f32; 3], max: [f32; 3]) -> bool {
    if min[0] > max[0] || min[1] > max[1] || min[2] > max[2] {
        return false;
    }
    for p in planes.iter() {
        // p-vertex: the box corner most likely to satisfy this plane.
        let v = [
            if p[0] >= 0.0 { max[0] } else { min[0] },
            if p[1] >= 0.0 { max[1] } else { min[1] },
            if p[2] >= 0.0 { max[2] } else { min[2] },
        ];
        if p[0] * v[0] + p[1] * v[1] + p[2] * v[2] + p[3] < 0.0 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Identity view-projection: clip space == world space, visible cube
    /// is exactly [-1, 1]^3 (w = 1 everywhere).
    fn identity_planes() -> [[f32; 4]; 6] {
        frustum_planes([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    #[test]
    fn planes_are_unit_length() {
        for p in identity_planes().iter() {
            let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            assert!((l - 1.0).abs() < 1e-6, "normalized plane");
        }
    }

    #[test]
    fn near_plane_uses_webgpu_zero_to_one_depth() {
        let planes = identity_planes();
        assert_eq!(planes[4], [0.0, 0.0, 1.0, 0.0], "near = clip z >= 0");
        assert_eq!(planes[5], [0.0, 0.0, -1.0, 1.0], "far = w - z >= 0");
    }

    #[test]
    fn inside_fully_outside_and_straddling() {
        let planes = identity_planes();
        assert!(aabb_visible(&planes, [-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]));
        // Fully outside on each axis: invisible.
        assert!(!aabb_visible(&planes, [1.5, 0.0, 0.0], [2.5, 1.0, 1.0]));
        assert!(!aabb_visible(&planes, [0.0, -3.0, 0.0], [1.0, -2.0, 1.0]));
        assert!(!aabb_visible(&planes, [0.0, 0.0, 1.1], [1.0, 1.0, 2.0]));
        assert!(!aabb_visible(&planes, [0.0, 0.0, -2.0], [1.0, 1.0, -1.1]));
        // Straddling any single bound: visible (partial overlap counts).
        assert!(aabb_visible(&planes, [0.5, 0.0, 0.0], [1.5, 1.0, 1.0]));
        assert!(aabb_visible(&planes, [-2.0, -2.0, -2.0], [0.0, 0.0, 0.0]));
        // Degenerate inputs never crash and report invisible.
        assert!(aabb_visible(&planes, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]));
        assert!(!aabb_visible(&planes, [1.0, 0.0, 0.0], [0.0, 1.0, 1.0]));
    }

    #[test]
    fn translated_view_shifts_the_visible_box() {
        // view_proj that maps world [-10, 10] onto NDC [-1, 1] on x:
        // clip_x = world_x / 10. Column-major: m[0] = [0.1, 0, 0, 0].
        let planes = frustum_planes([
            [0.1, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]);
        assert!(aabb_visible(&planes, [-9.0, 0.0, 0.0], [-8.0, 0.5, 0.5]));
        assert!(aabb_visible(&planes, [8.0, 0.0, 0.0], [9.0, 0.5, 0.5]));
        assert!(!aabb_visible(&planes, [10.5, 0.0, 0.0], [11.5, 0.5, 0.5]));
        assert!(!aabb_visible(&planes, [-11.5, 0.0, 0.0], [-10.5, 0.5, 0.5]));
    }
}
