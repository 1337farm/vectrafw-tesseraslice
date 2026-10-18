//! Bicubic Hermite Spline Bed Mesh Surface Interpolation & $Z_{\text{fade}}$ Attenuation Engine.
//!
//! Evaluates smooth $C^1$-continuous height corrections at continuous $(x, y)$ coordinates:
//! $$Z(u, v) = \mathbf{U} \mathbf{H} \mathbf{P} \mathbf{H}^T \mathbf{V}^T$$
//! supporting both 16-point ($4 \times 4$) and 25-point ($5 \times 5$) probe reading grids
//! and attenuating to zero correction across configurable $Z_{\text{fade}} = 10.0\text{ mm}$:
//! $$Z_{\text{corr}}(x, y, z) = Z_{\text{mesh}}(x, y) \cdot \max\left(0.0, 1.0 - \frac{z}{Z_{\text{fade}}}\right)$$

use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Hermite basis matrix $\mathbf{H}$ mapping the monomial basis $[u^3, u^2, u, 1]$ to cubic Hermite splines:
/// $\mathbf{h}(u) = [u^3, u^2, u, 1] \mathbf{H} = [h_{00}(u), h_{10}(u), h_{01}(u), h_{11}(u)]$.
pub const HERMITE_MATRIX: [[f32; 4]; 4] = [
    [2.0, 1.0, -2.0, 1.0],
    [-3.0, -2.0, 3.0, -1.0],
    [0.0, 1.0, 0.0, 0.0],
    [1.0, 0.0, 0.0, 0.0],
];

/// Transposed Hermite basis matrix $\mathbf{H}^T$ such that $\mathbf{H}^T \mathbf{V}^T = [h_{00}(v), h_{10}(v), h_{01}(v), h_{11}(v)]^T$.
pub const HERMITE_MATRIX_TRANSPOSE: [[f32; 4]; 4] = [
    [2.0, -3.0, 0.0, 1.0],
    [1.0, -2.0, 1.0, 0.0],
    [-2.0, 3.0, 0.0, 0.0],
    [1.0, -1.0, 0.0, 0.0],
];

/// Evaluates 1D cubic Hermite basis functions:
/// - $h_{00}(t) = 2t^3 - 3t^2 + 1$ (value at $t=0$)
/// - $h_{10}(t) = t^3 - 2t^2 + t$ (tangent at $t=0$)
/// - $h_{01}(t) = -2t^3 + 3t^2$ (value at $t=1$)
/// - $h_{11}(t) = t^3 - t^2$ (tangent at $t=1$)
#[inline(always)]
pub fn eval_hermite_basis(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        2.0 * t3 - 3.0 * t2 + 1.0,
        t3 - 2.0 * t2 + t,
        -2.0 * t3 + 3.0 * t2,
        t3 - t2,
    ]
}

/// Evaluates bicubic Hermite surface patch via explicit matrix multiplication:
/// $$Z(u, v) = \mathbf{U} \mathbf{H} \mathbf{P} \mathbf{H}^T \mathbf{V}^T$$
#[inline(always)]
pub fn eval_bicubic_patch(u: f32, v: f32, p: &[[f32; 4]; 4]) -> f32 {
    let hu = eval_hermite_basis(u);
    let hv = eval_hermite_basis(v);

    // hu * P -> row vector of length 4
    let mut w = [0.0f32; 4];
    let mut col = 0;
    while col < 4 {
        w[col] = hu[0] * p[0][col] + hu[1] * p[1][col] + hu[2] * p[2][col] + hu[3] * p[3][col];
        col += 1;
    }

    // w * hv^T -> scalar
    w[0] * hv[0] + w[1] * hv[1] + w[2] * hv[2] + w[3] * hv[3]
}

/// 2D Bed Mesh Grid Surface with Bicubic Hermite Spline Interpolation & $Z_{\text{fade}}$ Attenuation.
///
/// Supports arbitrary $N \times N$ grids, specifically:
/// - $N = 4$: 16-point probe grid ($4 \times 4$)
/// - $N = 5$: 25-point probe grid ($5 \times 5$, standard Flashforge AD5M under-bed strain gauge mesh)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BedMeshGrid<const N: usize> {
    /// Minimum X coordinate of the probe grid bounding box (mm).
    pub min_x: f32,
    /// Minimum Y coordinate of the probe grid bounding box (mm).
    pub min_y: f32,
    /// Maximum X coordinate of the probe grid bounding box (mm).
    pub max_x: f32,
    /// Maximum Y coordinate of the probe grid bounding box (mm).
    pub max_y: f32,
    /// $Z_{\text{fade}}$ height threshold (mm), above which height correction is attenuated to 0.0.
    pub z_fade_mm: f32,
    /// Spline tension parameter $c \in [0.0, 1.0)$.
    /// - $c = 0.0$: Standard Catmull-Rom spline tangents.
    /// - $c = 0.2$: Klipper audited bicubic tension.
    pub tension: f32,
    /// Discrete Z height measurements $Z[i][j]$ (mm), indexed by $[X\_idx][Y\_idx]$.
    pub z: [[f32; N]; N],
    /// Partial derivatives $\frac{\partial Z}{\partial u}$ at grid vertices.
    pub dz_du: [[f32; N]; N],
    /// Partial derivatives $\frac{\partial Z}{\partial v}$ at grid vertices.
    pub dz_dv: [[f32; N]; N],
    /// Mixed partial derivatives (twist) $\frac{\partial^2 Z}{\partial u \partial v}$ at grid vertices.
    pub dz_duv: [[f32; N]; N],
}

pub type BedMeshGrid4x4 = BedMeshGrid<4>;
pub type BedMeshGrid5x5 = BedMeshGrid<5>;

impl<const N: usize> BedMeshGrid<N> {
    /// Creates an uncalibrated flat mesh grid ($Z = 0.0\text{ mm}$ everywhere) across the given domain.
    pub const fn new_flat(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Self {
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
            z_fade_mm: 10.0,
            tension: 0.2,
            z: [[0.0; N]; N],
            dz_du: [[0.0; N]; N],
            dz_dv: [[0.0; N]; N],
            dz_duv: [[0.0; N]; N],
        }
    }

    /// Creates and precomputes a `BedMeshGrid` from raw probe heights in millimeters
    /// with default $Z_{\text{fade}} = 10.0\text{ mm}$ and tension $c = 0.2$.
    pub fn new(min_x: f32, min_y: f32, max_x: f32, max_y: f32, z: [[f32; N]; N]) -> Self {
        let mut grid = Self {
            min_x,
            min_y,
            max_x,
            max_y,
            z_fade_mm: 10.0,
            tension: 0.2,
            z,
            dz_du: [[0.0; N]; N],
            dz_dv: [[0.0; N]; N],
            dz_duv: [[0.0; N]; N],
        };
        grid.compute_derivatives();
        grid
    }

    /// Creates and precomputes a `BedMeshGrid` with configurable fade height and tension.
    pub fn with_fade_and_tension(
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
        z: [[f32; N]; N],
        z_fade_mm: f32,
        tension: f32,
    ) -> Self {
        let mut grid = Self {
            min_x,
            min_y,
            max_x,
            max_y,
            z_fade_mm,
            tension: tension.clamp(0.0, 0.99),
            z,
            dz_du: [[0.0; N]; N],
            dz_dv: [[0.0; N]; N],
            dz_duv: [[0.0; N]; N],
        };
        grid.compute_derivatives();
        grid
    }

    /// Creates a `BedMeshGrid` from 64-bit integer nanometer offsets ($1\text{ nm} = 10^{-6}\text{ mm}$),
    /// matching `UnderBedStrainLevelingController::mesh_z_offsets_nm`.
    pub fn from_nanometers(
        min_x: f32,
        min_y: f32,
        max_x: f32,
        max_y: f32,
        z_nm: [[i64; N]; N],
    ) -> Self {
        let mut z = [[0.0f32; N]; N];
        let mut i = 0;
        while i < N {
            let mut j = 0;
            while j < N {
                z[i][j] = (z_nm[i][j] as f64 * 1e-6) as f32;
                j += 1;
            }
            i += 1;
        }
        Self::new(min_x, min_y, max_x, max_y, z)
    }

    /// Default Flashforge AD5M Non-Pro $220 \times 220\text{ mm}$ configuration ($5 \times 5$, $Z_{\text{fade}} = 10.0\text{ mm}$).
    pub fn ad5m_default_5x5(z: [[f32; 5]; 5]) -> BedMeshGrid<5> {
        BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, z)
    }

    /// Precomputes Cardinal/Catmull-Rom partial derivatives and cross-derivatives (twists)
    /// across all grid nodes, ensuring smooth $C^1$ continuity and exact corner reproduction.
    pub fn compute_derivatives(&mut self) {
        if N < 2 {
            return;
        }

        let s = (1.0 - self.tension) * 0.5;
        let s_edge = 1.0 - self.tension;

        // 1. Partial derivatives along u (X index i)
        let mut j = 0;
        while j < N {
            // i = 0 (left edge): forward difference
            self.dz_du[0][j] = s_edge * (self.z[1][j] - self.z[0][j]);
            // interior: central difference
            let mut i = 1;
            while i < N - 1 {
                self.dz_du[i][j] = s * (self.z[i + 1][j] - self.z[i - 1][j]);
                i += 1;
            }
            // i = N - 1 (right edge): backward difference
            self.dz_du[N - 1][j] = s_edge * (self.z[N - 1][j] - self.z[N - 2][j]);
            j += 1;
        }

        // 2. Partial derivatives along v (Y index j)
        let mut i = 0;
        while i < N {
            // j = 0 (bottom edge): forward difference
            self.dz_dv[i][0] = s_edge * (self.z[i][1] - self.z[i][0]);
            // interior: central difference
            let mut j_inner = 1;
            while j_inner < N - 1 {
                self.dz_dv[i][j_inner] = s * (self.z[i][j_inner + 1] - self.z[i][j_inner - 1]);
                j_inner += 1;
            }
            // j = N - 1 (top edge): backward difference
            self.dz_dv[i][N - 1] = s_edge * (self.z[i][N - 1] - self.z[i][N - 2]);
            i += 1;
        }

        // 3. Mixed partial derivatives (twist) d2z / (du dv)
        // Evaluated as the v-derivative of dz_du
        let mut i_twist = 0;
        while i_twist < N {
            self.dz_duv[i_twist][0] = s_edge * (self.dz_du[i_twist][1] - self.dz_du[i_twist][0]);
            let mut j_twist = 1;
            while j_twist < N - 1 {
                self.dz_duv[i_twist][j_twist] =
                    s * (self.dz_du[i_twist][j_twist + 1] - self.dz_du[i_twist][j_twist - 1]);
                j_twist += 1;
            }
            self.dz_duv[i_twist][N - 1] =
                s_edge * (self.dz_du[i_twist][N - 1] - self.dz_du[i_twist][N - 2]);
            i_twist += 1;
        }
    }

    /// Evaluates interpolated bed height $Z_{\text{mesh}}(x, y)$ in mm at continuous coordinates $(x, y)$.
    /// Coordinates outside $[x_{\min}, x_{\max}] \times [y_{\min}, y_{\max}]$ are clamped to the boundary.
    pub fn interpolate_mesh(&self, x: f32, y: f32) -> f32 {
        if N < 2 {
            return self.z[0][0];
        }

        let span_x = self.max_x - self.min_x;
        let span_y = self.max_y - self.min_y;
        if span_x <= 0.0 || span_y <= 0.0 {
            return self.z[0][0];
        }

        // Boundary clamping
        let clamped_x = x.clamp(self.min_x, self.max_x);
        let clamped_y = y.clamp(self.min_y, self.max_y);

        let num_intervals = (N - 1) as f32;
        let tx = ((clamped_x - self.min_x) / span_x) * num_intervals;
        let ty = ((clamped_y - self.min_y) / span_y) * num_intervals;

        let ix = (tx as usize).min(N - 2);
        let iy = (ty as usize).min(N - 2);

        let u = (tx - ix as f32).clamp(0.0, 1.0);
        let v = (ty - iy as f32).clamp(0.0, 1.0);

        let p: [[f32; 4]; 4] = [
            [
                self.z[ix][iy],
                self.dz_dv[ix][iy],
                self.z[ix][iy + 1],
                self.dz_dv[ix][iy + 1],
            ],
            [
                self.dz_du[ix][iy],
                self.dz_duv[ix][iy],
                self.dz_du[ix][iy + 1],
                self.dz_duv[ix][iy + 1],
            ],
            [
                self.z[ix + 1][iy],
                self.dz_dv[ix + 1][iy],
                self.z[ix + 1][iy + 1],
                self.dz_dv[ix + 1][iy + 1],
            ],
            [
                self.dz_du[ix + 1][iy],
                self.dz_duv[ix + 1][iy],
                self.dz_du[ix + 1][iy + 1],
                self.dz_duv[ix + 1][iy + 1],
            ],
        ];

        eval_bicubic_patch(u, v, &p)
    }

    /// Evaluates the dimensionless $Z_{\text{fade}}$ attenuation factor $\in [0.0, 1.0]$:
    /// $$\text{fade}(z) = \max\left(0.0, \min\left(1.0, 1.0 - \frac{z}{Z_{\text{fade}}}\right)\right)$$
    /// Returns 1.0 at $z \le 0.0\text{ mm}$, smoothly decreases to 0.0 at $z = Z_{\text{fade}}$,
    /// and remains 0.0 for all $z \ge Z_{\text{fade}}$.
    #[inline(always)]
    pub fn fade_factor(&self, z: f32) -> f32 {
        if self.z_fade_mm <= 0.0 {
            1.0
        } else if z <= 0.0 {
            1.0
        } else if z >= self.z_fade_mm {
            0.0
        } else {
            1.0 - (z / self.z_fade_mm)
        }
    }

    /// Evaluates the faded height correction $Z_{\text{corr}}(x, y, z)$ in mm:
    /// $$Z_{\text{corr}}(x, y, z) = Z_{\text{mesh}}(x, y) \cdot \max\left(0.0, 1.0 - \frac{z}{Z_{\text{fade}}}\right)$$
    #[inline(always)]
    pub fn correct_z(&self, x: f32, y: f32, z: f32) -> f32 {
        self.interpolate_mesh(x, y) * self.fade_factor(z)
    }

    /// Applies bed mesh correction to a 3D position vector $[x, y, z]$ (mm),
    /// returning $[x, y, z + Z_{\text{corr}}(x, y, z)]$.
    #[inline(always)]
    pub fn apply_to_position(&self, pos: [f32; 3]) -> [f32; 3] {
        let corr = self.correct_z(pos[0], pos[1], pos[2]);
        [pos[0], pos[1], pos[2] + corr]
    }

    /// Evaluates compensated Z coordinate in nanometers ($1\text{ nm} = 10^{-6}\text{ mm}$)
    /// ready for direct consumption by `BresenhamNanostepAccumulator`.
    #[inline(always)]
    pub fn apply_to_z_nm(&self, x_mm: f32, y_mm: f32, z_mm: f32) -> i64 {
        let comp_z = z_mm + self.correct_z(x_mm, y_mm, z_mm);
        (comp_z as f64 * 1_000_000.0) as i64
    }

    /// Evaluates compensated Z coordinate in nanometers for a quintic spline trajectory packet
    /// at tick index `tick_idx`.
    #[inline(always)]
    pub fn correct_spline_tick_z_nm(
        &self,
        pkt: &VectraIrQuinticSplinePacket,
        tick_idx: u32,
    ) -> i64 {
        let denom = pkt.duration_ticks.max(1) as f32;
        let u = (tick_idx as f32 / denom).clamp(0.0, 1.0);
        let pos_mm = pkt.eval_position(u);
        self.apply_to_z_nm(pos_mm[0], pos_mm[1], pos_mm[2])
    }
}
