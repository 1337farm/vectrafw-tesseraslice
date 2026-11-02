//! Orbit camera with hand-rolled column-major math (no glam dependency).
//!
//! Matrices are `m[col][row]`, matching [`tessera_render::Globals::view_proj`]
//! and WGSL `mat4x4<f32>`: `clip = view_proj * vec4(world, 1)`.
//! The camera looks along `-Z` (right-handed, Z-up world). The projection is
//! the standard WebGPU perspective (depth `0..1`, `w = -z > 0` in front):
//!
//! ```text
//! c0 = [f/aspect, 0, 0, 0]   c1 = [0, f, 0, 0]
//! c2 = [0, 0, -far/(far-near), -1]   c3 = [0, 0, -far*near/(far-near), 0]
//! ```
//!
//! Derivation: with `clip.w = -z`, `ndc(z) = A + B/z`; pinning
//! `ndc(-near) = 0` and `ndc(-far) = 1` gives `A = -far/(far-near)` and
//! `B = -far*near/(far-near)`. Verified numerically in the tests below
//! (near plane maps to 0, far plane to 1, monotonic between).

/// Column-major 4x4 matrix.
pub type Mat4 = [[f32; 4]; 4];

/// Column-major matrix product `c = a * b` (apply `b` first).
pub fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut c = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            c[col][row] =
                a[0][row] * b[col][0] + a[1][row] * b[col][1] + a[2][row] * b[col][2] + a[3][row] * b[col][3];
        }
    }
    c
}

/// Transform a point (`w = 1`) by a column-major matrix.
/// (Used by the unit tests; kept as module API for frustum/projection work.)
#[allow(dead_code)]
pub fn mat4_transform_point(m: &Mat4, p: [f32; 3]) -> [f32; 4] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
        m[0][3] * p[0] + m[1][3] * p[1] + m[2][3] * p[2] + m[3][3],
    ]
}

/// Right-handed look-at: camera at `eye` looking at `target`, `up` ~Z.
/// Returns the view matrix (world → view, camera looks along `-Z`).
pub fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Mat4 {
    let mut z = [
        eye[0] - target[0],
        eye[1] - target[1],
        eye[2] - target[2],
    ];
    let zl = (z[0] * z[0] + z[1] * z[1] + z[2] * z[2]).sqrt().max(1e-12);
    z = [z[0] / zl, z[1] / zl, z[2] / zl];
    // x = up × z
    let mut x = [
        up[1] * z[2] - up[2] * z[1],
        up[2] * z[0] - up[0] * z[2],
        up[0] * z[1] - up[1] * z[0],
    ];
    let xl = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt().max(1e-12);
    x = [x[0] / xl, x[1] / xl, x[2] / xl];
    // y = z × x
    let y = [
        z[1] * x[2] - z[2] * x[1],
        z[2] * x[0] - z[0] * x[2],
        z[0] * x[1] - z[1] * x[0],
    ];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    [
        [x[0], y[0], z[0], 0.0],
        [x[1], y[1], z[1], 0.0],
        [x[2], y[2], z[2], 0.0],
        [-dot(x, eye), -dot(y, eye), -dot(z, eye), 1.0],
    ]
}

/// WebGPU perspective (`fov_y_deg`, depth `0..1`). See module docs for derivation.
pub fn perspective(fov_y_deg: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (0.5 * fov_y_deg.to_radians()).tan();
    let a = aspect.max(1e-6);
    let denom = (far - near).max(1e-6);
    [
        [f / a, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, -far / denom, -1.0],
        [0.0, 0.0, -far * near / denom, 0.0],
    ]
}

/// Orbit camera: yaw around Z, pitch above the horizon, distance from target.
#[derive(Clone, Copy, Debug)]
pub struct OrbitCamera {
    pub target: [f32; 3],
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub dist_mm: f32,
    pub fov_y_deg: f32,
    pub near_mm: f32,
    pub far_mm: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: [0.0, 0.0, 0.0],
            yaw_rad: -0.7,
            pitch_rad: 0.6,
            dist_mm: 300.0,
            fov_y_deg: 42.0,
            near_mm: 1.0,
            far_mm: 6000.0,
        }
    }
}

impl OrbitCamera {
    /// Camera position in world space (Z-up).
    pub fn eye(&self) -> [f32; 3] {
        let (sy, cy) = self.yaw_rad.sin_cos();
        let (sp, cp) = self.pitch_rad.sin_cos();
        [
            self.target[0] + self.dist_mm * cp * cy,
            self.target[1] + self.dist_mm * cp * sy,
            self.target[2] + self.dist_mm * sp,
        ]
    }

    /// Drag to orbit: `dx` pixels yaw, `dy` pixels pitch.
    pub fn drag(&mut self, dx: f32, dy: f32) {
        self.yaw_rad -= dx * 0.005;
        self.pitch_rad = (self.pitch_rad + dy * 0.005).clamp(-1.55, 1.55);
    }

    /// Wheel zoom (`delta > 0` zooms in). Distance stays in sane bounds.
    pub fn zoom(&mut self, delta: f32) {
        self.dist_mm = (self.dist_mm * 1.1f32.powf(-delta)).clamp(5.0, 20000.0);
    }

    /// Frame an axis-aligned bounding box: center it, back off to fit its
    /// radius with a 20% margin. Keeps the current yaw/pitch.
    pub fn fit_to_bbox(&mut self, min: [f32; 3], max: [f32; 3]) {
        let cx = 0.5 * (min[0] + max[0]);
        let cy = 0.5 * (min[1] + max[1]);
        let cz = 0.5 * (min[2] + max[2]);
        self.target = [cx, cy, cz];
        let r = 0.5
            * ((max[0] - min[0])
                .max(max[1] - min[1])
                .max(max[2] - min[2]));
        let half_fov = (0.5 * self.fov_y_deg.to_radians()).tan().max(1e-6);
        self.dist_mm = ((r / half_fov) * 1.2).clamp(5.0, 20000.0);
        self.near_mm = (self.dist_mm * 0.01).clamp(0.1, 100.0);
        self.far_mm = (self.dist_mm * 20.0).clamp(100.0, 60000.0);
    }

    /// Column-major `proj * view` for [`tessera_render::Globals::view_proj`].
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = look_at(self.eye(), self.target, [0.0, 0.0, 1.0]);
        let proj = perspective(self.fov_y_deg, aspect, self.near_mm, self.far_mm);
        mat4_mul(&proj, &view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-4 * b.abs().max(1.0)
    }

    #[test]
    fn eye_moves_with_yaw_and_pitch() {
        let mut c = OrbitCamera::default();
        c.target = [10.0, 20.0, 5.0];
        c.dist_mm = 100.0;
        c.pitch_rad = 0.0;
        c.yaw_rad = 0.0;
        assert!(approx(c.eye()[0], 110.0) && approx(c.eye()[1], 20.0) && approx(c.eye()[2], 5.0));
        c.drag(100.0, 0.0); // yaw decreases
        assert!(c.eye()[0] < 110.0 && c.eye()[1] < 20.0);
        let before = c.eye();
        c.drag(0.0, 100.0); // pitch up
        assert!(c.eye()[2] > before[2]);
    }

    #[test]
    fn pitch_and_zoom_clamp() {
        let mut c = OrbitCamera::default();
        c.drag(0.0, 100000.0);
        assert!(c.pitch_rad <= 1.55);
        c.drag(0.0, -100000.0);
        assert!(c.pitch_rad >= -1.55);
        c.zoom(1000.0);
        assert!(c.dist_mm >= 5.0);
        c.zoom(-1000.0);
        assert!(c.dist_mm <= 20000.0);
    }

    #[test]
    fn look_at_places_eye_at_origin_looking_down_neg_z() {
        let eye = [30.0, 40.0, 50.0];
        let target = [10.0, 20.0, 5.0];
        let v = look_at(eye, target, [0.0, 0.0, 1.0]);
        let e = mat4_transform_point(&v, eye);
        assert!(approx(e[0], 0.0) && approx(e[1], 0.0) && approx(e[2], 0.0) && approx(e[3], 1.0));
        // Target lies on the -Z axis in view space.
        let t = mat4_transform_point(&v, target);
        assert!(approx(t[0], 0.0) && approx(t[1], 0.0) && t[2] < 0.0 && approx(t[3], 1.0));
    }

    #[test]
    fn perspective_maps_near_to_0_far_to_1_monotonic() {
        let (near, far) = (1.0f32, 1000.0f32);
        let p = perspective(42.0, 16.0 / 9.0, near, far);
        let ndc = |z: f32| {
            let c = mat4_transform_point(&p, [0.0, 0.0, z]);
            assert!(c[3] > 0.0, "w must stay positive in front of the camera");
            c[2] / c[3]
        };
        assert!(approx(ndc(-near), 0.0), "near plane -> 0");
        assert!(approx(ndc(-far), 1.0), "far plane -> 1");
        // Monotonic on log-spaced depths (linear midpoints bunch up at the
        // far plane under perspective division, so space them geometrically).
        let (a, b, c) = (ndc(-near * 2.0), ndc(-near * 20.0), ndc(-near * 200.0));
        assert!(a > 0.0 && c < 1.0, "interior points inside 0..1");
        assert!(a < b && b < c, "monotonic with depth");
    }

    #[test]
    fn full_view_proj_keeps_target_in_front_with_positive_w() {
        let mut c = OrbitCamera::default();
        c.target = [110.0, 110.0, 24.0];
        c.dist_mm = 300.0;
        let vp = c.view_proj(16.0 / 9.0);
        for m in [&vp] {
            for col in m.iter() {
                for v in col.iter() {
                    assert!(v.is_finite());
                }
            }
        }
        let t = mat4_transform_point(&vp, c.target);
        assert!(t[3] > 0.0, "target in front (positive w)");
        let ndc = [t[0] / t[3], t[1] / t[3], t[2] / t[3]];
        assert!(ndc[0].abs() < 1.0 && ndc[1].abs() < 1.0, "target near screen center");
        assert!(ndc[2] > 0.0 && ndc[2] < 1.0, "target inside depth range");
    }

    #[test]
    fn fit_to_bbox_centers_and_fits() {
        let mut c = OrbitCamera::default();
        c.fit_to_bbox([80.0, 100.0, 0.0], [140.0, 120.0, 48.0]);
        assert!(approx(c.target[0], 110.0) && approx(c.target[1], 110.0) && approx(c.target[2], 24.0));
        // Radius 30 (x extent) must fit: dist >= r / tan(half_fov).
        let half = (0.5 * c.fov_y_deg.to_radians()).tan();
        assert!(c.dist_mm * half >= 30.0 * 1.19);
        assert!(c.near_mm < c.dist_mm && c.far_mm > c.dist_mm);
    }
}
