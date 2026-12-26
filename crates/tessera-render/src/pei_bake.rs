//! Seamless tileable mipmapped PEI powder-coat grain bake.
//!
//! Replaces 4x RGSS × 4 rotated Simplex octaves per fragment in both Slicer
//! (`editor-plate-v2`) and Photo (`realistic-plate-v2`) with a single hardware
//! anisotropic trilinear texture sample while preserving exact Toksvig normal
//! variance across mip levels.

pub const PEI_BAKE_SIZE: u32 = 512;
pub const PEI_BAKE_TILE_MM: f32 = 20.0;
pub const PEI_BAKE_MIPS: u32 = 10; // log2(512) + 1

#[inline]
fn hash_u32(mut x: u32, mut y: u32, seed: u32) -> u32 {
    x = x.wrapping_mul(1664525).wrapping_add(1013904223 ^ seed);
    y = y.wrapping_mul(22695477).wrapping_add(1 ^ seed.rotate_left(13));
    x ^= y >> 16;
    y ^= x.wrapping_mul(2246822519);
    x = (x ^ (x >> 13)).wrapping_mul(3266489917);
    x ^ (x >> 16) ^ y
}

#[inline]
fn periodic_grad2(ix: i32, iy: i32, period: i32, seed: u32) -> [f32; 2] {
    let wx = ix.rem_euclid(period) as u32;
    let wy = iy.rem_euclid(period) as u32;
    let h = hash_u32(wx, wy, seed);
    let gx = ((h & 0xFF) as i32 - 128) as f32 + 0.5;
    let gy = (((h >> 8) & 0xFF) as i32 - 128) as f32 + 0.5;
    let inv = 1.0 / (gx * gx + gy * gy).sqrt();
    [gx * inv, gy * inv]
}

/// Precomputed unit gradients for one periodic octave (`period * period`
/// entries). The bake samples every pixel against the same tiny lattice, so
/// hashing and normalizing each corner once here replaces 16 hashes + 16
/// square roots per pixel in the inner loop (identical values, bit-for-bit).
struct GradLattice {
    period: i32,
    grads: Vec<[f32; 2]>,
}

impl GradLattice {
    fn new(period: i32, seed: u32) -> Self {
        let p = period.max(1) as usize;
        let mut grads = Vec::with_capacity(p * p);
        for iy in 0..p {
            for ix in 0..p {
                grads.push(periodic_grad2(ix as i32, iy as i32, period, seed));
            }
        }
        Self { period, grads }
    }

    #[inline]
    fn at(&self, ix: i32, iy: i32) -> [f32; 2] {
        let p = self.period;
        let wx = ix.rem_euclid(p) as usize;
        let wy = iy.rem_euclid(p) as usize;
        self.grads[wy * p as usize + wx]
    }
}

/// Periodic quintic-interpolated gradient noise in `[0, 1]` with exact
/// analytic derivatives `(val, dval/du, dval/dv)` over a `[0, period)` lattice.
/// Test-only convenience wrapper; the bake uses [`periodic_noise_lattice`]
/// directly with its precomputed lattices.
#[cfg(test)]
fn periodic_noise(u: f32, v: f32, period: i32, seed: u32) -> [f32; 3] {
    periodic_noise_lattice(u, v, &GradLattice::new(period, seed))
}

fn periodic_noise_lattice(u: f32, v: f32, lattice: &GradLattice) -> [f32; 3] {
    let period = lattice.period;
    let pf = period as f32;
    let px = u * pf;
    let py = v * pf;
    let ix = px.floor() as i32;
    let iy = py.floor() as i32;
    let fx = px - ix as f32;
    let fy = py - iy as f32;

    // Quintic fade & derivative: s(t) = 6t^5 - 15t^4 + 10t^3
    let sx = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let sy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let dsx = 30.0 * fx * fx * (fx * (fx - 2.0) + 1.0);
    let dsy = 30.0 * fy * fy * (fy * (fy - 2.0) + 1.0);

    let g00 = lattice.at(ix, iy);
    let g10 = lattice.at(ix + 1, iy);
    let g01 = lattice.at(ix, iy + 1);
    let g11 = lattice.at(ix + 1, iy + 1);

    let n00 = g00[0] * fx + g00[1] * fy;
    let n10 = g10[0] * (fx - 1.0) + g10[1] * fy;
    let n01 = g01[0] * fx + g01[1] * (fy - 1.0);
    let n11 = g11[0] * (fx - 1.0) + g11[1] * (fy - 1.0);

    let k0 = n00;
    let k1 = n10 - n00;
    let k2 = n01 - n00;
    let k3 = n00 - n10 - n01 + n11;

    let raw = k0 + k1 * sx + k2 * sy + k3 * sx * sy;
    let d_raw_dfx = g00[0]
        + (g10[0] - g00[0]) * sx
        + (g01[0] - g00[0]) * sy
        + (g00[0] - g10[0] - g01[0] + g11[0]) * sx * sy
        + (k1 + k3 * sy) * dsx;
    let d_raw_dfy = g00[1]
        + (g10[1] - g00[1]) * sx
        + (g01[1] - g00[1]) * sy
        + (g00[1] - g10[1] - g01[1] + g11[1]) * sx * sy
        + (k2 + k3 * sx) * dsy;

    // Scale gradient noise to roughly match pei_simplex01 amplitude in [0, 1].
    const AMP: f32 = 1.08;
    let val = (0.5 + 0.5 * AMP * raw).clamp(0.0, 1.0);
    let dv = 0.5 * AMP * pf;
    [val, d_raw_dfx * dv, d_raw_dfy * dv]
}

/// Smoothly shapes `[0, 1]` height into a fused sintered PEI grain dome
/// (broader crests, gently pinched valleys) with exact chain-rule slope.
#[inline]
fn shape_grain(ng: [f32; 3], pinch: f32) -> [f32; 3] {
    let t = ng[0] * 2.0 - 1.0;
    let s = 1.0 - t * t;
    let h = (0.5 + 0.5 * (t + pinch * t * s * 0.65)).clamp(0.0, 1.0);
    let dh_dv = 1.0 + pinch * (1.0 - 3.0 * t * t) * 0.65;
    [h, ng[1] * dh_dv, ng[2] * dh_dv]
}

#[inline]
fn pack_unorm(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Build a seamless 512×512 `Rgba8Unorm` mip chain encoding unnormalized
/// mean normals (`R = nx*0.5+0.5`, `G = ny*0.5+0.5`, `B = nz`) and combined
/// sintered dome height (`A = h_comb`). Downsampling averages linear normals
/// before packing so `length(n_avg)` encodes exact Toksvig variance per mip.
pub fn build_pei_grain_mipmaps() -> Vec<Vec<u8>> {
    let n = PEI_BAKE_SIZE as usize;
    let inv_n = 1.0 / n as f32;
    let mut float_cur = vec![[0.0f32; 4]; n * n];

    // Slope scaling converts d(h)/du (over 20 mm tile) to physical dh/dx_mm.
    let slope_scale = 1.0 / PEI_BAKE_TILE_MM;

    // Incommensurate periodic octaves over 20 mm tile:
    //   1a: 1.25 mm (period 16) + 1b: 1.05 mm (period 19)
    //   2 : 0.54 mm (period 37)
    //   3 : 0.25 mm (period 79)
    // Build the four gradient lattices once, then reuse them for all 262,144 pixels.
    let l1a = GradLattice::new(16, 0x11A3_2791);
    let l1b = GradLattice::new(19, 0x4371_71B5);
    let l2 = GradLattice::new(37, 0x7133_97C7);
    let l3 = GradLattice::new(79, 0xA976_31DF);

    for y in 0..n {
        let v = (y as f32 + 0.5) * inv_n;
        for x in 0..n {
            let u = (x as f32 + 0.5) * inv_n;
            let g1a = shape_grain(periodic_noise_lattice(u, v, &l1a), 0.50);
            let g1b = shape_grain(periodic_noise_lattice(u, v, &l1b), 0.50);
            let g2 = shape_grain(periodic_noise_lattice(u, v, &l2), 0.54);
            let g3 = shape_grain(periodic_noise_lattice(u, v, &l3), 0.46);

            let h1 = g1a[0] * 0.56 + g1b[0] * 0.44;
            let h_comb = h1 * 0.56 + g2[0] * 0.30 + g3[0] * 0.14;

            let dx = -((g1a[1] * 0.58 + g1b[1] * 0.48) + g2[1] * 0.64 + g3[1] * 0.38)
                * slope_scale
                * 1.42;
            let dy = -((g1a[2] * 0.58 + g1b[2] * 0.48) + g2[2] * 0.64 + g3[2] * 0.38)
                * slope_scale
                * 1.42;

            let inv_len = 1.0 / (dx * dx + dy * dy + 1.0).sqrt();
            float_cur[y * n + x] = [dx * inv_len, dy * inv_len, inv_len, h_comb];
        }
    }

    let mut mips = Vec::with_capacity(PEI_BAKE_MIPS as usize);
    let mut dim = n;
    loop {
        let mut bytes = Vec::with_capacity(dim * dim * 4);
        for p in &float_cur {
            bytes.push(pack_unorm(p[0] * 0.5 + 0.5));
            bytes.push(pack_unorm(p[1] * 0.5 + 0.5));
            bytes.push(pack_unorm(p[2]));
            bytes.push(pack_unorm(p[3]));
        }
        mips.push(bytes);
        if dim == 1 {
            break;
        }
        let next_dim = (dim / 2).max(1);
        let mut next = vec![[0.0f32; 4]; next_dim * next_dim];
        for y in 0..next_dim {
            let y0 = y * 2;
            let y1 = y0 + 1;
            for x in 0..next_dim {
                let x0 = x * 2;
                let x1 = x0 + 1;
                let p00 = float_cur[y0 * dim + x0];
                let p10 = float_cur[y0 * dim + x1];
                let p01 = float_cur[y1 * dim + x0];
                let p11 = float_cur[y1 * dim + x1];
                next[y * next_dim + x] = [
                    0.25 * (p00[0] + p10[0] + p01[0] + p11[0]),
                    0.25 * (p00[1] + p10[1] + p01[1] + p11[1]),
                    0.25 * (p00[2] + p10[2] + p01[2] + p11[2]),
                    0.25 * (p00[3] + p10[3] + p01[3] + p11[3]),
                ];
            }
        }
        float_cur = next;
        dim = next_dim;
    }
    mips
}

/// Upload the baked seamless PEI grain mip chain and create an anisotropic
/// repeating sampler shared by both Slicer and Photo pipelines.
pub fn create_pei_grain_resources(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::Sampler) {
    let mips = build_pei_grain_mipmaps();
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pei-grain-baked"),
        size: wgpu::Extent3d {
            width: PEI_BAKE_SIZE,
            height: PEI_BAKE_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut dim = PEI_BAKE_SIZE;
    for (level, bytes) in mips.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(dim * 4),
                rows_per_image: Some(dim),
            },
            wgpu::Extent3d {
                width: dim,
                height: dim,
                depth_or_array_layers: 1,
            },
        );
        dim = (dim / 2).max(1);
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("pei-grain-aniso-sampler"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        address_mode_w: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    });
    (tex, view, sampler)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins every byte of the baked mip chain so the gradient-lattice
    /// precompute stays bit-identical to the per-pixel hash bake it replaced.
    #[test]
    fn pei_bake_mip_bytes_pinned() {
        let mips = build_pei_grain_mipmaps();
        let mut h = 0xcbf29ce484222325u64;
        for m in &mips {
            for &b in m {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        assert_eq!(h, 0xf1a787d2a9952fe9, "PEI bake bytes changed");
    }

    #[test]
    fn pei_bake_mip_chain_dimensions_and_toksvig_decay() {
        let mips = build_pei_grain_mipmaps();
        assert_eq!(mips.len(), PEI_BAKE_MIPS as usize);
        assert_eq!(mips[0].len(), (PEI_BAKE_SIZE * PEI_BAKE_SIZE * 4) as usize);
        assert_eq!(mips.last().unwrap().len(), 4);

        // Unnormalized mean normal length decreases monotonically from mip 0 (unit) to coarsest mip.
        let avg_len = |bytes: &[u8]| -> f32 {
            let count = bytes.len() / 4;
            let mut sum = 0.0f32;
            for c in bytes.chunks_exact(4) {
                let nx = c[0] as f32 / 255.0 * 2.0 - 1.0;
                let ny = c[1] as f32 / 255.0 * 2.0 - 1.0;
                let nz = c[2] as f32 / 255.0;
                sum += (nx * nx + ny * ny + nz * nz).sqrt();
            }
            sum / count as f32
        };
        let l0 = avg_len(&mips[0]);
        let l_top = avg_len(mips.last().unwrap());
        assert!(l0 > 0.99 && l0 < 1.01, "mip 0 normals must be unit length, got {l0}");
        assert!(l_top < l0, "coarsest mip must encode Toksvig variance decay ({l_top} vs {l0})");
    }

    #[test]
    fn pei_bake_is_seamless_across_tile_edges() {
        let h_left = periodic_noise(0.0, 0.37, 16, 0x11A3_2791)[0];
        let h_right = periodic_noise(1.0, 0.37, 16, 0x11A3_2791)[0];
        assert!((h_left - h_right).abs() < 1e-5, "horizontal seam mismatch: {h_left} vs {h_right}");

        let h_bot = periodic_noise(0.61, 0.0, 19, 0x4371_71B5)[0];
        let h_top = periodic_noise(0.61, 1.0, 19, 0x4371_71B5)[0];
        assert!((h_bot - h_top).abs() < 1e-5, "vertical seam mismatch: {h_bot} vs {h_top}");
    }
}
