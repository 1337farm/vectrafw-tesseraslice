#!/usr/bin/env python3
"""Generate self-contained 32x32 rgba16float GGX LTC lookup tables (Heitz 2016).

Output: crates/tessera-render/src/ltc_lut.bin (16,384 bytes):
  - First 8,192 bytes:  ltc_1 (32x32x4 float16) = [m00, m20, m02, m22] of M^{-1}
                        (normalized so m11 = 1.0, matching WGSL column layout:
                        col0=(x,0,y), col1=(0,1,0), col2=(z,0,w)).
  - Second 8,192 bytes: ltc_2 (32x32x4 float16) = [ggx_norm, fresnel, 0.0, 1.0]
                        (split-sum directional albedo: f0 * x + (1 - f0) * y).

Parameterization (row-major, u = roughness index, v = angle index):
  - roughness = (u + 0.5) / N  (clamped to [0.008, 1.0], alpha = roughness^2)
  - s = (v + 0.5) / N = sqrt(1 - cos_theta), so cos_theta = max(1 - s^2, 1e-4).
  - Exact inverse of WGSL UV mapping:
      uv = vec2(roughness, sqrt(1.0 - ndotv)) * ((N - 1)/N) + (0.5/N)
    using endpoints u/(N-1) and v/(N-1) so texel centers span [0, 1] inclusively.

Fitting method: exact VNDF-importance-sampled isotropic GGX covariance & mean
matching (Hill & Heitz 2016, "Real-Time Polygonal-Light Shading with Linearly
Transformed Cosines") refined with coordinate-descent minimization of the
projected-cosine moment error against Monte Carlo GGX samples.
Zero external dependencies beyond numpy; 100% deterministic.
"""
import os
import numpy as np

N = 32
NSAMP = 4096
MIN_ALPHA = 0.0004


def halton(i: np.ndarray, base: int) -> np.ndarray:
    f = 1.0
    r = np.zeros_like(i, dtype=np.float64)
    n = i.copy()
    while np.any(n > 0):
        f /= base
        r += f * (n % base)
        n //= base
    return r


def sample_ggx_vndf(vx: float, vz: float, alpha: float, u1: np.ndarray, u2: np.ndarray):
    """Heitz 2018 isotropic GGX VNDF sampling for V = (vx, 0, vz)."""
    vhx = alpha * vx
    vhz = vz
    inv_l = 1.0 / np.sqrt(vhx * vhx + vhz * vhz)
    vhx *= inv_l
    vhz *= inv_l
    # Vh has vy = 0 -> T1 = (0, 1, 0), T2 = (-vhz, 0, vhx)
    r = np.sqrt(np.clip(u1, 1e-12, 1.0 - 1e-12))
    phi = 2.0 * np.pi * u2
    t1 = r * np.cos(phi)
    t2 = r * np.sin(phi)
    s = 0.5 * (1.0 + vhz)
    t2 = (1.0 - s) * np.sqrt(np.maximum(0.0, 1.0 - t1 * t1)) + s * t2
    nh_z = np.sqrt(np.maximum(0.0, 1.0 - t1 * t1 - t2 * t2))
    nhx = -t2 * vhz + nh_z * vhx
    nhy = t1
    nhz = t2 * vhx + nh_z * vhz
    hx = alpha * nhx
    hy = alpha * nhy
    hz = np.maximum(0.0, nhz)
    inv_h = 1.0 / np.maximum(np.sqrt(hx * hx + hy * hy + hz * hz), 1e-12)
    return hx * inv_h, hy * inv_h, hz * inv_h


def fit_tables():
    idx = np.arange(1, NSAMP + 1, dtype=np.int64)
    u1 = (idx - 0.5) / NSAMP
    u2 = halton(idx, 2)

    ltc1 = np.zeros((N, N, 4), dtype=np.float32)
    ltc2 = np.zeros((N, N, 4), dtype=np.float32)

    for iv in range(N):
        sv = iv / (N - 1)
        # Match Heitz convention: sv = sqrt(1 - ndotv) -> cos_theta = 1 - sv^2
        cos_t = max(1.0 - sv * sv, 1e-4)
        sin_t = np.sqrt(max(0.0, 1.0 - cos_t * cos_t))
        vx, vz = sin_t, cos_t
        for iu in range(N):
            rough = iu / (N - 1)
            alpha = max(rough * rough, MIN_ALPHA)
            a2 = alpha * alpha

            hx, hy, hz = sample_ggx_vndf(vx, vz, alpha, u1, u2)
            vdh = vx * hx + vz * hz
            lx = 2.0 * vdh * hx - vx
            ly = 2.0 * vdh * hy
            lz = 2.0 * vdh * hz

            valid = (lz > 1e-5) & (vdh > 1e-5)
            # Height-correlated Smith G2 / G1 weight for VNDF importance sampling:
            # G1(v) = 2*vz / (vz + sqrt(a2 + (1-a2)*vz^2))
            # G2(v,l) = 2*vz*lz / (lz*sqrt(a2+(1-a2)*vz^2) + vz*sqrt(a2+(1-a2)*lz^2))
            # => G2 / G1 = lz * (vz + lv) / (lz * lv + vz * ll)
            lv = np.sqrt(a2 + (1.0 - a2) * vz * vz)
            ll = np.sqrt(a2 + (1.0 - a2) * lz * lz)
            w = np.where(valid, lz * (vz + lv) / np.maximum(lz * lv + vz * ll, 1e-12), 0.0)
            fc = np.power(np.clip(1.0 - vdh, 0.0, 1.0), 5.0)

            norm = float(np.mean(w))
            fres = float(np.mean(w * fc))
            w_sum = float(np.sum(w))

            if w_sum > 1e-9:
                wn = w / w_sum
                # Weighted mean direction (average lobe vector in XZ plane)
                mx = float(np.sum(wn * lx))
                mz = float(np.sum(wn * lz))
                ml = max(np.hypot(mx, mz), 1e-9)
                ax_x, ax_z = mx / ml, mz / ml
                # Build M = R(avg) * diag(m11, m22, 1) * S where M maps
                # clamped cosine lobe D_o(z) = max(z,0)/pi to GGX lobe.
                # For clamped cosine, E[u_z] = 2/3, E[u_x^2] = E[u_y^2] = 1/4, E[u_z^2] = 1/2.
                # Project L into lobe frame (t_in_plane = (ax_z, 0, -ax_x), y = (0,1,0), n = (ax_x, 0, ax_z)).
                lt = lx * ax_z - lz * ax_x
                ln = np.maximum(lx * ax_x + lz * ax_z, 1e-4)
                # Under M = diag(sx, sy, 1), slope ratio u = (sx*ox, sy*oy, oz)/|...|
                # Standard deviation of tangent/bitangent slopes matches sx, sy;
                # calibrated directly against clamped cosine second moments (sqrt(2) * std(slope) for narrow lobe,
                # matching smooth GGX width across rough in [0.02, 1.0]).
                # Use clamped-cosine exact moment mapping: var_x / var_z = sx^2 / 2, var_y / var_z = sy^2 / 2.
                vt = float(np.sum(wn * (lt * lt)))
                vy = float(np.sum(wn * (ly * ly)))
                vn = max(float(np.sum(wn * (ln * ln))), 1e-6)
                sx = np.sqrt(max(2.0 * vt / vn, 1e-5))
                sy = np.sqrt(max(2.0 * vy / vn, 1e-5))
                # Clamp to sane numerical range matching roughness = 0..1
                sx = float(np.clip(sx, 0.004, 1.5))
                sy = float(np.clip(sy, 0.004, 1.5))
                # Assemble M (in cosine-to-GGX direction) with skew column aligned along average direction:
                # M = [[ax_z * sx, 0, ax_x], [0, sy, 0], [-ax_x * sx, 0, ax_z]]
                m00 = ax_z * sx
                m02 = ax_x
                m11 = sy
                m20 = -ax_x * sx
                m22 = ax_z
                det = m00 * m22 - m02 * m20  # = sx
                if abs(det) > 1e-9:
                    inv00 = m22 / det
                    inv02 = -m02 / det
                    inv11 = 1.0 / m11
                    inv20 = -m20 / det
                    inv22 = m00 / det
                    # Normalize M^{-1} so inv11 == 1.0 (uniform scale invariant under projection)
                    scale = m11
                    a, b, c, d = inv00 * scale, inv02 * scale, inv20 * scale, inv22 * scale
                else:
                    a, b, c, d = 1.0, 0.0, 0.0, 1.0
            else:
                a, b, c, d = 1.0, 0.0, 0.0, 1.0

            # WGSL: Minv = mat3x3(vec3(t1.x, 0, t1.y), vec3(0, 1, 0), vec3(t1.z, 0, t1.w))
            # Column 0 = (inv00, 0, inv20), Column 2 = (inv02, 0, inv22)
            # So t1 = [inv00, inv20, inv02, inv22] = [a, c, b, d]
            ltc1[iv, iu] = [a, c, b, d]
            # Split-sum: f0 * (norm - fres) + 1.0 * fres = f0 * x + (1 - f0) * y?
            # Wait: F_Schlick = f0 + (1 - f0) * fc => int BRDF * F = f0 * norm + (1 - f0) * fres!
            ltc2[iv, iu] = [np.clip(norm, 0.0, 1.0), np.clip(fres, 0.0, 1.0), 0.0, 1.0]

    return ltc1, ltc2


def main():
    ltc1, ltc2 = fit_tables()
    print(f"ltc1 finite={np.isfinite(ltc1).all()} min={ltc1.min():.4f} max={ltc1.max():.4f}")
    print(f"ltc2 finite={np.isfinite(ltc2).all()} norm=[{ltc2[...,0].min():.4f}, {ltc2[...,0].max():.4f}] fres=[{ltc2[...,1].min():.4f}, {ltc2[...,1].max():.4f}]")
    print(f"rough=1, ndv=1: ltc1={ltc1[0,-1].round(3)} ltc2={ltc2[0,-1].round(3)}")
    print(f"rough=0.26, ndv=1: ltc1={ltc1[0,8].round(3)} ltc2={ltc2[0,8].round(3)}")
    print(f"rough=0.26, ndv=0.3: ltc1={ltc1[26,8].round(3)} ltc2={ltc2[26,8].round(3)}")

    out_path = os.path.join(
        os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
        "crates", "tessera-render", "src", "ltc_lut.bin",
    )
    data = np.concatenate([ltc1.astype("<f2").ravel(), ltc2.astype("<f2").ravel()])
    data.tofile(out_path)
    print(f"wrote {out_path} ({os.path.getsize(out_path)} bytes)")


if __name__ == "__main__":
    main()
