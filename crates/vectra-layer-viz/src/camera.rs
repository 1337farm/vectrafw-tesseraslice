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
//! `B = -far*near/(far-near)`. Pinned numerically below
//! (near plane maps to 0, far plane to 1, monotonic between).
//!
//! Pan derivation: at target depth `dist`, the visible half-height is
//! `dist * tan(fov_y/2)` over `viewport_h/2` pixels, so one pixel spans
//! `2 * dist * tan(fov_y/2) / viewport_h` world units. Panning by
//! `(dx, dy)` pixels moves the target along the camera right/up basis by
//! that scale (drag right moves the scene right, i.e. target left).
//! Same convention as the (now removed) desktop orbit math; `pan`
//! exists here so two-finger midpoint drift does not corrupt zoom.

/// Column-major 4x4 matrix.
pub type Mat4 = [[f32; 4]; 4];

/// Column-major matrix product `c = a * b` (apply `b` first).
pub fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut c = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            c[col][row] = a[0][row] * b[col][0]
                + a[1][row] * b[col][1]
                + a[2][row] * b[col][2]
                + a[3][row] * b[col][3];
        }
    }
    c
}

/// Transform a point (`w = 1`) by a column-major matrix.
pub fn mat4_transform_point(m: &Mat4, p: [f32; 3]) -> [f32; 4] {
    [
        m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
        m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
        m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
        m[0][3] * p[0] + m[1][3] * p[1] + m[2][3] * p[2] + m[3][3],
    ]
}

/// Inverse of a column-major 4x4 (`None` when singular).
/// Derivation: classical adjugate / determinant on the row-major copy
/// (`a[row*4+col] = m[col][row]`), straight back to column-major — the
/// cofactor table already yields the transposed adjugate, so no second
/// transpose. Cofactors accumulate in f64: view-proj entries reach ~1e4
/// (far plane), where f32 cancellation residue alone dwarfs any absolute
/// singularity gate. Singular iff `|det| <= 1e-12 * scale^4` with
/// `scale = max|a_ij|` (det scales as λ^4 under A→λA), so a duplicated
/// axis reads singular at any camera distance while healthy view-projs
/// (relative det ~1e-2..1) pass. A singular view-proj would unproject
/// every tap to the same ray, so picking bails out instead.
/// Pinned numerically below (identity, view-proj round-trip, singular).
pub fn mat4_inverse(m: &Mat4) -> Option<Mat4> {
    // Row-major copy, promoted to f64 (see doc comment).
    let mut a = [0.0f64; 16];
    let mut scale = 0.0f64;
    for col in 0..4 {
        for row in 0..4 {
            let v = m[col][row] as f64;
            a[row * 4 + col] = v;
            scale = scale.max(v.abs());
        }
    }
    if !(scale > 0.0) {
        return None; // zero matrix
    }
    // Adjugate cofactors.
    let mut inv = [0.0f64; 16];
    inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15]
        + a[9] * a[7] * a[14] + a[13] * a[6] * a[11] - a[13] * a[7] * a[10];
    inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15]
        - a[8] * a[7] * a[14] - a[12] * a[6] * a[11] + a[12] * a[7] * a[10];
    inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15]
        + a[8] * a[7] * a[13] + a[12] * a[5] * a[11] - a[12] * a[7] * a[9];
    inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14]
        - a[8] * a[6] * a[13] - a[12] * a[5] * a[10] + a[12] * a[6] * a[9];
    inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15]
        - a[9] * a[3] * a[14] - a[13] * a[2] * a[11] + a[13] * a[3] * a[10];
    inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15]
        + a[8] * a[3] * a[14] + a[12] * a[2] * a[11] - a[12] * a[3] * a[10];
    inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15]
        - a[8] * a[3] * a[13] - a[12] * a[1] * a[11] + a[12] * a[3] * a[9];
    inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14]
        + a[8] * a[2] * a[13] + a[12] * a[1] * a[10] - a[12] * a[2] * a[9];
    inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15]
        + a[5] * a[3] * a[14] + a[13] * a[2] * a[7] - a[13] * a[3] * a[6];
    inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15]
        - a[4] * a[3] * a[14] - a[12] * a[2] * a[7] + a[12] * a[3] * a[6];
    inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15]
        + a[4] * a[3] * a[13] + a[12] * a[1] * a[7] - a[12] * a[3] * a[5];
    inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14]
        - a[4] * a[2] * a[13] - a[12] * a[1] * a[6] + a[12] * a[2] * a[5];
    inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11]
        - a[5] * a[3] * a[10] - a[9] * a[2] * a[7] + a[9] * a[3] * a[6];
    inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11]
        + a[4] * a[3] * a[10] + a[8] * a[2] * a[7] - a[8] * a[3] * a[6];
    inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11]
        - a[4] * a[3] * a[9] - a[8] * a[1] * a[7] + a[8] * a[3] * a[5];
    inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10]
        + a[4] * a[2] * a[9] + a[8] * a[1] * a[6] - a[8] * a[2] * a[5];
    let det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
    // Relative singularity gate: det scales as λ^4 under A→λA.
    if det.abs() <= 1e-12 * scale.powi(4) {
        return None;
    }
    let s = 1.0 / det;
    let mut out = [[0.0f32; 4]; 4];
    for col in 0..4 {
        for row in 0..4 {
            // No transpose: the cofactor table already yields the adjugate
            // in output layout (verified numerically: M·out == I).
            out[col][row] = (inv[row * 4 + col] * s) as f32;
        }
    }
    Some(out)
}

/// Right-handed look-at: camera at `eye` looking at `target`, `up` ~Z.
/// Returns the view matrix (world → view, camera looks along `-Z`).
pub fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Mat4 {
    let mut z = [eye[0] - target[0], eye[1] - target[1], eye[2] - target[2]];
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

/// Reversed-Z WebGPU perspective (`fov_y_deg`, right-handed `-Z` forward):
/// maps `-near -> 1.0` and `-far -> 0.0` for sub-millimetre depth precision
/// across 0.1–0.2 mm sliced layer grooves on a 220+ mm build plate.
pub fn perspective_reversed_z(fov_y_deg: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (0.5 * fov_y_deg.to_radians()).tan();
    let a = aspect.max(1e-6);
    let denom = (far - near).max(1e-6);
    [
        [f / a, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, near / denom, -1.0],
        [0.0, 0.0, far * near / denom, 0.0],
    ]
}

/// Canonical reference FOV (degrees) used to map `OrbitCamera::dist_mm` to the
/// orthographic viewport half-height (`dist_mm * tan(15°)`), so zooming,
/// panning, `fit_to_bbox`, and toggling `0°` <-> perspective stay continuous.
pub const ORTHO_REF_FOV_DEG: f32 = 30.0;

/// WebGPU orthographic projection (right-handed `-Z` forward, depth `0..1`):
/// maps `y in [-half_h, +half_h]`, `x in [-half_h*aspect, +half_h*aspect]`,
/// `-near -> 0.0`, `-far -> 1.0`.
pub fn ortho(half_h: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let hh = half_h.max(1e-4);
    let a = aspect.max(1e-6);
    let denom = (far - near).max(1e-6);
    [
        [1.0 / (hh * a), 0.0, 0.0, 0.0],
        [0.0, 1.0 / hh, 0.0, 0.0],
        [0.0, 0.0, -1.0 / denom, 0.0],
        [0.0, 0.0, -near / denom, 1.0],
    ]
}

/// Reversed-Z WebGPU orthographic projection (right-handed `-Z` forward):
/// maps `-near -> 1.0` and `-far -> 0.0`.
pub fn ortho_reversed_z(half_h: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let hh = half_h.max(1e-4);
    let a = aspect.max(1e-6);
    let denom = (far - near).max(1e-6);
    [
        [1.0 / (hh * a), 0.0, 0.0, 0.0],
        [0.0, 1.0 / hh, 0.0, 0.0],
        [0.0, 0.0, 1.0 / denom, 0.0],
        [0.0, 0.0, far / denom, 1.0],
    ]
}

/// Camera matrices for the v2 Reversed-Z render + GTAO passes.
#[derive(Clone, Copy, Debug)]
pub struct V2Matrices {
    pub view: Mat4,
    pub proj: Mat4,
    pub inv_proj: Mat4,
    pub view_proj: Mat4,
    pub inv_view_proj: Mat4,
    pub near: f32,
    pub far: f32,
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
    /// Two-finger gesture anchor: world point glued under the midpoint.
    /// Set by [`Self::pinch_begin`], consumed by [`Self::pinch_move`].
    /// `None` outside a gesture or when the touchdown ray missed.
    pub pinch_anchor: Option<[f32; 3]>,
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
            pinch_anchor: None,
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

    /// Camera right (+x of view) and up (+y of view) unit vectors in world space.
    /// Derived from the same `look_at` basis: right = row 0 of the view
    /// rotation, up = row 1. Used only by [`Self::pan`].
    pub fn basis_right_up(&self) -> ([f32; 3], [f32; 3]) {
        let eye = self.eye();
        let v = look_at(eye, self.target, [0.0, 0.0, 1.0]);
        // Columns hold x/y/z axes; rows are the transposed basis.
        let right = [v[0][0], v[1][0], v[2][0]];
        let up = [v[0][1], v[1][1], v[2][1]];
        (right, up)
    }

    /// Drag to orbit: `dx` pixels yaw, `dy` pixels pitch.
    /// Gain derivation (legacy parity): three.js OrbitControls rotates
    /// `2*PI*rotateSpeed` radians per viewport-height of drag; with the
    /// legacy `rotateSpeed = 1.4` (viewer/main.js) at a 1000 px reference
    /// height that is `2*PI*1.4/1000 ≈ 0.0088` rad/px. The old `0.005` felt
    /// ~2x too slow on phones, so touch orbit now matches the tuned feel.
    pub fn drag(&mut self, dx: f32, dy: f32) {
        // CLAIM-1003: touch/pointer streams can deliver non-finite deltas
        // (NaN velocity seeds, inf flings). NaN would poison yaw/pitch and
        // the next view_proj, hanging the GPU frame (observed as a rotate
        // crash with no log). Drop the sample, keep the camera.
        if !dx.is_finite() || !dy.is_finite() {
            return;
        }
        self.yaw_rad -= dx * 0.0088;
        self.pitch_rad = (self.pitch_rad + dy * 0.0088).clamp(-1.55, 1.55);
    }

    /// Absolute view-direction preset in degrees (CLAIM-1154): the sidebar
    /// Camera Angles buttons used to set real three.js angles, but the
    /// native port wired every button to plain `fit` — Top/Front/Side never
    /// changed direction. `set_view` restores presets: yaw/pitch replace the
    /// orbit angles while target + distance survive, so the caller can
    /// `set_view` then `fit_to_bbox` (which preserves yaw/pitch) to frame
    /// the model from the chosen side.
    /// Non-finite input keeps the current angles (CLAIM-1003 NaN rule);
    /// pitch clamps to ±1.55 rad like `drag` so `look_at` never sees a
    /// view-parallel up vector (top-down stays 0.02 rad off-axis).
    pub fn set_view(&mut self, yaw_deg: f32, pitch_deg: f32) {
        if !yaw_deg.is_finite() || !pitch_deg.is_finite() {
            return;
        }
        self.yaw_rad = yaw_deg.to_radians();
        self.pitch_rad = pitch_deg.to_radians().clamp(-1.55, 1.55);
    }

    /// Wheel/pinch zoom (`delta > 0` zooms in). Distance stays in sane bounds.
    /// Non-finite deltas are dropped (CLAIM-1003): `powf(NaN)` poisons
    /// `dist_mm` past the clamp (NaN comparisons are false, so `clamp`
    /// keeps NaN) and the next frame's view_proj hangs the swapchain.
    pub fn zoom(&mut self, delta: f32) {
        if !delta.is_finite() {
            return;
        }
        self.dist_mm = (self.dist_mm * 1.1f32.powf(-delta)).clamp(5.0, 20000.0);
    }

    /// Zoom by a multiplicative distance ratio (`ratio < 1` zooms in).
    /// Pinch derivation: `dist *= ratio`, so doubling the finger spread
    /// (`ratio = 0.5`) halves the distance. Clamped like [`Self::zoom`].
    pub fn zoom_by_ratio(&mut self, ratio: f32) {
        if !(ratio > 0.0) || !ratio.is_finite() {
            return;
        }
        self.dist_mm = (self.dist_mm * ratio).clamp(5.0, 20000.0);
    }

    /// Screen-space pan: move `target` so the scene follows the pointer.
    /// `dx_px > 0` (drag right) moves the target along `-right`;
    /// `dy_px > 0` (drag down) moves it along `+up` (scene follows finger).
    /// Scale: `world_per_px = 2 * dist * tan(fov_y/2) / viewport_h_px`.
    /// True when the camera uses parallel orthographic projection (`fov_y_deg == 0`).
    pub fn is_ortho(&self) -> bool {
        self.fov_y_deg <= 0.0
    }

    /// Effective half-FOV tangent used to convert `dist_mm` into visible
    /// vertical half-height at the target plane (uses `ORTHO_REF_FOV_DEG` in ortho).
    pub fn effective_half_tan(&self) -> f32 {
        let deg = if self.is_ortho() { ORTHO_REF_FOV_DEG } else { self.fov_y_deg };
        (0.5 * deg.to_radians()).tan().max(1e-6)
    }

    /// Visible vertical half-height (mm) at the target plane.
    pub fn half_height_mm(&self) -> f32 {
        (self.dist_mm * self.effective_half_tan()).max(1e-3)
    }

    pub fn pan(&mut self, dx_px: f32, dy_px: f32, viewport_h_px: f32) {
        let h = viewport_h_px.max(1.0);
        if !dx_px.is_finite() || !dy_px.is_finite() {
            return;
        }
        let s = 2.0 * self.half_height_mm() / h;
        let (r, u) = self.basis_right_up();
        for a in 0..3 {
            self.target[a] += (-dx_px * s) * r[a] + (dy_px * s) * u[a];
        }
    }

    /// World-space ray through NDC (`nx`, `ny` in [-1, 1], y-up) for this
    /// camera + viewport aspect. Same unproject convention as `viz::pick`:
    /// near/far NDC corners through the inverse view-proj. `None` on
    /// non-finite input, degenerate aspect, or a singular view-proj.
    pub fn unproject_ray(&self, nx: f32, ny: f32, aspect: f32) -> Option<([f32; 3], [f32; 3])> {
        if !nx.is_finite() || !ny.is_finite() || !aspect.is_finite() || aspect <= 0.0 {
            return None;
        }
        let inv = mat4_inverse(&self.view_proj(aspect))?;
        let unproject = |d: f32| -> Option<[f32; 3]> {
            let h = mat4_transform_point(&inv, [nx, ny, d]);
            if !h[3].is_finite() || h[3].abs() <= 1e-12 {
                return None;
            }
            Some([h[0] / h[3], h[1] / h[3], h[2] / h[3]])
        };
        let ro = unproject(0.0)?;
        let far = unproject(1.0)?;
        let mut rd = [far[0] - ro[0], far[1] - ro[1], far[2] - ro[2]];
        let rl = (rd[0] * rd[0] + rd[1] * rd[1] + rd[2] * rd[2]).sqrt();
        if !rl.is_finite() || rl <= 1e-9 {
            return None;
        }
        rd = [rd[0] / rl, rd[1] / rl, rd[2] / rl];
        Some((ro, rd))
    }

    /// View-plane unit normal: the camera backward axis
    /// `normalize(eye - target)`. `None` when eye hits the target.
    fn view_normal(&self) -> Option<[f32; 3]> {
        let e = self.eye();
        let n = [e[0] - self.target[0], e[1] - self.target[1], e[2] - self.target[2]];
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if !l.is_finite() || l <= 1e-9 {
            return None;
        }
        Some([n[0] / l, n[1] / l, n[2] / l])
    }

    /// Intersect ray `ro + t*rd` (`rd` unit) with the plane through `p0`
    /// with unit normal `n`. `None` when parallel or facing away (`t < 0`).
    fn ray_plane(ro: [f32; 3], rd: [f32; 3], p0: [f32; 3], n: [f32; 3]) -> Option<[f32; 3]> {
        let denom = rd[0] * n[0] + rd[1] * n[1] + rd[2] * n[2];
        if !denom.is_finite() || denom.abs() <= 1e-9 {
            return None;
        }
        let t = ((p0[0] - ro[0]) * n[0] + (p0[1] - ro[1]) * n[1] + (p0[2] - ro[2]) * n[2]) / denom;
        if !t.is_finite() || t < 0.0 {
            return None;
        }
        Some([ro[0] + rd[0] * t, ro[1] + rd[1] * t, ro[2] + rd[2] * t])
    }

    /// Anchor a two-finger gesture: cast the midpoint ray, intersect the
    /// view plane through the orbit target, remember that world point.
    /// [`Self::pinch_move`] then re-seats the target so the point stays
    /// glued under the midpoint — relative coordinates from the initial
    /// touch rays, so simultaneous pinch-zoom never corrupts the pan
    /// scale the way incremental centroid deltas do (world/px changes
    /// every frame as the distance changes). Overwrites any previous
    /// anchor; clears it when the ray misses.
    pub fn pinch_begin(&mut self, nx: f32, ny: f32, aspect: f32) {
        self.pinch_anchor = match (self.unproject_ray(nx, ny, aspect), self.view_normal()) {
            (Some((ro, rd)), Some(n)) => Self::ray_plane(ro, rd, self.target, n),
            _ => None,
        };
    }

    /// Glue step of the anchored two-finger gesture: move the target so
    /// the [`Self::pinch_begin`] anchor sits under the current midpoint
    /// ray again. Exact in one step — the correction lies in the anchor
    /// plane, so the plane is unchanged and the ray then hits the anchor;
    /// a stationary midpoint is a no-op. No-op without an anchor.
    /// Call AFTER the spread zoom each move so zoom and pan compose.
    pub fn pinch_move(&mut self, nx: f32, ny: f32, aspect: f32) {
        let anchor = match self.pinch_anchor {
            Some(a) => a,
            None => return,
        };
        let (ro, rd) = match self.unproject_ray(nx, ny, aspect) {
            Some(r) => r,
            None => return,
        };
        let n = match self.view_normal() {
            Some(n) => n,
            None => return,
        };
        if let Some(hit) = Self::ray_plane(ro, rd, self.target, n) {
            for a in 0..3 {
                let d = anchor[a] - hit[a];
                if d.is_finite() {
                    self.target[a] += d;
                }
            }
        }
    }

    /// Frame an axis-aligned bounding box: center it, back off to fit its
    /// radius with a 20% margin. Keeps the current yaw/pitch.
    pub fn fit_to_bbox(&mut self, min: [f32; 3], max: [f32; 3]) {
        let cx = 0.5 * (min[0] + max[0]);
        let cy = 0.5 * (min[1] + max[1]);
        let cz = 0.5 * (min[2] + max[2]);
        self.target = [cx, cy, cz];
        let r = 0.5 * ((max[0] - min[0]).max(max[1] - min[1]).max(max[2] - min[2]));
        let half_fov = self.effective_half_tan();
        self.dist_mm = ((r / half_fov) * 1.2).clamp(5.0, 20000.0);
        self.near_mm = (self.dist_mm * 0.01).clamp(0.1, 100.0);
        self.far_mm = (self.dist_mm * 20.0).clamp(100.0, 60000.0);
    }

    /// Right-handed world-to-view matrix (camera looks along `-Z`).
    pub fn view_matrix(&self) -> Mat4 {
        look_at(self.eye(), self.target, [0.0, 0.0, 1.0])
    }

    /// Set vertical field of view in degrees (`0.0` = true orthographic,
    /// `1.0..=75.0` = perspective; values `<= 0.5` snap to `0.0`; ignores non-finite).
    /// Dolly-compensates `dist_mm` so `half_height_mm()` stays constant —
    /// changing FOV (including entering/leaving `0°` orthographic) shifts
    /// perspective distortion without zooming the target in or out.
    pub fn set_fov_deg(&mut self, fov_deg: f32) {
        if !fov_deg.is_finite() {
            return;
        }
        let clamped = fov_deg.clamp(0.0, 75.0);
        let next_fov = if clamped <= 0.5 { 0.0 } else { clamped.max(1.0) };
        let old_tan = self.effective_half_tan();
        self.fov_y_deg = next_fov;
        let new_tan = self.effective_half_tan();
        self.dist_mm = (self.dist_mm * (old_tan / new_tan)).clamp(5.0, 20000.0);
        self.near_mm = (self.dist_mm * 0.01).clamp(0.1, 100.0);
        self.far_mm = (self.dist_mm * 20.0).clamp(100.0, 60000.0);
    }

    /// Near/far clip planes (mm) for the v2 Reversed-Z depth buffer.
    pub fn v2_near_far(&self) -> (f32, f32) {
        (0.5, (self.dist_mm * 20.0).max(2000.0))
    }

    /// View, Reversed-Z projection, inverse projection, and `proj * view`
    /// for v2 main/G-Buffer/GTAO passes (leaves `view_proj` / `pick` untouched).
    pub fn v2_matrices(&self, aspect: f32) -> V2Matrices {
        const IDENTITY: Mat4 = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let (near, far) = self.v2_near_far();
        let view = self.view_matrix();
        let proj = if self.is_ortho() {
            ortho_reversed_z(self.half_height_mm(), aspect, near, far)
        } else {
            perspective_reversed_z(self.fov_y_deg, aspect, near, far)
        };
        let inv_proj = mat4_inverse(&proj).unwrap_or(IDENTITY);
        let view_proj = mat4_mul(&proj, &view);
        let inv_view_proj = mat4_inverse(&view_proj).unwrap_or(IDENTITY);
        V2Matrices {
            view,
            proj,
            inv_proj,
            view_proj,
            inv_view_proj,
            near,
            far,
        }
    }

    /// Column-major `proj * view` for [`tessera_render::Globals::view_proj`].
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = self.view_matrix();
        let proj = if self.is_ortho() {
            ortho(self.half_height_mm(), aspect, self.near_mm, self.far_mm)
        } else {
            perspective(self.fov_y_deg, aspect, self.near_mm, self.far_mm)
        };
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
    fn zoom_by_ratio_halves_and_clamps() {
        let mut c = OrbitCamera::default();
        c.dist_mm = 200.0;
        c.zoom_by_ratio(0.5);
        assert!(approx(c.dist_mm, 100.0));
        c.zoom_by_ratio(0.0); // non-positive: no-op
        assert!(approx(c.dist_mm, 100.0));
        c.zoom_by_ratio(f32::NAN); // non-finite: no-op
        assert!(approx(c.dist_mm, 100.0));
        c.zoom_by_ratio(1e9);
        assert!(c.dist_mm <= 20000.0);
    }

    #[test]
    fn set_view_pins_preset_angles_and_survives_junk() {
        // CLAIM-1154: sidebar presets drive set_view(yaw_deg, pitch_deg).
        // Degrees convert to radians; target + distance are untouched so a
        // follow-up fit_to_bbox frames the model from the chosen side.
        let mut c = OrbitCamera::default();
        c.target = [110.0, 110.0, 5.0];
        c.dist_mm = 300.0;
        c.set_view(-90.0, 0.0); // front: camera on the -Y side, level
        assert!(approx(c.yaw_rad, -std::f32::consts::FRAC_PI_2));
        assert!(approx(c.pitch_rad, 0.0));
        let e = c.eye();
        assert!(approx(e[0], 110.0) && approx(e[1], -190.0) && approx(e[2], 5.0));
        assert!(approx(c.target[0], 110.0) && approx(c.dist_mm, 300.0));
        c.set_view(0.0, 88.8); // top: overhead, inside the ±1.55 clamp
        assert!(c.pitch_rad <= 1.55);
        let top = c.eye();
        assert!((top[0] - 110.0).abs() < 10.0 && (top[1] - 110.0).abs() < 10.0);
        assert!(top[2] > 300.0);
        c.set_view(0.0, 95.0); // over the pole: clamps, never NaN
        assert!(approx(c.pitch_rad, 1.55));
        let (y, p) = (c.yaw_rad, c.pitch_rad);
        c.set_view(f32::NAN, 0.0); // junk keeps current angles (CLAIM-1003)
        assert!(approx(c.yaw_rad, y) && approx(c.pitch_rad, p));
        c.set_view(0.0, f32::INFINITY);
        assert!(approx(c.yaw_rad, y) && approx(c.pitch_rad, p));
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
        let (a, b, c) = (ndc(-near * 2.0), ndc(-near * 20.0), ndc(-near * 200.0));
        assert!(a > 0.0 && c < 1.0, "interior points inside 0..1");
        assert!(a < b && b < c, "monotonic with depth");
    }

    #[test]
    fn reversed_z_perspective_maps_near_to_1_far_to_0_and_inverts() {
        let (near, far) = (0.5f32, 2000.0f32);
        let p = perspective_reversed_z(42.0, 16.0 / 9.0, near, far);
        let ndc = |z: f32| {
            let c = mat4_transform_point(&p, [0.0, 0.0, z]);
            assert!(c[3] > 0.0, "w must stay positive in front of the camera");
            c[2] / c[3]
        };
        assert!(approx(ndc(-near), 1.0), "near plane -> 1");
        assert!(approx(ndc(-far), 0.0), "far plane -> 0");
        let (a, b, c) = (ndc(-near * 4.0), ndc(-50.0), ndc(-500.0));
        assert!(a < 1.0 && c > 0.0 && a > b && b > c, "monotonically decreasing: {a} {b} {c}");

        // Matches gtao_blur_v2.wgsl linear_depth_mm formula and mat4_inverse.
        let inv = mat4_inverse(&p).expect("reversed-Z proj invertible");
        for &z_dist in &[0.5f32, 1.2, 15.0, 155.0, 900.0, 2000.0] {
            let r = ndc(-z_dist);
            let lin = (near * far) / (r * (far - near) + near);
            assert!(
                (lin - z_dist).abs() <= 1e-3 * z_dist,
                "linear_depth_mm({r}) = {lin}, want {z_dist}"
            );
            let h = mat4_transform_point(&inv, [0.25, -0.35, r]);
            let vz = h[2] / h[3];
            assert!((vz + z_dist).abs() <= 1e-3 * z_dist, "inv_proj z = {vz}, want -{z_dist}");
        }

        let mut cam = OrbitCamera {
            dist_mm: 40.0,
            ..Default::default()
        };
        let m = cam.v2_matrices(1.5);
        assert_eq!((m.near, m.far), (0.5, 2000.0));
        cam.dist_mm = 300.0;
        let m2 = cam.v2_matrices(1.5);
        assert_eq!((m2.near, m2.far), (0.5, 6000.0));
        assert!(m2.view_proj.iter().flatten().all(|v| v.is_finite()));
        assert!(m2.inv_view_proj.iter().flatten().all(|v| v.is_finite()));
        cam.set_fov_deg(30.0);
        assert_eq!(cam.fov_y_deg, 30.0);
        cam.set_fov_deg(f32::NAN);
        assert_eq!(cam.fov_y_deg, 30.0);
        cam.set_fov_deg(5.0);
        assert_eq!(cam.fov_y_deg, 5.0);
        cam.set_fov_deg(0.0);
        assert_eq!(cam.fov_y_deg, 0.0);
        assert!(cam.is_ortho());
        cam.set_fov_deg(-10.0);
        assert_eq!(cam.fov_y_deg, 0.0);
    }

    #[test]
    fn set_fov_deg_dolly_compensates_distance() {
        let mut cam = OrbitCamera {
            dist_mm: 240.0,
            fov_y_deg: 42.0,
            ..Default::default()
        };
        let target_half_h = cam.dist_mm * (0.5 * cam.fov_y_deg.to_radians()).tan();
        cam.set_fov_deg(24.0);
        assert_eq!(cam.fov_y_deg, 24.0);
        assert!(cam.dist_mm > 240.0, "narrower FOV must dolly back");
        let after_narrow = cam.dist_mm * (0.5 * cam.fov_y_deg.to_radians()).tan();
        assert!((after_narrow - target_half_h).abs() < 1e-3);

        cam.set_fov_deg(60.0);
        assert_eq!(cam.fov_y_deg, 60.0);
        assert!(cam.dist_mm < 240.0, "wider FOV must dolly in");
        let after_wide = cam.dist_mm * (0.5 * cam.fov_y_deg.to_radians()).tan();
        assert!((after_wide - target_half_h).abs() < 1e-3);

        // Non-finite input must not alter fov or distance.
        let prev_dist = cam.dist_mm;
        cam.set_fov_deg(f32::NAN);
        assert_eq!(cam.fov_y_deg, 60.0);
        assert_eq!(cam.dist_mm, prev_dist);
    }

    #[test]
    fn pan_moves_target_along_view_plane_with_pin_scale() {
        let mut c = OrbitCamera::default();
        c.target = [110.0, 110.0, 24.0];
        c.dist_mm = 220.0;
        c.yaw_rad = 0.0;
        c.pitch_rad = 0.0;
        // Looking along -X from +X: right = +Y, up = +Z.
        let before = c.target;
        // viewport_h = 800: world_per_px = 2*220*tan(21°)/800 ≈ 0.211.
        let half = (0.5 * 42.0f32.to_radians()).tan();
        let s = 2.0 * 220.0 * half / 800.0;
        c.pan(10.0, 0.0, 800.0); // drag right 10px -> target -Y
        assert!(approx(c.target[1], before[1] - 10.0 * s));
        assert!(approx(c.target[2], before[2]));
        c.pan(0.0, 10.0, 800.0); // drag down 10px -> target +Z
        assert!(approx(c.target[2], before[2] + 10.0 * s));
        // Degenerate viewport height / NaN input: no-op, no panic.
        let frozen = c.target;
        c.pan(10.0, 10.0, 0.0);
        assert!(c.target[0].is_finite());
        c.pan(f32::NAN, 0.0, 800.0);
        assert!(approx(c.target[0], frozen[0]));
    }

    #[test]
    fn drag_and_zoom_drop_non_finite_input() {
        // CLAIM-1003: NaN/inf gesture deltas must not poison the camera
        // (NaN yaw/dist survives `clamp` and hangs the next GPU frame).
        let mut c = OrbitCamera::default();
        let (yaw, pitch, dist) = (c.yaw_rad, c.pitch_rad, c.dist_mm);
        c.drag(f32::NAN, 0.0);
        c.drag(0.0, f32::INFINITY);
        c.zoom(f32::NAN);
        c.zoom(f32::INFINITY);
        assert_eq!((c.yaw_rad, c.pitch_rad, c.dist_mm), (yaw, pitch, dist));
        assert!(c.view_proj(1.0).iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn fit_to_bbox_centers_and_fits() {
        let mut c = OrbitCamera::default();
        c.fit_to_bbox([80.0, 100.0, 0.0], [140.0, 120.0, 48.0]);
        assert!(
            approx(c.target[0], 110.0) && approx(c.target[1], 110.0) && approx(c.target[2], 24.0)
        );
        let half = (0.5 * c.fov_y_deg.to_radians()).tan();
        assert!(c.dist_mm * half >= 30.0 * 1.19);
        assert!(c.near_mm < c.dist_mm && c.far_mm > c.dist_mm);
    }

    #[test]
    fn inverse_of_identity_is_identity() {
        let id: Mat4 = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let inv = mat4_inverse(&id).expect("identity invertible");
        for col in 0..4 {
            for row in 0..4 {
                let want = if col == row { 1.0 } else { 0.0 };
                assert!((inv[col][row] - want).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn inverse_round_trips_view_proj() {
        // inv(vp) * vp ≈ I: unproject(project(p)) must return p, which is
        // what tap picking relies on.
        let c = OrbitCamera::default();
        let vp = c.view_proj(800.0 / 600.0);
        let inv = mat4_inverse(&vp).expect("view-proj invertible");
        let back = mat4_mul(&inv, &vp);
        // f32 residue concentrates in the translation row: far=6000 puts
        // ~1e3-scale entries through the cofactor sums, so back[3][2] reads
        // 0.0039 instead of 0 (measured). 1e-2 bounds it with 2.5x margin;
        // the point round-trip below pins the accuracy picking relies on.
        for col in 0..4 {
            for row in 0..4 {
                let want = if col == row { 1.0 } else { 0.0 };
                assert!((back[col][row] - want).abs() < 1e-2, "back[{col}][{row}] = {}", back[col][row]);
            }
        }
        // point round-trip through project + unproject
        let p = [37.0, -12.0, 4.5];
        let clip = mat4_transform_point(&vp, p);
        let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
        let w = mat4_transform_point(&inv, ndc);
        // inv expects clip-space (pre-divide); re-attach w: world = inv*(ndc,1)/w_out
        let q = [w[0] / w[3], w[1] / w[3], w[2] / w[3]];
        assert!((q[0] - p[0]).abs() < 0.05 && (q[1] - p[1]).abs() < 0.05 && (q[2] - p[2]).abs() < 0.05);
    }

    #[test]
    fn singular_matrices_have_no_inverse() {
        assert!(mat4_inverse(&[[0.0; 4]; 4]).is_none());
        // duplicate rows: det = 0
        let mut dup = OrbitCamera::default().view_proj(4.0 / 3.0);
        dup[2] = dup[1];
        assert!(mat4_inverse(&dup).is_none());
    }

    #[test]
    fn pinch_anchor_glues_world_point_to_midpoint() {
        let mut c = OrbitCamera::default();
        c.target = [100.0, 50.0, 10.0];
        c.dist_mm = 300.0;
        let aspect = 1.5;
        c.pinch_begin(0.2, -0.1, aspect);
        let anchor = c.pinch_anchor.expect("touchdown ray must anchor");
        // Stationary midpoint: no-op.
        let t0 = c.target;
        c.pinch_move(0.2, -0.1, aspect);
        for a in 0..3 {
            assert!((c.target[a] - t0[a]).abs() < 1e-3, "drift on axis {a}");
        }
        // Finger walked: after the glue step the SAME new midpoint ray
        // must hit the anchor again (one-step exact on the anchor plane).
        c.pinch_move(0.35, 0.05, aspect);
        let (ro, rd) = c.unproject_ray(0.35, 0.05, aspect).expect("ray");
        let n = c.view_normal().expect("normal");
        let hit = OrbitCamera::ray_plane(ro, rd, c.target, n).expect("hit");
        for a in 0..3 {
            assert!((hit[a] - anchor[a]).abs() < 0.05, "axis {a}: hit {} vs anchor {}", hit[a], anchor[a]);
        }
    }

    #[test]
    fn pinch_move_after_zoom_keeps_anchor_under_finger() {
        // The regression incremental deltas had: zoom changes world/px, so
        // re-seating AFTER the zoom must still glue the anchor exactly.
        let mut c = OrbitCamera::default();
        c.target = [100.0, 50.0, 10.0];
        c.dist_mm = 300.0;
        let aspect = 1.5;
        c.pinch_begin(0.1, 0.0, aspect);
        let anchor = c.pinch_anchor.expect("anchor");
        c.zoom_by_ratio(0.5); // fingers spread 2x
        c.pinch_move(0.15, 0.05, aspect);
        let (ro, rd) = c.unproject_ray(0.15, 0.05, aspect).expect("ray");
        let n = c.view_normal().expect("normal");
        let hit = OrbitCamera::ray_plane(ro, rd, c.target, n).expect("hit");
        for a in 0..3 {
            assert!((hit[a] - anchor[a]).abs() < 0.05, "axis {a}: hit {} vs anchor {}", hit[a], anchor[a]);
        }
    }

    #[test]
    fn pinch_rejects_garbage_without_moving() {
        let mut c = OrbitCamera::default();
        let t0 = c.target;
        c.pinch_begin(f32::NAN, 0.0, 1.5);
        assert!(c.pinch_anchor.is_none());
        c.pinch_begin(0.0, 0.0, 0.0); // degenerate aspect
        assert!(c.pinch_anchor.is_none());
        c.pinch_begin(0.0, 0.0, f32::INFINITY);
        assert!(c.pinch_anchor.is_none());
        // Move with no anchor: no-op. Move with garbage NDC: no-op.
        c.pinch_move(0.3, 0.2, 1.5);
        assert_eq!(c.target, t0);
        c.pinch_begin(0.0, 0.0, 1.5);
        assert!(c.pinch_anchor.is_some());
        let anchored = c.target;
        c.pinch_move(f32::NAN, 0.0, 1.5); // garbage NDC: no move, no poison
        assert_eq!(c.target, anchored);
        assert!(c.target.iter().all(|v| v.is_finite()));
        c.pinch_move(0.2, 0.1, 1.5); // real move applies
        assert_ne!(c.target, t0);
    }

    #[test]
    fn ortho_zero_fov_preserves_framing_and_casts_parallel_rays() {
        let mut cam = OrbitCamera {
            dist_mm: 240.0,
            fov_y_deg: 30.0,
            ..Default::default()
        };
        let hh_before = cam.half_height_mm();
        cam.set_fov_deg(0.0);
        assert!(cam.is_ortho());
        assert!(approx(cam.half_height_mm(), hh_before));

        // Reversed-Z ortho maps -near -> 1.0 and -far -> 0.0 with w == 1.0
        let m = cam.v2_matrices(16.0 / 9.0);
        assert!(approx(m.proj[3][3], 1.0));
        let cn = mat4_transform_point(&m.proj, [0.0, 0.0, -m.near]);
        let cf = mat4_transform_point(&m.proj, [0.0, 0.0, -m.far]);
        assert!(approx(cn[2] / cn[3], 1.0));
        assert!(approx(cf[2] / cf[3], 0.0));

        // Unprojected rays at two different NDC corners must be parallel (identical rd)
        let (_, rd_a) = cam.unproject_ray(-0.6, 0.4, 1.5).unwrap();
        let (_, rd_b) = cam.unproject_ray(0.7, -0.5, 1.5).unwrap();
        assert!(approx(rd_a[0], rd_b[0]) && approx(rd_a[1], rd_b[1]) && approx(rd_a[2], rd_b[2]));

        // Returning to perspective preserves framing without jump
        cam.set_fov_deg(42.0);
        assert!(!cam.is_ortho());
        assert!(approx(cam.half_height_mm(), hh_before));
    }
}
