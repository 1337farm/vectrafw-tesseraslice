//! GPU side shared by the wasm app (surface) and the native headless bin
//! (offscreen texture -> PNG). Two pipelines from `tessera-render` + one
//! tiny solid-color fullscreen pipeline for per-panel backgrounds.
//! Panels are drawn with `set_viewport`; each panel = bg triangle + tubes.

use tessera_render::{Globals, RenderConfig};
use wgpu::util::DeviceExt;


/// Lightweight draw descriptor passed to `encode_frame` / `encode_v2_frame`
/// so camera-only frames never clone `Panel.instances`.
#[derive(Copy, Clone, Debug)]
pub struct PanelDraw {
    pub viewport: (f32, f32, f32, f32),
    pub instance_count: u32,
    /// leading instances drawn with the LOD impostor quad
    /// (`VizGpu::impostor_vb/ib` + ray-cast pipeline); the tail uses the
    /// hero octagon.
    pub lod_count: u32,
    /// Render-effect flags mirror (`Panel::RENDER_*`, CLAIM-1154): the
    /// LINES bit routes this panel through the line-preview pipeline.
    pub render_flags: u32,
    /// Feature-visibility bitmask (bit N = role N visible and casts shadow).
    pub feature_mask: u32,
}

#[derive(Clone)]
pub struct Panel {
    /// instances to draw for this panel, ordered `[lod | hero | suffix]`:
    /// frozen inner/infill first (impostor quad), then plate + hero walls +
    /// travels (octagon mesh), then the playhead suffix (octagon) with the
    /// nozzle marker appended last. See `assemble_panel`.
    pub instances: Vec<tessera_render::ToolpathSegmentInstance>,
    /// leading length of `instances` drawn with the LOD impostor quad
    /// (`VizGpu::impostor_vb/ib`); the tail draws with the hero octagon.
    pub lod_count: u32,
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],
    pub role_color: [[f32; 4]; 15],
    /// Heatmap mode (0 = role). Baked into `heat_rgb`; uniform mirror.
    pub color_mode: u32,
    /// Feature-visibility bitmask (CLAIM-1154): bit N = `line_type` N drawn.
    /// Roles 0..=12 + orifice 13 + nozzle 21 are checkbox-driven; reticle 14
    /// + debug chrome 15..=20 stay on. Mirrored into the `color_mode` vec4's
    /// `.y` by `make_globals`, so toggles re-upload 352 bytes, no rebuild.
    pub feature_mask: u32,
    /// Render-effect flags (CLAIM-1154): SMOOTH/DROOP/WAVE/LINES. Mirrored
    /// into `color_mode.z`; same zero-rebuild path as `feature_mask`.
    pub render_flags: u32,
    pub bg: [f32; 4],
    pub viewport: (f32, f32, f32, f32), // x, y, w, h px
}

impl Panel {
    pub fn draw_spec(&self) -> PanelDraw {
        PanelDraw {
            viewport: self.viewport,
            instance_count: self.instances.len() as u32,
            lod_count: self.lod_count,
            render_flags: self.render_flags,
            feature_mask: self.feature_mask,
        }
    }
}

/// One indexed swept-tube mesh draw using split hot (16 B) and cold (24 B) vertex streams.
#[derive(Clone)]
pub struct SweptDraw {
    pub vb_hot: wgpu::Buffer,
    pub vb_cold: wgpu::Buffer,
    pub ib: wgpu::Buffer,
    pub start: u32,
    pub end: u32,
}

/// World-space shadow bounds and geometry-revision identity for one v2 panel.
/// Anchoring the directional shadow frustum to the model's full bounding box
/// (not the orbit camera) keeps texel size constant across zoom/pan and lets
/// `encode_v2_frame` skip the 2048x2048 depth pass whenever only the camera or
/// non-shadow display state changed.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PanelShadowSpec {
    pub panel_slot: u8,
    pub center: [f32; 3],
    pub half_extent: f32,
    pub model_gen: usize,
    pub layer_min: usize,
    pub layer_idx: usize,
    pub t_q: u32,
}

impl PanelShadowSpec {
    pub fn from_model(
        panel_slot: u8,
        model: Option<&crate::model::Model>,
        model_gen: usize,
        layer_idx: usize,
        t_q: u32,
    ) -> Self {
        Self::from_model_dir_range(
            panel_slot,
            model,
            model_gen,
            0,
            layer_idx,
            t_q,
            tessera_render::v2::KEY_LIGHT_DIR,
        )
    }

    pub fn from_model_dir(
        panel_slot: u8,
        model: Option<&crate::model::Model>,
        model_gen: usize,
        layer_idx: usize,
        t_q: u32,
        light_dir: [f32; 3],
    ) -> Self {
        Self::from_model_dir_range(panel_slot, model, model_gen, 0, layer_idx, t_q, light_dir)
    }

    pub fn from_model_dir_range(
        panel_slot: u8,
        model: Option<&crate::model::Model>,
        model_gen: usize,
        layer_min: usize,
        layer_idx: usize,
        t_q: u32,
        light_dir: [f32; 3],
    ) -> Self {
        let (center, half_extent) = model_shadow_bounds_dir(model, light_dir);
        Self {
            panel_slot,
            center,
            half_extent,
            model_gen,
            layer_min: layer_min.min(layer_idx),
            layer_idx,
            t_q,
        }
    }
}

/// Compute camera-independent shadow frustum `(center, half_extent)` from a
/// model's full bounding box (including `z = 0` so build-plate cast shadows
/// stay framed and texel scale never shifts while scrubbing layers).
pub fn model_shadow_bounds(model: Option<&crate::model::Model>) -> ([f32; 3], f32) {
    model_shadow_bounds_dir(model, tessera_render::v2::KEY_LIGHT_DIR)
}

pub fn model_shadow_bounds_dir(
    model: Option<&crate::model::Model>,
    light_dir: [f32; 3],
) -> ([f32; 3], f32) {
    let Some(m) = model.filter(|m| !m.layers.is_empty()) else {
        return tessera_render::v2::SHADOW_DEFAULT_BOUNDS;
    };
    let mut min_z = 0.0f32;
    let mut max_z = 0.0f32;
    for l in &m.layers {
        if l.z.is_finite() {
            min_z = min_z.min(l.z);
            max_z = max_z.max(l.z);
        }
    }
    tessera_render::v2::fit_shadow_bounds_dir(
        [m.bbox_min[0], m.bbox_min[1], min_z],
        [m.bbox_max[0], m.bbox_max[1], max_z.max(min_z + 0.2)],
        light_dir,
    )
}

/// Flush PEI build-plate Z elevation (mm) for Realistic Mode so layer 0 seals
/// watertight against the sheet with zero backlight leak underneath.
pub fn model_bed_z(model: Option<&crate::model::Model>) -> f32 {
    let Some(l0) = model.and_then(|m| m.layers.first()) else {
        return 0.0;
    };
    if !l0.z.is_finite() {
        return 0.0;
    }
    let h = l0
        .segs
        .iter()
        .find(|s| s.extrude && s.height_mm > 0.01 && s.height_mm.is_finite())
        .map(|s| s.height_mm)
        .unwrap_or(0.2);
    // Swept bead bottom sits at `z - h * 0.51`; place PEI `~2 um` inside that flat face.
    (l0.z - h * 0.49).clamp(0.0, l0.z)
}

/// World-space model bounding center and radius (mm) for anchoring the
/// Realistic Mode studio lighting rig and default macro DoF focus plane.
pub fn model_scene_center_radius(model: Option<&crate::model::Model>, bed_z: f32) -> ([f32; 3], f32) {
    let Some(m) = model.filter(|m| !m.layers.is_empty()) else {
        return ([110.0, 110.0, bed_z + 20.0], 30.0);
    };
    if !m.bbox_min[0].is_finite() || !m.bbox_max[0].is_finite() || m.bbox_min[0] > m.bbox_max[0] {
        return ([110.0, 110.0, bed_z + 20.0], 30.0);
    }
    let max_z = m.layers.iter().filter(|l| l.z.is_finite()).map(|l| l.z).fold(bed_z + 0.2, f32::max);
    let cx = 0.5 * (m.bbox_min[0] + m.bbox_max[0]);
    let cy = 0.5 * (m.bbox_min[1] + m.bbox_max[1]);
    let cz = 0.5 * (bed_z + max_z);
    let dx = 0.5 * (m.bbox_max[0] - m.bbox_min[0]);
    let dy = 0.5 * (m.bbox_max[1] - m.bbox_min[1]);
    let dz = 0.5 * (max_z - bed_z);
    ([cx, cy, cz], (dx * dx + dy * dy + dz * dz).sqrt().max(5.0))
}

/// Upload a potentially large GPU buffer in 4 MiB chunks without `mappedAtCreation: true`
/// so Chrome/Dawn never throws `RangeError` on multi-tens-of-MB swept/BVH buffers.
pub fn upload_buffer_chunked(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    usage: wgpu::BufferUsages,
    bytes: &[u8],
) -> wgpu::Buffer {
    const CHUNK: usize = 4 * 1024 * 1024;
    let aligned_size = ((bytes.len().max(4) + 3) & !3) as u64;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: aligned_size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    for (off, end) in crate::chunk_upload_ranges(bytes.len(), CHUNK) {
        queue.write_buffer(&buf, off as u64, &bytes[off..end]);
    }
    buf
}

/// Cache key identifying the scene geometry and frustum currently stored in
/// `VizGpu::shadow_view`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ShadowCacheKey {
    pub panel_slot: u8,
    pub model_gen: usize,
    pub layer_min: usize,
    pub layer_idx: usize,
    pub t_q: u32,
    pub feature_mask: u32,
    pub draw_len: u16,
    pub total_indices: u64,
    pub bounds_bits: [u32; 4],
    pub dir_tag: u8,
    pub defect_shift_q: u16,
}

impl ShadowCacheKey {
    pub fn build(spec: &PanelShadowSpec, feature_mask: u32, draw_len: usize, total_indices: u64) -> Self {
        Self::build_with_dir(spec, feature_mask, draw_len, total_indices, 0)
    }

    pub fn build_with_dir(
        spec: &PanelShadowSpec,
        feature_mask: u32,
        draw_len: usize,
        total_indices: u64,
        dir_tag: u8,
    ) -> Self {
        // Canonicalize -0.0 to +0.0 so equivalent bounds share one cache entry.
        let canon = |v: f32| if v == 0.0 { 0.0f32.to_bits() } else { v.to_bits() };
        Self {
            panel_slot: spec.panel_slot,
            model_gen: spec.model_gen,
            layer_min: spec.layer_min,
            layer_idx: spec.layer_idx,
            t_q: spec.t_q,
            feature_mask,
            draw_len: draw_len.min(u16::MAX as usize) as u16,
            total_indices,
            bounds_bits: [
                canon(spec.center[0]),
                canon(spec.center[1]),
                canon(spec.center[2]),
                canon(spec.half_extent),
            ],
            dir_tag,
            defect_shift_q: 0,
        }
    }
}

/// Directional ray-cast shadow map size in bytes (for uniform upload dedup).
const SHADOW_UBO_BYTES: usize = std::mem::size_of::<tessera_render::v2::ShadowUniforms>();
const EDITOR_UBO_BYTES: usize = std::mem::size_of::<tessera_render::v2::EditorParams>();
const POST_UBO_BYTES: usize = std::mem::size_of::<tessera_render::v2::PostUniforms>();
const REAL_UBO_BYTES: usize = std::mem::size_of::<tessera_render::v2::RealisticUniforms>();

/// Cache identity for the lazily built Tier 2B flat-BVH GPU mesh.
pub type PtMeshKey = (usize, usize, usize, u32, u32, u64); // (model_gen, layer_min, layer_idx, t_q, printed_mask, defect_geom_key)

/// Uploaded flat-BVH geometry buffers for Tier 2B path tracing (CPU copies dropped).
pub struct PtMeshGpu {
    pub key: PtMeshKey,
    pub nodes_buf: wgpu::Buffer,
    pub indices_buf: wgpu::Buffer,
    pub verts_buf: wgpu::Buffer,
    pub beads_buf: wgpu::Buffer,
    pub has_tris: bool,
    pub prim_mode: u32, // 0 = triangle BVH, 1 = analytic elliptic-capsule bead BVH
    pub tri_count: u32,
}

/// Progressive path-tracer camera/scene anchor & accumulation cursor.
#[derive(Clone, Debug)]
pub struct PtState {
    pub scene_center: [f32; 3],
    pub scene_radius: f32,
    pub bed_z_mm: f32,
    pub f_stop: f32,
    pub dof_enabled: bool,
    pub max_spp: u32,
    pub max_bounces: u32,
    pub camera_sig: [u32; 7],
    pub scene_sig: (usize, usize, usize, u32, u32, u32, u32, u64),
    pub read_idx: usize,
    pub completed_spp: u32,
    pub tile_idx: u32,
    pub active_tile_size: u32,
    /// Center-ray auto-focus hit distance (mm) updated whenever the camera moves.
    pub auto_focus_mm: Option<f32>,
}

impl Default for PtState {
    fn default() -> Self {
        Self {
            scene_center: [110.0, 110.0, 20.0],
            scene_radius: 30.0,
            bed_z_mm: 0.0,
            f_stop: tessera_render::v2::REALISTIC_DEFAULT_FSTOP,
            dof_enabled: true,
            max_spp: tessera_render::v2::REALISTIC_MAX_SPP,
            max_bounces: 6,
            camera_sig: [u32::MAX; 7],
            scene_sig: (usize::MAX, 0, 0, 0, 0, 0, 0, 0),
            read_idx: 0,
            completed_spp: 0,
            tile_idx: 0,
            active_tile_size: tessera_render::v2::REALISTIC_TILE_SIZE,
            auto_focus_mm: None,
        }
    }
}

impl PtState {
    pub fn reset(&mut self) {
        self.read_idx = 0;
        self.completed_spp = 0;
        self.tile_idx = 0;
        self.active_tile_size = tessera_render::v2::REALISTIC_TILE_SIZE;
    }

    pub fn camera_signature(cam: &crate::camera::OrbitCamera) -> [u32; 7] {
        [
            cam.target[0].to_bits(),
            cam.target[1].to_bits(),
            cam.target[2].to_bits(),
            cam.yaw_rad.to_bits(),
            cam.pitch_rad.to_bits(),
            cam.dist_mm.to_bits(),
            cam.fov_y_deg.to_bits(),
        ]
    }

    /// Update tracked camera/scene state and reset accumulation on any change.
    /// Returns `true` when camera or scene changed (so callers refresh auto-focus).
    pub fn sync(&mut self, cam: &crate::camera::OrbitCamera, scene_sig: (usize, usize, usize, u32, u32, u32, u32, u64)) -> bool {
        let cs = Self::camera_signature(cam);
        if self.camera_sig != cs || self.scene_sig != scene_sig {
            self.camera_sig = cs;
            self.scene_sig = scene_sig;
            self.auto_focus_mm = None;
            self.reset();
            return true;
        }
        false
    }

    #[inline]
    pub fn focus_distance_mm(&self, camera_dist: f32) -> f32 {
        if let Some(af) = self.auto_focus_mm {
            if af.is_finite() && af > 0.5 {
                return af;
            }
        }
        (camera_dist - 0.18 * self.scene_radius).max(1.0)
    }

    #[inline]
    pub fn aperture_mm(&self) -> f32 {
        if self.dof_enabled {
            tessera_render::v2::aperture_radius_mm(self.f_stop)
        } else {
            0.0
        }
    }

    /// Distance-adaptive studio aperture: keeps macro close-up inspections
    /// razor-sharp (zero foreground bokeh smear or Monte Carlo lens grain)
    /// while preserving subtle natural DoF on wider hero views.
    #[inline]
    pub fn effective_aperture_mm(&self, focus_dist: f32) -> f32 {
        let base = self.aperture_mm();
        if base <= 0.0 {
            return 0.0;
        }
        let r = self.scene_radius.max(5.0);
        let lo = 0.85 * r;
        let hi = 2.40 * r;
        let t = ((focus_dist - lo) / (hi - lo)).clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        base * smooth
    }
}

/// Cast the camera center ray against printed model segments to lock the
/// focal plane onto the exact visible surface as the user orbits or zooms.
pub fn compute_auto_focus_mm(
    model: Option<&crate::model::Model>,
    cam: &crate::camera::OrbitCamera,
    layer_idx: usize,
    printed_mask: u32,
) -> Option<f32> {
    compute_auto_focus_mm_range(model, cam, 0, layer_idx, printed_mask)
}

/// Cast the camera center ray against visible printed model segments in
/// `layer_min..=layer_idx` (falling back to the build-plate plane when the ray
/// misses the model) to keep the focal plane locked during interactive zoom.
pub fn compute_auto_focus_mm_range(
    model: Option<&crate::model::Model>,
    cam: &crate::camera::OrbitCamera,
    layer_min: usize,
    layer_idx: usize,
    printed_mask: u32,
) -> Option<f32> {
    let m = model.filter(|m| !m.layers.is_empty())?;
    let eye = cam.eye();
    let fwd_raw = [
        cam.target[0] - eye[0],
        cam.target[1] - eye[1],
        cam.target[2] - eye[2],
    ];
    let fl = (fwd_raw[0] * fwd_raw[0] + fwd_raw[1] * fwd_raw[1] + fwd_raw[2] * fwd_raw[2]).sqrt();
    if !fl.is_finite() || fl <= 1e-6 {
        return None;
    }
    let rd = [fwd_raw[0] / fl, fwd_raw[1] / fl, fwd_raw[2] / fl];
    let li = layer_idx.min(m.layers.len() - 1);
    let lo = layer_min.min(li);
    let mask = printed_mask & tessera_render::v2::PRINTED_ROLE_MASK;
    let mut best_t = f32::INFINITY;
    for layer in &m.layers[lo..=li] {
        let z = layer.z;
        // Quick Z-plane slab check: skip layers whose Z cannot be within cone
        if rd[2].abs() > 1e-4 {
            let tz = (z - eye[2]) / rd[2];
            if tz < 0.5 || tz > best_t + 2.0 {
                continue;
            }
            let px = eye[0] + rd[0] * tz;
            let py = eye[1] + rd[1] * tz;
            let pad = (1.8f32).max(0.015 * tz) + 1.0;
            if px < m.bbox_min[0] - pad || px > m.bbox_max[0] + pad
                || py < m.bbox_min[1] - pad || py > m.bbox_max[1] + pad
            {
                continue;
            }
        }
        for seg in &layer.segs {
            if !seg.extrude {
                continue;
            }
            let lt = (seg.role as u32).max(1);
            if lt >= 13 || ((mask >> lt) & 1) == 0 {
                continue;
            }
            let a = [seg.a[0], seg.a[1], z];
            let b = [seg.b[0], seg.b[1], z];
            let (t, _pt, d) = ray_segment_closest(eye, rd, a, b);
            if t > 0.5 && t < best_t && d <= (1.2f32).max(0.010 * t) {
                best_t = t;
            }
        }
    }
    if best_t.is_finite() {
        return Some(best_t);
    }
    // Fallback: intersect the build-plate plane so grazing/empty-bed zooms
    // still focus on the visible plate surface instead of a stale distance.
    let bed_z = model_bed_z(Some(m));
    if rd[2] < -1e-4 {
        let t_bed = (bed_z - eye[2]) / rd[2];
        if t_bed.is_finite() && t_bed > 0.5 && t_bed <= cam.dist_mm + 250.0 {
            return Some(t_bed);
        }
    }
    None
}

/// Lazily allocated HDR (Tier 2A) and `rgba32float` accumulation (Tier 2B) targets.
pub struct RealisticTargets {
    pub size: (u32, u32),
    pub hdr_color: wgpu::TextureView,
    pub hdr_msaa: Option<wgpu::TextureView>,
    pub hdr_depth: Option<wgpu::TextureView>,
    pub accum: [wgpu::TextureView; 2],
    /// Indexed `[ping_pong_read_idx][panel_slot]`.
    pub post_bgs: [[wgpu::BindGroup; 2]; 2],
    /// `[0]` reads `accum[0]` -> writes `accum[1]`; `[1]` reads `accum[1]` -> writes `accum[0]`.
    pub pt_bgs: Option<[wgpu::BindGroup; 2]>,
    pub pt_bgs_key: Option<PtMeshKey>,
}

/// Lazily allocated 1x G-Buffer and dual-scale GTAO ping-pong targets for
/// Editor Inspection Mode, resized only when the output target dimensions change.
pub struct EditorTargets {
    pub size: (u32, u32),
    pub depth_1x: wgpu::TextureView,
    pub normal_1x: wgpu::TextureView,
    pub gtao_out: wgpu::TextureView,
    pub gtao_bgs: [wgpu::BindGroup; 2],
    pub blur_bgs: [wgpu::BindGroup; 2],
    pub editor_recv_bg: wgpu::BindGroup,
    /// Shared studio/PEI bind group (`real_bgl`) reused by both CAD and Render
    /// modes without allocating HDR/path-tracer targets until Render is entered.
    pub real_bg: wgpu::BindGroup,
}

/// Compute internal `(sw, sh)` dimensions for dynamic Tier 3 scaling.
#[inline]
pub fn fast_scaled_dims(tw: u32, th: u32) -> (u32, u32) {
    let tw = tw.max(1);
    let th = th.max(1);
    let sw = (tw as f32 * tessera_render::v2::FAST_RENDER_SCALE).round() as u32;
    let sh = (th as f32 * tessera_render::v2::FAST_RENDER_SCALE).round() as u32;
    (sw.clamp(64.min(tw), tw), sh.clamp(64.min(th), th))
}

/// Map a full-resolution panel viewport into `[x0, y0, x1, y1]` inside `(sw, sh)`.
#[inline]
pub fn scaled_panel_rect(vp: (f32, f32, f32, f32), tw: u32, th: u32, sw: u32, sh: u32) -> [f32; 4] {
    let sx = sw as f32 / tw.max(1) as f32;
    let sy = sh as f32 / th.max(1) as f32;
    let x0 = (vp.0 * sx).round().clamp(0.0, sw.saturating_sub(1) as f32);
    let y0 = (vp.1 * sy).round().clamp(0.0, sh.saturating_sub(1) as f32);
    let x1 = ((vp.0 + vp.2) * sx).round().clamp(x0 + 1.0, sw as f32);
    let y1 = ((vp.1 + vp.3) * sy).round().clamp(y0 + 1.0, sh as f32);
    [x0, y0, x1, y1]
}

/// Lazily compiled 1x-sample pipelines for dynamic Tier 3 (0.68x scaled motion).
struct FastPipelines {
    editor_bg: wgpu::RenderPipeline,
    editor_plate: wgpu::RenderPipeline,
    swept: wgpu::RenderPipeline,
    real_bg: wgpu::RenderPipeline,
    real_plate: wgpu::RenderPipeline,
    real_swept: wgpu::RenderPipeline,
}

/// Lazily allocated 1x scaled CAD color + depth targets (zero `surface.configure`).
struct FastTargets {
    size: (u32, u32),
    scale_size: (u32, u32),
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    blit_bg: wgpu::BindGroup,
}

const TS_QUERY_COUNT: u32 = 12;
const TS_SHADOW: u32 = 0;
const TS_GBUF: u32 = 2;
const TS_GTAO: u32 = 4;
const TS_BLUR: u32 = 6;
const TS_MAIN: u32 = 8;
const TS_POST: u32 = 10;

/// Optional non-blocking hardware per-pass GPU timestamp timer (enabled only
/// when the adapter advertises `wgpu::Features::TIMESTAMP_QUERY`).
struct GpuPassTimer {
    query_set: wgpu::QuerySet,
    resolve_buf: wgpu::Buffer,
    readback_buf: wgpu::Buffer,
    period_ms: f64,
    pending_mask: u8,
    pending_is_pt: bool,
    map_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    latest: std::sync::Arc<std::sync::Mutex<crate::pacing::PassTimings>>,
}

impl GpuPassTimer {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let period_ns = f64::from(queue.get_timestamp_period());
        if !period_ns.is_finite() || period_ns <= 0.0 {
            return None;
        }
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("viz-pass-ts-qs"),
            ty: wgpu::QueryType::Timestamp,
            count: TS_QUERY_COUNT,
        });
        let resolve_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viz-pass-ts-resolve"),
            size: 256,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viz-pass-ts-readback"),
            size: 256,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            query_set,
            resolve_buf,
            readback_buf,
            period_ms: period_ns * 1e-6,
            pending_mask: 0,
            pending_is_pt: false,
            map_busy: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            latest: std::sync::Arc::new(std::sync::Mutex::new(crate::pacing::PassTimings::default())),
        })
    }

    #[inline]
    fn can_record(&self) -> bool {
        !self.map_busy.load(std::sync::atomic::Ordering::Acquire)
    }

    fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder, mask: u8, is_pt: bool) {
        if mask == 0 || !self.can_record() {
            return;
        }
        let count = if is_pt { 2 } else { TS_QUERY_COUNT };
        encoder.resolve_query_set(&self.query_set, 0..count, &self.resolve_buf, 0);
        encoder.copy_buffer_to_buffer(
            &self.resolve_buf,
            0,
            &self.readback_buf,
            0,
            u64::from(count) * 8,
        );
        self.pending_mask = mask;
        self.pending_is_pt = is_pt;
    }

    fn kick_readback(&mut self) {
        use std::sync::atomic::Ordering;
        let mask = self.pending_mask;
        if mask == 0 {
            return;
        }
        if self.map_busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
            self.pending_mask = 0;
            return;
        }
        self.pending_mask = 0;
        let is_pt = self.pending_is_pt;
        let count = if is_pt { 2usize } else { TS_QUERY_COUNT as usize };
        let bytes = (count * 8) as u64;
        let buf = self.readback_buf.clone();
        let busy = std::sync::Arc::clone(&self.map_busy);
        let latest = std::sync::Arc::clone(&self.latest);
        let period_ms = self.period_ms;
        self.readback_buf.slice(0..bytes).map_async(wgpu::MapMode::Read, move |res| {
            if res.is_ok() {
                let mut vals = [0u64; TS_QUERY_COUNT as usize];
                let mapped_ok = if let Ok(view) = buf.slice(0..bytes).get_mapped_range() {
                    for (dst, chunk) in vals[..count].iter_mut().zip(view.chunks_exact(8)) {
                        if let Ok(arr) = <[u8; 8]>::try_from(chunk) {
                            *dst = u64::from_le_bytes(arr);
                        }
                    }
                    true
                } else {
                    false
                };
                buf.unmap();
                if mapped_ok {
                let delta_ms = |slot: usize| -> f32 {
                    (vals[slot + 1].saturating_sub(vals[slot]) as f64 * period_ms) as f32
                };
                if let Ok(mut guard) = latest.lock() {
                    if is_pt {
                        guard.merge_sample(crate::pacing::PASS_PT, delta_ms(0));
                    } else {
                        if (mask & crate::pacing::PASS_SHADOW) != 0 {
                            guard.merge_sample(crate::pacing::PASS_SHADOW, delta_ms(TS_SHADOW as usize));
                        }
                        if (mask & crate::pacing::PASS_GBUF) != 0 {
                            guard.merge_sample(crate::pacing::PASS_GBUF, delta_ms(TS_GBUF as usize));
                        }
                        if (mask & crate::pacing::PASS_GTAO) != 0 {
                            let sum = delta_ms(TS_GTAO as usize)
                                + delta_ms(TS_BLUR as usize);
                            guard.merge_sample(crate::pacing::PASS_GTAO, sum);
                        }
                        if (mask & crate::pacing::PASS_MAIN) != 0 {
                            guard.merge_sample(crate::pacing::PASS_MAIN, delta_ms(TS_MAIN as usize));
                        }
                        if (mask & crate::pacing::PASS_POST) != 0 {
                            guard.merge_sample(crate::pacing::PASS_POST, delta_ms(TS_POST as usize));
                        }
                    }
                }
                }
            }
            busy.store(false, Ordering::Release);
        });
    }

    fn snapshot(&self) -> crate::pacing::PassTimings {
        self.latest.lock().map(|g| *g).unwrap_or_default()
    }
}

#[inline]
fn rp_ts(qs: Option<&wgpu::QuerySet>, slot: u32) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
    qs.map(|query_set| wgpu::RenderPassTimestampWrites {
        query_set,
        beginning_of_pass_write_index: Some(slot),
        end_of_pass_write_index: Some(slot + 1),
    })
}

#[inline]
fn cp_ts(qs: Option<&wgpu::QuerySet>, slot: u32) -> Option<wgpu::ComputePassTimestampWrites<'_>> {
    qs.map(|query_set| wgpu::ComputePassTimestampWrites {
        query_set,
        beginning_of_pass_write_index: Some(slot),
        end_of_pass_write_index: Some(slot + 1),
    })
}

/// Pure helper returning whether the shadow depth map must be re-rasterized.
#[inline]
pub fn should_rebuild_shadow(
    shadow_enabled: bool,
    cached: Option<ShadowCacheKey>,
    next: ShadowCacheKey,
) -> bool {
    shadow_enabled && cached != Some(next)
}

pub struct VizGpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub tube_bgl: wgpu::BindGroupLayout,
    pub swept_pipeline: wgpu::RenderPipeline,
    /// V2 line-preview pipeline (CLAIM-1154 Volumetric card, off state):
    /// same instance buffers as the bead pass, LineList centerlines. Built
    /// lazily on the first RENDER_LINES frame.
    line_pipeline: Option<wgpu::RenderPipeline>,
    pub plate_vb: wgpu::Buffer,
    pub plate_ib: wgpu::Buffer,
    pub plate_count: u32,
    /// Directional ray-cast shadow map (2048x2048 Depth32Float) + pipelines/bind groups.
    /// Two 96-byte UBO slots share the single depth texture so 2-panel compare
    /// mode can encode both panels' shadow+main passes in one command encoder
    /// without `queue.write_buffer` clobbering panel 0's uniforms.
    pub shadow_pipeline: wgpu::RenderPipeline,
    pub shadow_hot_pipeline: wgpu::RenderPipeline,
    /// Modular WGSL FDM print defect uniform bind group layout (@group(3)).
    pub shader_defects_bgl: wgpu::BindGroupLayout,
    pub shader_defects_buf: wgpu::Buffer,
    pub shader_defects_bg: wgpu::BindGroup,
    pub shader_defects: tessera_render::defects::DefectUniforms,
    /// Alpha-blended instanced catenary stringing/ooze pass. Built lazily on
    /// the first frame that actually has stringing strands.
    stringing_pipeline: Option<wgpu::RenderPipeline>,
    pub stringing_mesh_vb: wgpu::Buffer,
    pub stringing_mesh_ib: wgpu::Buffer,
    pub stringing_index_count: u32,
    pub stringing_vb: Option<wgpu::Buffer>,
    pub stringing_count: u32,
    pub shadow_view: wgpu::TextureView,
    pub rim_shadow_view: wgpu::TextureView,
    pub shadow_ubos: [wgpu::Buffer; 2],
    pub rim_shadow_ubos: [wgpu::Buffer; 2],
    pub shadow_pass_bgs: [wgpu::BindGroup; 2],
    pub rim_shadow_pass_bgs: [wgpu::BindGroup; 2],
    pub shadow_bgs: [wgpu::BindGroup; 2],
    pub shadow_bgl: wgpu::BindGroupLayout,
    pub shadow_key: Option<ShadowCacheKey>,
    shadow_ubo_bytes: [Option<[u8; SHADOW_UBO_BYTES]>; 2],
    rim_shadow_ubo_bytes: [Option<[u8; SHADOW_UBO_BYTES]>; 2],
    /// Editor Inspection Mode (Phase 1): 1x Reversed-Z G-Buffer, dual-scale
    /// GTAO + bilateral blur compute pipelines, 2-panel uniform slots, and a
    /// 1x1 white dummy AO bind group for Studio Mode.
    pub editor_bgl: wgpu::BindGroupLayout,
    pub gtao_bgl: wgpu::BindGroupLayout,
    pub gtao_blur_bgl: wgpu::BindGroupLayout,
    pub gbuffer_plate_pipeline: wgpu::RenderPipeline,
    pub gbuffer_swept_pipeline: wgpu::RenderPipeline,
    pub gtao_pipeline: wgpu::ComputePipeline,
    pub gtao_blur_pipeline: wgpu::ComputePipeline,
    pub editor_ubo: wgpu::Buffer,
    editor_ubo_bytes: Option<[u8; EDITOR_UBO_BYTES]>,
    gtao_cache_key: Option<u64>,
    post_ubo_bytes: [Option<[u8; POST_UBO_BYTES]>; 2],
    pub gtao_ubos: [wgpu::Buffer; 2],
    pub blur_ubos: [wgpu::Buffer; 2],
    pub gtao_sampler: wgpu::Sampler,
    pub editor_dummy_bg: wgpu::BindGroup,
    pub editor_targets: Option<EditorTargets>,
    /// Realistic 3D Preview (Phase 2A interactive HDR + Phase 2B BVH path tracer).
    pub real_bgl: wgpu::BindGroupLayout,
    pub pt_bgl: wgpu::BindGroupLayout,
    pub post_bgl: wgpu::BindGroupLayout,
    /// Shared `realistic_v2.wgsl` module (parsed once; reused by the eagerly
    /// built Editor display pipelines and the lazily built Realistic ones).
    realistic_module: wgpu::ShaderModule,
    /// Realistic Mode HDR pipelines (bg/plate/swept), created on first use so
    /// Studio/Editor startup never compiles them.
    realistic_pipelines: Option<tessera_render::v2::RealisticPipelines>,
    pub editor_bg_pipeline: wgpu::RenderPipeline,
    pub editor_plate_pipeline: wgpu::RenderPipeline,
    /// Path-tracer compute pipelines, created on first PT dispatch.
    pt_pipelines: Option<tessera_render::v2::PathtracePipelines>,
    /// HDR post-process pipeline, created on first Realistic Mode frame.
    post_pipeline: Option<wgpu::RenderPipeline>,
    pub ltc1_view: wgpu::TextureView,
    pub ltc2_view: wgpu::TextureView,
    pub pei_grain_view: wgpu::TextureView,
    pub pei_sampler: wgpu::Sampler,
    pub real_ubo: wgpu::Buffer,
    real_ubo_bytes: Option<[u8; REAL_UBO_BYTES]>,
    pub real_dummy_bg: wgpu::BindGroup,
    pub pt_ubo: wgpu::Buffer,
    pub post_ubos: [wgpu::Buffer; 2],
    pub hdr_samples: u32,
    pub realistic_targets: Option<RealisticTargets>,
    pub pt_mesh: Option<PtMeshGpu>,
    pub pt: PtState,
    /// Render-mode-only print oddity simulation parameters (default: clean).
    pub defects: tessera_render::v2::DefectParams,
    /// Dynamic performance tier (`0` = full, `1` = fast GTAO/PCF/DoF,
    /// `2` = skip G-Buffer/GTAO, `3` = 0.68x internal scale + 1x MSAA).
    pub perf_tier: u8,
    color_format: wgpu::TextureFormat,
    blit_bgl: wgpu::BindGroupLayout,
    blit_pipeline: wgpu::RenderPipeline,
    fast_pipelines: Option<FastPipelines>,
    fast_targets: Option<FastTargets>,
    gpu_timer: Option<GpuPassTimer>,
    /// Bitmask of `pacing::PASS_*` executed by the most recently encoded frame.
    pub last_pass_mask: u8,
    /// True if the most recently encoded frame re-rasterized the shadow map.
    pub last_shadow_rebuilt: bool,
    /// When true, frames draw only the v2 plate (no tubes, no bg triangle).
    /// Orbit camera state, shared by the wgpu viewport so the JS side can drive
    /// pan/zoom/fit without THREE.OrbitControls.
    pub camera: crate::camera::OrbitCamera,
    /// Validated MSAA sample count the pipelines were built for (from
    /// `RenderConfig::msaa_count`). Callers size MSAA targets from this.
    pub samples: u32,
}

/// sRGB (display, 0..1) → linear-light intensity. Derivation: the role
/// palette (`tessera_render::ROLE_COLORS_DEFAULT`) and every hardcoded
/// shader albedo (bed hex, brass) were authored as sRGB display colors —
/// picked from hex swatches / THREE materials — but the PBR shader treats
/// its inputs as linear light. Feeding sRGB as linear over-brightens
/// midtones into the ACES shoulder (washed, flat look) and disagrees with
/// the sRGB surface on web (HW re-encode) vs `Rgba8Unorm` headless (none).
/// Piecewise exact transfer (linear segment below 0.04045, else power 2.4);
/// pin: `srgb_to_linear(0.5) ≈ 0.2140`. Applied once in `tint_palette`,
/// the single choke point for uniform upload; the shader hardcodes are
/// precomputed-linear with the same formula (see `slicer_pbr.wgsl`).
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Visualization heatmap mode selector (mirrors the 8 HTML buttons).
/// 0 = role/feature, 1 = velocity, 2 = thermal, 3 = part fan, 4 = Z-layer,
/// 5 = volumetric flow, 6 = weld healing Dh, 7 = backpressure/swell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeatSpec {
    pub mode: u8,
    pub amb_c: f32,
    pub noz_c: f32,
    pub bed_c: f32,
}

impl HeatSpec {
    pub fn role() -> Self {
        Self { mode: 0, amb_c: 25.0, noz_c: 215.0, bed_c: 60.0 }
    }
    /// Wire constructor for the viewer buttons (`data-mode` 0..=7) plus
    /// the live ambient/nozzle inputs. Out-of-range modes and non-finite
    /// temps fall back to role/defaults instead of poisoning baked
    /// instance colors with NaN.
    pub fn wire(mode: u32, amb_c: f32, noz_c: f32) -> Self {
        Self {
            mode: if mode <= 7 { mode as u8 } else { 0 },
            amb_c: if amb_c.is_finite() { amb_c.clamp(-50.0, 120.0) } else { 25.0 },
            noz_c: if noz_c.is_finite() { noz_c.clamp(0.0, 500.0) } else { 215.0 },
            bed_c: 60.0,
        }
    }
}

/// Bead multiphysics port of the legacy `simulateThermalProfile`
/// (`viewer/main.js`): Churchill-Bernstein forced convection + bead decay,
/// De Gennes reptation healing, Carreau-Yasuda-Bagley backpressure.
/// Inputs are per-span (speed mm/s, bead w/h mm, span duration s, fan 0..1,
/// packet nozzle °C, layer Z mm); ambient 25 °C and bed 60 °C are fixed at
/// bake time (the thermal *normalization* uses the live UI temps instead).
/// Returns `(bead_temp_c, healing_dh_0_1, pressure_mpa)`. Never NaN.
pub fn bead_physics(
    speed_mm_s: f32,
    width_mm: f32,
    height_mm: f32,
    dur_s: f32,
    fan_01: f32,
    nozzle_c: f32,
    z_mm: f32,
) -> (f32, f32, f32) {
    const AMB: f32 = 25.0;
    const BED: f32 = 60.0;
    let fan = fan_01.clamp(0.0, 1.0);
    let speed = speed_mm_s.max(0.0);
    let w = width_mm.clamp(0.05, 2.5);
    let h = height_mm.clamp(0.04, 2.0);
    let dur = if dur_s.is_finite() { dur_s.max(0.0) } else { 0.0 };
    // --- 1. Churchill-Bernstein convection + bead decay ---
    let v_air = 0.25 + 4.25 * fan;
    let v_tool = speed * 1e-3;
    let u_eff = (v_air * v_air + v_tool * v_tool).sqrt();
    let rho_air = 1.15f32;
    let mu_air = 1.85e-5f32;
    let k_air = 0.026f32;
    let pr = 0.71f32;
    let d_char = 0.0004f32;
    let re_d = (rho_air * u_eff * d_char) / mu_air;
    let pr_term = (0.62 * pr.cbrt()) / (1.0 + (0.4 / pr).powf(2.0 / 3.0)).powf(0.25);
    let nu_d = 0.3 + pr_term * re_d.sqrt() * (1.0 + (re_d / 282000.0).powf(0.625)).powf(0.8);
    let h_conv = (k_air / d_char) * nu_d.max(0.85);
    let bed_influence = (-z_mm.max(0.0) / 15.0).exp();
    let t_sub = AMB + (BED - AMB) * bed_influence;
    let p_over_a = (w + 2.0 * h) / (w * h * 1e-3);
    let rho_cp = 1240.0 * 1800.0;
    let beta = (h_conv * p_over_a) / rho_cp;
    let bead_decay = (-beta * dur * 0.5).exp();
    let t_bead = AMB + (nozzle_c - AMB) * bead_decay + (BED - AMB) * bed_influence * 0.15;
    let t_int = 0.5 * (t_bead + t_sub);
    // --- 2. De Gennes reptation healing Dh ---
    let t_int_k = t_int + 273.15;
    let tg_k = 333.15;
    let t_ref_k = 483.15;
    let heal: f32 = if t_int_k > tg_k {
        let tau_rep = 0.085 * (7817.7 * (1.0 / t_int_k - 1.0 / t_ref_k)).exp();
        let di = dur / tau_rep.max(1e-5);
        di.powf(0.25).min(1.0).max(0.0)
    } else {
        0.0
    };
    // --- 3. Carreau-Yasuda-Bagley backpressure ---
    let flow_q = speed * w * h; // mm^3/s
    let pressure: f32 = if flow_q <= 1e-6 {
        0.0
    } else {
        let q_m3s = flow_q * 1e-9;
        let r_cap = 0.0002;
        let l_cap = 0.0008;
        let gamma_dot = (4.0 * q_m3s) / (std::f32::consts::PI * r_cap * r_cap * r_cap);
        let t_noz_k = nozzle_c + 273.15;
        let at: f32 = if t_noz_k <= tg_k + 100.0 {
            let dt = t_noz_k - t_ref_k;
            (-17.44 * dt * std::f32::consts::LN_10 / (51.6 + dt).max(1.0)).exp()
        } else {
            (7817.7 * (1.0 / t_noz_k - 1.0 / t_ref_k)).exp()
        };
        let eta0 = 1250.0 * at;
        let eta_inf = 1.5 * at;
        let lambda = 0.045 * at;
        let u_cy = (lambda * gamma_dot).powf(1.8);
        let eta = eta_inf + (eta0 - eta_inf) * (1.0 + u_cy).powf((0.32 - 1.0) / 1.8);
        let tau_w = eta * gamma_dot;
        let v_cap = q_m3s / (std::f32::consts::PI * r_cap * r_cap);
        let t_res = l_cap / (v_cap + 1e-12);
        let s_r = 0.65 * (lambda * gamma_dot).powf(0.32) * (-0.15 * t_res / lambda.max(1e-6)).exp();
        let n_bagley = 1.2 + 0.45 * s_r;
        let dp = (2.0 * (l_cap / r_cap) + 2.0 * n_bagley) * tau_w;
        (dp * 1e-6).max(0.0)
    };
    let fix = |v: f32| if v.is_finite() { v } else { 0.0 };
    (fix(t_bead), fix(heal), fix(pressure))
}

fn hue2rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 { t += 1.0; }
    if t > 1.0 { t -= 1.0; }
    if t < 1.0 / 6.0 { return p + (q - p) * 6.0 * t; }
    if t < 1.0 / 2.0 { return q; }
    if t < 2.0 / 3.0 { return p + (q - p) * (2.0 / 3.0 - t) * 6.0; }
    p
}

/// THREE.Color.setHSL port (h,s,l all 0..1) → sRGB 0..1.
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let h = (h % 1.0 + 1.0) % 1.0;
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    if s <= 1e-6 {
        return [l, l, l];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    [hue2rgb(p, q, h + 1.0 / 3.0), hue2rgb(p, q, h), hue2rgb(p, q, h - 1.0 / 3.0)]
}

fn speed_rgb(speed: f32) -> [f32; 3] {
    hsl_to_rgb((1.0 - (speed / 300.0).clamp(0.0, 1.0)) * 0.65, 0.95, 0.5)
}

fn thermal_rgb(temp_c: f32, amb_c: f32, noz_c: f32) -> [f32; 3] {
    let span = (noz_c - amb_c).max(1.0);
    let t = ((temp_c - amb_c) / span).clamp(0.0, 1.0);
    if t < 0.33 {
        [0.1, 0.2 + t * 2.4, 0.8]
    } else if t < 0.66 {
        let sub = (t - 0.33) / 0.33;
        [sub, 0.9, 0.8 * (1.0 - sub)]
    } else {
        let sub = (t - 0.66) / 0.34;
        [1.0, 0.9 * (1.0 - sub * 0.7), 0.1]
    }
}

fn fan_rgb(fan_01: f32) -> [f32; 3] {
    let t = fan_01.clamp(0.0, 1.0);
    [0.2 * (1.0 - t), 0.5 + 0.5 * t, 0.9 * t]
}

fn healing_rgb(dh: f32) -> [f32; 3] {
    let t = dh.clamp(0.0, 1.0);
    if t < 0.30 {
        let sub = t / 0.30;
        [0.85 + 0.15 * sub, 0.15 * sub, 0.15 * sub]
    } else if t < 0.65 {
        let sub = (t - 0.30) / 0.35;
        [1.0, 0.2 + 0.6 * sub, 0.0]
    } else if t < 0.90 {
        let sub = (t - 0.65) / 0.25;
        [1.0 - 0.85 * sub, 0.8 + 0.18 * sub, 0.2 * sub]
    } else {
        let sub = (t - 0.90) / 0.10;
        [0.15 * (1.0 - sub), 0.98, 0.2 + 0.8 * sub]
    }
}

fn pressure_rgb(p_mpa: f32) -> [f32; 3] {
    let t = (p_mpa / 18.0).clamp(0.0, 1.0);
    if t < 0.25 {
        let sub = t / 0.25;
        [0.1, 0.2 + 0.6 * sub, 0.95]
    } else if t < 0.55 {
        let sub = (t - 0.25) / 0.30;
        [0.1 + 0.9 * sub, 0.8 + 0.18 * sub, 0.95 * (1.0 - sub)]
    } else if t < 0.80 {
        let sub = (t - 0.55) / 0.25;
        [1.0, 0.98 - 0.78 * sub, 0.05]
    } else {
        let sub = (t - 0.80) / 0.20;
        [1.0, 0.2 * (1.0 - sub), 0.05 + 0.85 * sub]
    }
}

/// Baked heat albedo (linear light) for one segment under `spec`.
/// Travels (extrude=false) read ambient temp, zero healing/pressure/flow
/// like the legacy viewer. Bead dims come from the baked `Seg` record
/// (nominal 0.42 x 0.2 mm for `.gcode`-era spans).
pub fn heat_albedo(spec: &HeatSpec, seg: &crate::model::Seg, z_mm: f32) -> [f32; 3] {
    if spec.mode == 0 {
        return [0.0; 3];
    }
    let dx = seg.b[0] - seg.a[0];
    let dy = seg.b[1] - seg.a[1];
    let len = (dx * dx + dy * dy).sqrt();
    let speed = if seg.dur > 1e-9 { len / seg.dur } else { 0.0 };
    let w = seg.width_mm;
    let h = seg.height_mm;
    let srgb = match spec.mode {
        1 => speed_rgb(speed),
        2 => thermal_rgb(if seg.extrude { seg.temp_c } else { spec.amb_c }, spec.amb_c, spec.noz_c),
        3 => fan_rgb(seg.fan_01),
        4 => hsl_to_rgb((z_mm.max(0.0).min(50.0) / 50.0) * 0.7, 0.9, 0.5),
        5 => {
            let flow = if seg.extrude { speed * w * h } else { 0.0 };
            hsl_to_rgb((1.0 - (flow / 25.0).clamp(0.0, 1.0)) * 0.5, 0.95, 0.5)
        }
        6 => healing_rgb(if seg.extrude { seg.heal_dh } else { 0.0 }),
        7 => pressure_rgb(if seg.extrude { seg.pressure_mpa } else { 0.0 }),
        _ => return [0.0; 3],
    };
    [srgb_to_linear(srgb[0]), srgb_to_linear(srgb[1]), srgb_to_linear(srgb[2])]
}


/// Tinted palette for a panel. Derivation: bead/plate rows 0..=12 scale
/// with the panel tint (compare view tints per model); rows 13/14 are UI
/// furniture (orifice mouth, bed reticle) ported from the legacy viewer's
/// constant THREE materials, so they keep their palette colors at any tint.
/// All 15 rows are sRGB-authored, decoded to linear here so the shader's
/// linear math + output encode round-trips to the legacy display colors.
pub fn tint_palette(tint: [f32; 3]) -> [[f32; 4]; 15] {
    let mut p = tessera_render::ROLE_COLORS_DEFAULT;
    for row in p.iter_mut() {
        row[0] = srgb_to_linear(row[0]);
        row[1] = srgb_to_linear(row[1]);
        row[2] = srgb_to_linear(row[2]);
    }
    for row in p[..13].iter_mut() {
        row[0] *= tint[0];
        row[1] *= tint[1];
        row[2] *= tint[2];
    }
    p
}

/// Build-plate geometry (mm). Faithful port of the legacy three.js bed
/// (CLAIM-1002): a fixed 220x220 plate at 0..220 with a 10 mm grid (flat
/// shader row 15 = 0x1f2738), a green center cross (row 17 = 0x00d26a),
/// a border frame (row 16 = 0x3d4b66) and the RGB AxesHelper(30) triad
/// (rows 18/19/20) — the PBR-lit grey-tube grid read as "not similar at
/// all". Rows 15..=20 bypass panel tint, seam-AO and studio lighting in
/// the shader, so the plate matches legacy 1px lines at any tint. The frame
/// expands past 220 only when the model itself exceeds the bed (bbox union);
/// degenerate bboxes still yield the 220 bed so the viewport never floats
/// on void. All plate/axes rows are unpickable UI chrome (see `pick`).
/// Border emits first: `panel_for` promises the plate is instances[0].
/// Thin 0.25 x 0.03 mm section reads as a hairline at phone zoom.
pub const BED_SIZE_MM: f32 = 220.0;
pub const PLATE_MARGIN_MM: f32 = 10.0;
pub const PLATE_SPACING_MM: f32 = 10.0;

fn bead_instance(
    a: [f32; 2],
    b: [f32; 2],
    z: f32,
    role: u32,
    width_mm: f32,
    height_mm: f32,
    heat: [f32; 3],
) -> tessera_render::ToolpathSegmentInstance {
    let w = if width_mm > 0.01 { width_mm } else { 0.42 };
    let h = if height_mm > 0.01 { height_mm } else { 0.2 };
    tessera_render::ToolpathSegmentInstance::new(
        [a[0], a[1], z],
        [b[0], b[1], z],
        role.max(1),
        w,
        w,
        h,
        h,
    )
    .with_heat(heat)
}

/// Travel hairline (thin tube, unknown-grey palette row 0).
/// Derivation: the legacy three.js viewer drew travels as thin slate lines
/// that grew with the playhead; the native cutover (CLAIM-955) dropped them
/// and CLAIM-995 preserved the skip. 0.12 mm ~ 1/3 bead width reads as a
/// hairline at phone zoom without hiding adjacent beads. Pure Z-hop
/// lifts/drops collapse to a 2D point (hop travels join the layer at its Z)
/// and are skipped here — the nozzle marker still animates through them.
/// Squared-length epsilon 1e-4 mm² (0.01 mm) filters f32 spline endpoint
/// rounding noise (>1000x above f32 ULP at 110 mm, 40x below any real travel).
fn push_travel(
    instances: &mut Vec<tessera_render::ToolpathSegmentInstance>,
    a: [f32; 2],
    b: [f32; 2],
    z: f32,
    heat: [f32; 3],
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    if dx * dx + dy * dy < 1e-4 {
        return;
    }
    instances.push(
        tessera_render::ToolpathSegmentInstance::new(
            [a[0], a[1], z],
            [b[0], b[1], z],
            0,
            0.12,
            0.12,
            0.12,
            0.12,
        )
        .with_heat(heat),
    );
}

/// Fixed 220 bed (0..220) with grid + green center cross + border frame at
/// z=0; expands past 220 only for models that exceed the bed. Degenerate
/// (empty) bboxes still emit the 220 bed so the viewport never floats on
/// void.
pub fn plate_instances(m: &crate::model::Model) -> Vec<tessera_render::ToolpathSegmentInstance> {
    // Empty models carry an inside-out bbox ([inf]..[-inf]); the union below
    // must ignore non-finite bounds, never poison the fixed bed.
    let (mut x0, mut x1) = (0.0f32, BED_SIZE_MM);
    let (mut y0, mut y1) = (0.0f32, BED_SIZE_MM);
    // Expand past the bed only where the model itself hangs off it; a model
    // that fits keeps the exact legacy 0..220 frame (no margin padding in).
    if m.bbox_min[0].is_finite() && m.bbox_min[0] < 0.0 {
        x0 = m.bbox_min[0] - PLATE_MARGIN_MM;
    }
    if m.bbox_max[0].is_finite() && m.bbox_max[0] > BED_SIZE_MM {
        x1 = m.bbox_max[0] + PLATE_MARGIN_MM;
    }
    if m.bbox_min[1].is_finite() && m.bbox_min[1] < 0.0 {
        y0 = m.bbox_min[1] - PLATE_MARGIN_MM;
    }
    if m.bbox_max[1].is_finite() && m.bbox_max[1] > BED_SIZE_MM {
        y1 = m.bbox_max[1] + PLATE_MARGIN_MM;
    }
    fn plate_tube(
        a: [f32; 3],
        b: [f32; 3],
        line_type: u32,
    ) -> tessera_render::ToolpathSegmentInstance {
        let w = match line_type {
            16 => 0.40,
            17 => 0.35,
            _ => 0.28,
        };
        tessera_render::ToolpathSegmentInstance::new(a, b, line_type, w, w, 0.03, 0.03)
    }
    // Green (row 17) rides 0.02 mm above the dark grid: the tube
    // pipeline tests depth Less with writes on, so coplanar crossings
    // keep the first-drawn instance and the horizontal center line
    // reads cut by every dark vertical. Same lift value as the Z-axis
    // column, invisible at any zoom, decisive at each crossing.
    const GREEN_LIFT_MM: f32 = 0.02;
    let mut v = Vec::new();
    // Border frame first (panel_for promises plate-first). Legacy slate.
    v.push(plate_tube([x0, y0, 0.0], [x1, y0, 0.0], 16));
    v.push(plate_tube([x1, y0, 0.0], [x1, y1, 0.0], 16));
    v.push(plate_tube([x1, y1, 0.0], [x0, y1, 0.0], 16));
    v.push(plate_tube([x0, y1, 0.0], [x0, y0, 0.0], 16));
    // Interior grid strictly inside the frame (no duplicate tubes at the
    // bounds). Dark lines (row 15) emit first; the green center cross
    // (row 17) emits after ALL of them so no crossing can cut it.
    let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let mut x = x0 + PLATE_SPACING_MM;
    while x <= x1 - 1e-6 {
        v.push(plate_tube([x, y0, 0.0], [x, y1, 0.0], 15));
        x += PLATE_SPACING_MM;
    }
    let mut y = y0 + PLATE_SPACING_MM;
    while y <= y1 - 1e-6 {
        v.push(plate_tube([x0, y, 0.0], [x1, y, 0.0], 15));
        y += PLATE_SPACING_MM;
    }
    v.push(plate_tube(
        [cx, y0, GREEN_LIFT_MM],
        [cx, y1, GREEN_LIFT_MM],
        17,
    ));
    v.push(plate_tube(
        [x0, cy, GREEN_LIFT_MM],
        [x1, cy, GREEN_LIFT_MM],
        17,
    ));
    // RGB axes triad at the bed origin (legacy AxesHelper(30)): X red,
    // Y green, Z blue. Z rises so the column never z-fights the grid.
    v.push(plate_tube([0.0, 0.0, 0.0], [30.0, 0.0, 0.0], 18));
    v.push(plate_tube([0.0, 0.0, 0.0], [0.0, 30.0, 0.0], 19));
    v.push(plate_tube([0.0, 0.0, 0.02], [0.0, 0.0, 30.0], 20));
    v
}

/// Fit volume for `viz_camera_fit` (CLAIM-1132): the fixed 220 bed,
/// expanded past the bed exactly like `plate_instances` (margin 10).
/// Derivation: `fit_to_bbox` centers the orbit target on the volume
/// center, so fitting the MODEL union recenters + zooms every load (the
/// boot plate starts on the default corner target [0,0,0], then jumps).
/// The plate is the stable frame — boot (empty), chunked polls (partial)
/// and done (full boat) all fit this identical volume, so the first
/// paint is already centered and later loads never move the camera.
/// Takes raw 2D bboxes (what `Model` stores) so unit tests pin it
/// without GPU; z is 0..0 (the bed plane dominates the fit radius).
pub fn plate_fit_bbox(boxes: &[([f32; 2], [f32; 2])]) -> ([f32; 3], [f32; 3]) {
    let (mut x0, mut x1) = (0.0f32, BED_SIZE_MM);
    let (mut y0, mut y1) = (0.0f32, BED_SIZE_MM);
    for (bmin, bmax) in boxes {
        if bmin[0].is_finite() && bmin[0] < 0.0 {
            x0 = x0.min(bmin[0] - PLATE_MARGIN_MM);
        }
        if bmax[0].is_finite() && bmax[0] > BED_SIZE_MM {
            x1 = x1.max(bmax[0] + PLATE_MARGIN_MM);
        }
        if bmin[1].is_finite() && bmin[1] < 0.0 {
            y0 = y0.min(bmin[1] - PLATE_MARGIN_MM);
        }
        if bmax[1].is_finite() && bmax[1] > BED_SIZE_MM {
            y1 = y1.max(bmax[1] + PLATE_MARGIN_MM);
        }
    }
    ([x0, y0, 0.0], [x1, y1, 0.0])
}

pub fn pick_samples(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> u32 {
    let feats = adapter.get_texture_format_features(format);
    let flags = feats.flags;
    let ok4 = flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4)
        && flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);
    let ok2 = flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X2)
        && flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);
    resolve_samples(ok4, ok2, force_single_sample())
}

/// Pure sample-count policy (CLAIM-1124): 4x when the adapter offers
/// multisample render + resolve for the surface format, else 1x.
/// WebGPU forbids sample_count=2 (only 1 or 4 are legal), so `ok2` is ignored.
/// `force1` is the LVH_FORCE_SAMPLES=1 diagnostic override, so a desktop
/// headless run can reproduce a phone-class 1x adapter for proof frames.
pub fn resolve_samples(ok4: bool, _ok2: bool, force1: bool) -> u32 {
    if force1 {
        return 1;
    }
    if ok4 {
        return 4;
    }
    1
}

/// Diagnostic override: LVH_FORCE_SAMPLES=1 pins single-sample rendering.
/// Headless-only proof aid (mirrors a phone-class adapter); the served
/// viewer never sets it.
pub fn force_single_sample() -> bool {
    std::env::var("LVH_FORCE_SAMPLES").ok().as_deref() == Some("1")
}

/// HUD density tag (CLAIM-1124): the negotiated MSAA level, so telemetry
/// states each frame's own density (devicePixelRatio rides in the JS dbg
/// line; the sample count lives here in Rust).
pub fn msaa_tag(samples: u32) -> String {
    format!("msaa={samples}x")
}

/// Multisampled color + depth views for one frame when `samples > 1`.
/// `TextureView` keeps its texture alive, so callers store the views and
/// re-create them on resize (no per-frame allocation on the gesture path).
pub struct AaTargets {
    pub color: wgpu::TextureView,
    pub depth: wgpu::TextureView,
}

/// (re)create the MSAA color + depth views for `w`x`h` using `depth_format`,
/// or `None` when `samples <= 1` (direct render, no resolve).
pub fn create_aa_targets_with_depth(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    w: u32,
    h: u32,
    samples: u32,
) -> Option<AaTargets> {
    if samples <= 1 {
        return None;
    }
    let (w, h) = (w.max(1), h.max(1));
    let color = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("aa-color"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let depth = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("aa-depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: depth_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    Some(AaTargets { color, depth })
}

/// (re)create the MSAA color + `Depth24Plus` depth views for `w`x`h` (v1 path),
/// or `None` when `samples <= 1`.
pub fn create_aa_targets(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    w: u32,
    h: u32,
    samples: u32,
) -> Option<AaTargets> {
    create_aa_targets_with_depth(device, format, wgpu::TextureFormat::Depth24Plus, w, h, samples)
}

/// Pack a [`tessera_render::TubeMesh`] into shader `TubeVertex`es.
/// Negotiate MSAA sample count for the `Rgba16Float` Realistic HDR target.
pub fn pick_hdr_samples(adapter: &wgpu::Adapter) -> u32 {
    pick_samples(adapter, tessera_render::v2::V2_HDR_FORMAT)
}

pub fn init(
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    samples: u32,
) -> VizGpu {
    init_with_hdr_samples(device, queue, format, samples, samples)
}

pub fn init_with_hdr_samples(
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    samples: u32,
    hdr_samples_in: u32,
) -> VizGpu {
    let cfg = RenderConfig {
        samples,
        hdr: false,
    };
    let tube_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("slicer-pbr-globals-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<Globals>() as u64),
            },
            count: None,
        }],
    });
    let camera = crate::camera::OrbitCamera::default();
    // V2 plate quad (CLAIM-1115): static geometry, uploaded once like the
    // unit tube; per-frame cost is one indexed draw per panel.
    let (plate_verts, plate_indices) = tessera_render::v2::plate_quad();
    let shadow_pass_bgl = tessera_render::v2::create_shadow_pass_bgl(&device);
    let shadow_bgl = tessera_render::v2::create_shadow_bgl(&device);
    let shader_defects_bgl = tessera_render::defects::create_defects_bgl(&device);
    let shader_defects = tessera_render::defects::DefectUniforms::default();
    let shader_defects_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("shader-defects-ubo"),
        contents: bytemuck::bytes_of(&shader_defects),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let shader_defects_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("shader-defects-bg"),
        layout: &shader_defects_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: shader_defects_buf.as_entire_binding(),
        }],
    });
    let shadow_pipeline =
        tessera_render::v2::create_shadow_pipeline(&device, &shadow_pass_bgl, &shader_defects_bgl);
    let shadow_hot_pipeline =
        tessera_render::v2::create_shadow_hot_pipeline(&device, &shadow_pass_bgl, &shader_defects_bgl);
    let shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("shadow-map-2d"),
        size: wgpu::Extent3d {
            width: tessera_render::v2::SHADOW_MAP_SIZE,
            height: tessera_render::v2::SHADOW_MAP_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let shadow_view = shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let rim_shadow_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rim-shadow-depth"),
        size: wgpu::Extent3d {
            width: tessera_render::v2::RIM_SHADOW_MAP_SIZE,
            height: tessera_render::v2::RIM_SHADOW_MAP_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let rim_shadow_view = rim_shadow_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("shadow-cmp-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });
    let (def_center, def_he) = tessera_render::v2::SHADOW_DEFAULT_BOUNDS;
    let init_shadow = tessera_render::v2::ShadowUniforms::new_studio_perspective(def_center, def_he, 0.0, u32::MAX, false);
    let mut init_shadow_bytes = [0u8; SHADOW_UBO_BYTES];
    init_shadow_bytes.copy_from_slice(bytemuck::bytes_of(&init_shadow));
    let make_shadow_ubo = |label: &str| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(&init_shadow),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        })
    };
    let shadow_ubos = [make_shadow_ubo("shadow-ubo-0"), make_shadow_ubo("shadow-ubo-1")];
    let rim_shadow_ubos = [make_shadow_ubo("rim-shadow-ubo-0"), make_shadow_ubo("rim-shadow-ubo-1")];
    let make_pass_bg = |label: &str, ubo: &wgpu::Buffer| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &shadow_pass_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ubo.as_entire_binding(),
            }],
        })
    };
    let shadow_pass_bgs = [
        make_pass_bg("shadow-pass-bg-0", &shadow_ubos[0]),
        make_pass_bg("shadow-pass-bg-1", &shadow_ubos[1]),
    ];
    let rim_shadow_pass_bgs = [
        make_pass_bg("rim-shadow-pass-bg-0", &rim_shadow_ubos[0]),
        make_pass_bg("rim-shadow-pass-bg-1", &rim_shadow_ubos[1]),
    ];
    let make_recv_bg = |label: &str, ubo: &wgpu::Buffer| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &shadow_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&rim_shadow_view),
                },
            ],
        })
    };
    let shadow_bgs = [
        make_recv_bg("shadow-recv-bg-0", &shadow_ubos[0]),
        make_recv_bg("shadow-recv-bg-1", &shadow_ubos[1]),
    ];
    let editor_bgl = tessera_render::v2::create_editor_bgl(&device);
    let gtao_bgl = tessera_render::v2::create_gtao_bgl(&device);
    let gtao_blur_bgl = tessera_render::v2::create_gtao_blur_bgl(&device);
    let gbuffer_plate_pipeline =
        tessera_render::v2::create_gbuffer_plate_pipeline(&device, &tube_bgl);
    let gbuffer_swept_pipeline =
        tessera_render::v2::create_gbuffer_swept_pipeline(&device, &tube_bgl);
    let gtao_pipeline = tessera_render::v2::create_gtao_pipeline(&device, &gtao_bgl);
    let gtao_blur_pipeline = tessera_render::v2::create_gtao_blur_pipeline(&device, &gtao_blur_bgl);
    let init_editor = tessera_render::v2::EditorParams::new(false);
    let mut init_editor_bytes = [0u8; EDITOR_UBO_BYTES];
    init_editor_bytes.copy_from_slice(bytemuck::bytes_of(&init_editor));
    let editor_ubo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("editor-ubo"),
        contents: &init_editor_bytes,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let make_zero_ubo = |label: &str, size: usize| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let gtao_sz = std::mem::size_of::<tessera_render::v2::GtaoUniforms>();
    let blur_sz = std::mem::size_of::<tessera_render::v2::BlurUniforms>();
    let gtao_ubos = [
        make_zero_ubo("gtao-ubo-0", gtao_sz),
        make_zero_ubo("gtao-ubo-1", gtao_sz),
    ];
    let blur_ubos = [
        make_zero_ubo("gtao-blur-ubo-0", blur_sz),
        make_zero_ubo("gtao-blur-ubo-1", blur_sz),
    ];
    let gtao_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("gtao-linear-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });
    let dummy_ao_view = device
        .create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: Some("gtao-dummy-1x1"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            // R=255 (ao=1.0 unoccluded); GBA=128 (0.502 -> depth_n_raw≈0, len≈0.007 < 0.15)
            // so swept_v2.wgsl & realistic_v2.wgsl cleanly fall back to vertex wall_n
            // during perf_tier >= 2 orbit frames instead of overwriting normals with (+1,-1,+1).
            &[255, 128, 128, 128],
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
    let editor_dummy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("editor-dummy-bg"),
        layout: &editor_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: editor_ubo.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&dummy_ao_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&gtao_sampler),
            },
        ],
    });
    let swept_pipeline = tessera_render::v2::create_swept_pipeline(
        &device,
        format,
        cfg.msaa_count(),
        &tube_bgl,
        &shadow_bgl,
        &editor_bgl,
        &shader_defects_bgl,
    );
    let (s_verts, s_indices) = tessera_render::defects::unit_stringing_ribbon(12);
    let stringing_mesh_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("stringing-mesh-vb"),
        contents: bytemuck::cast_slice(&s_verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let stringing_mesh_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("stringing-mesh-ib"),
        contents: bytemuck::cast_slice(&s_indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let stringing_index_count = s_indices.len() as u32;
    let hdr_samples = if hdr_samples_in >= 4 { 4 } else { 1 };
    let (ltc1_view, ltc2_view) = tessera_render::v2::create_ltc_textures(&device, &queue);
    let real_bgl = tessera_render::v2::create_realistic_bgl(&device);
    let pt_bgl = tessera_render::v2::create_pathtrace_bgl(&device);
    let post_bgl = tessera_render::v2::create_post_bgl(&device);
    // Parse realistic_v2.wgsl once and build only the Editor display
    // pipelines here; the HDR Realistic pipelines and the path-tracer
    // compute pipelines are created lazily on first use (see
    // `ensure_realistic_pipelines` / `ensure_pt_pipelines`).
    let realistic_module = tessera_render::v2::create_realistic_shader_module(&device);
    let editor_pipes = tessera_render::v2::EditorPipelines::new(
        &device, &realistic_module, format, cfg.msaa_count(), &tube_bgl, &shadow_bgl, &real_bgl,
    );
    let editor_bg_pipeline = editor_pipes.bg;
    let editor_plate_pipeline = editor_pipes.plate;
    let init_real = tessera_render::v2::RealisticUniforms::studio(def_center, 30.0, 0.0, def_he);
    let mut init_real_bytes = [0u8; REAL_UBO_BYTES];
    init_real_bytes.copy_from_slice(bytemuck::bytes_of(&init_real));
    let real_ubo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("realistic-ubo"),
        contents: &init_real_bytes,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let (_pei_grain_tex, pei_grain_view, pei_sampler) =
        tessera_render::pei_bake::create_pei_grain_resources(&device, &queue);
    let real_dummy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("real-dummy-bg"),
        layout: &real_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: real_ubo.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dummy_ao_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&ltc1_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&ltc2_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&gtao_sampler) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&pei_grain_view) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&pei_sampler) },
        ],
    });
    let blit_bgl = tessera_render::v2::create_blit_bgl(&device);
    let blit_pipeline = tessera_render::v2::create_blit_pipeline(&device, format, &blit_bgl);
    let pt_ubo = make_zero_ubo("pathtrace-ubo", std::mem::size_of::<tessera_render::v2::PtUniforms>());
    let post_sz = std::mem::size_of::<tessera_render::v2::PostUniforms>();
    let post_ubos = [make_zero_ubo("post-ubo-0", post_sz), make_zero_ubo("post-ubo-1", post_sz)];
    let plate_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("plate-v2-vb"),
        contents: bytemuck::cast_slice(&plate_verts),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let plate_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("plate-v2-ib"),
        contents: bytemuck::cast_slice(&plate_indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let gpu_timer = GpuPassTimer::new(&device, &queue);
    VizGpu {
        device,
        queue,
        tube_bgl,
        swept_pipeline,
        line_pipeline: None,
        plate_vb,
        plate_ib,
        plate_count: plate_indices.len() as u32,
        shadow_pipeline,
        shadow_hot_pipeline,
        shader_defects_bgl,
        shader_defects_buf,
        shader_defects_bg,
        shader_defects,
        stringing_pipeline: None,
        stringing_mesh_vb,
        stringing_mesh_ib,
        stringing_index_count,
        stringing_vb: None,
        stringing_count: 0,
        shadow_view,
        rim_shadow_view,
        shadow_ubos,
        rim_shadow_ubos,
        shadow_pass_bgs,
        rim_shadow_pass_bgs,
        shadow_bgs,
        shadow_bgl,
        shadow_key: None,
        shadow_ubo_bytes: [Some(init_shadow_bytes), Some(init_shadow_bytes)],
        rim_shadow_ubo_bytes: [Some(init_shadow_bytes), Some(init_shadow_bytes)],
        editor_bgl,
        gtao_bgl,
        gtao_blur_bgl,
        gbuffer_plate_pipeline,
        gbuffer_swept_pipeline,
        gtao_pipeline,
        gtao_blur_pipeline,
        editor_ubo,
        editor_ubo_bytes: Some(init_editor_bytes),
        gtao_cache_key: None,
        post_ubo_bytes: [None, None],
        gtao_ubos,
        blur_ubos,
        gtao_sampler,
        editor_dummy_bg,
        editor_targets: None,
        real_bgl,
        pt_bgl,
        post_bgl,
        realistic_module,
        realistic_pipelines: None,
        editor_bg_pipeline,
        editor_plate_pipeline,
        pt_pipelines: None,
        post_pipeline: None,
        ltc1_view,
        ltc2_view,
        pei_grain_view,
        pei_sampler,
        real_ubo,
        real_ubo_bytes: Some(init_real_bytes),
        real_dummy_bg,
        pt_ubo,
        post_ubos,
        hdr_samples,
        realistic_targets: None,
        pt_mesh: None,
        pt: PtState::default(),
        defects: tessera_render::v2::DefectParams::clean(),
        perf_tier: 0,
        color_format: format,
        blit_bgl,
        blit_pipeline,
        fast_pipelines: None,
        fast_targets: None,
        gpu_timer,
        last_pass_mask: 0,
        last_shadow_rebuilt: false,
        camera,
        samples: cfg.msaa_count(),
    }
}

impl VizGpu {
    pub fn set_shader_defects(&mut self, d: tessera_render::defects::DefectUniforms) {
        if bytemuck::bytes_of(&self.shader_defects) != bytemuck::bytes_of(&d) {
            self.shader_defects = d;
            self.queue.write_buffer(&self.shader_defects_buf, 0, bytemuck::bytes_of(&d));
            self.shadow_key = None;
        }
    }

    pub fn shader_defects(&self) -> &tessera_render::defects::DefectUniforms {
        &self.shader_defects
    }

    pub fn set_stringing_instances(
        &mut self,
        instances: &[tessera_render::defects::StringingStrandInstance],
    ) {
        if instances.is_empty() {
            self.stringing_vb = None;
            self.stringing_count = 0;
            return;
        }
        let vb = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stringing-inst-vb"),
                contents: bytemuck::cast_slice(instances),
                usage: wgpu::BufferUsages::VERTEX,
            });
        self.stringing_vb = Some(vb);
        self.stringing_count = instances.len() as u32;
    }
    /// True when the active adapter enabled hardware `TIMESTAMP_QUERY` pass timing.
    pub fn has_gpu_timestamps(&self) -> bool {
        self.gpu_timer.is_some()
    }

    /// Start async non-blocking readback of the most recently resolved pass timestamps.
    /// Must be called strictly after `queue.submit()`.
    pub fn kick_gpu_timer_readback(&mut self) {
        if let Some(t) = self.gpu_timer.as_mut() {
            t.kick_readback();
        }
    }

    /// Snapshot the latest EWMA hardware per-pass GPU durations (ms).
    pub fn pass_timings(&self) -> crate::pacing::PassTimings {
        self.gpu_timer.as_ref().map(GpuPassTimer::snapshot).unwrap_or_default()
    }

    /// Mirror `OrbitCamera::drag` so the JS side can drive the viewport without THREE.
    pub fn camera_drag(&mut self, dx: f32, dy: f32) {
        self.camera.drag(dx, dy);
    }

    /// Mirror `OrbitCamera::zoom`.
    pub fn camera_zoom(&mut self, delta: f32) {
        self.camera.zoom(delta);
    }

    /// Mirror `OrbitCamera::pan`.
    pub fn camera_pan(&mut self, dx_px: f32, dy_px: f32, vh_px: f32) {
        self.camera.pan(dx_px, dy_px, vh_px);
    }

    /// Mirror `OrbitCamera::fit_to_bbox`.
    /// V2 visibility probe (CLAIM-1115): when on, frames draw only the
    /// bright plate (no tubes, no bg triangle). Persists until switched off.
    pub fn camera_fit_to_bbox(&mut self, min: [f32; 3], max: [f32; 3]) {
        self.camera.fit_to_bbox(min, max);
    }

    /// Configure studio anchor, bed elevation, and f-stop for Realistic Mode.
    pub fn set_realistic_scene(
        &mut self,
        center: [f32; 3],
        radius: f32,
        bed_z_mm: f32,
        f_stop: f32,
    ) {
        self.pt.scene_center = center;
        self.pt.scene_radius = radius.max(1.0);
        self.pt.bed_z_mm = bed_z_mm;
        if f_stop.is_finite() {
            self.pt.f_stop = f_stop.max(0.0);
        }
    }

    /// Mirror `OrbitCamera::set_fov_deg` and invalidate progressive accumulation.
    pub fn camera_set_fov(&mut self, fov_deg: f32) {
        self.camera.set_fov_deg(fov_deg);
    }

    /// Mirror `OrbitCamera::set_view` (CLAIM-1154 camera presets).
    /// Target + distance survive; the caller composes with `fit_to_bbox`.
    pub fn camera_set_view(&mut self, yaw_deg: f32, pitch_deg: f32) {
        self.camera.set_view(yaw_deg, pitch_deg);
    }
}

pub fn make_globals(p: &Panel) -> tessera_render::Globals {
    tessera_render::Globals {
        view_proj: p.view_proj,
        camera_pos: p.camera_pos,
        _pad0: 0.0,
        base_color: [1.0, 1.0, 1.0],
        subsurface_strength: 0.0,
        role_color: p.role_color,
        // `.x` heat mode; `.y` feature mask, `.z` render flags (CLAIM-1154).
        // Trailing `.w` stays 0: the 352-byte layout is unchanged, so the v1
        // shader (which reads only `.x`) keeps validating its prefix.
        color_mode: [p.color_mode, p.feature_mask, p.render_flags, 0],
    }
}

/// Same as [`make_globals`] with `view_proj` replaced by the v2 Reversed-Z
/// matrix (`Panel.view_proj` stays standard 0..1 for `pick` / v1).
pub fn make_v2_globals(p: &Panel, view_proj_rz: [[f32; 4]; 4]) -> tessera_render::Globals {
    make_v2_globals_with_bed(p, view_proj_rz, 0.0)
}

/// Same as [`make_v2_globals`], also stashing `bed_z_mm` in `subsurface_strength`
/// (unused by v2 shaders) so `gbuffer_v2.wgsl` lifts its plate to match PEI Z.
pub fn make_v2_globals_with_bed(
    p: &Panel,
    view_proj_rz: [[f32; 4]; 4],
    bed_z_mm: f32,
) -> tessera_render::Globals {
    let mut g = make_globals(p);
    g.view_proj = view_proj_rz;
    g.subsurface_strength = bed_z_mm;
    g
}

/// CLAIM-1154 display constants: sidebar Feature Visibility Filter +
/// Volumetric card, ported from the retired v1 checkbox set
/// (`viewer/main.js` pre-CLAIM-1140) to GPU state.
impl Panel {
    /// Bit N = `line_type` N drawn. Bits 0..=21 cover travel (0), roles
    /// 1..=12, orifice 13, reticle 14, debug chrome 15..=20, nozzle 21.
    pub const FEATURE_MASK_ALL: u32 = 0x003F_FFFF;
    /// Bit N of the mask for one `line_type` (N <= 21 fits the u32).
    pub const fn feature_bit(line_type: u32) -> u32 {
        1u32 << line_type
    }
    /// Render-effect flags in `render_flags` / `color_mode.z`.
    pub const RENDER_SMOOTH: u32 = 1 << 0; // Tube Shader: lambert shading
    pub const RENDER_DROOP: u32 = 1 << 1; // Squish & Droop: mid-span sag
    pub const RENDER_WAVE: u32 = 1 << 2; // Wave overhang stabilizer ribs
    pub const RENDER_LINES: u32 = 1 << 3; // Volumetric off: line preview
    pub const RENDER_EDITOR: u32 = 1 << 4; // Editor Inspection Mode (CAD + GTAO)
    pub const RENDER_REALISTIC: u32 = 1 << 5; // Realistic 3D Preview (LTC/PCSS + PT)
    /// Sidebar checkbox defaults: tubes + smooth + droop on, wave/lines/editor off.
    pub const RENDER_FLAGS_DEFAULT: u32 = Self::RENDER_SMOOTH | Self::RENDER_DROOP;
}

/// Mask predicate, mirrored by the bead/v1 fragment shaders' discard:
/// `line_type <= 21` obeys its bit, everything else (future chrome) draws.
/// Tested below; the WGSL side is pinned by `line_mode_...` render tests
/// plus naga full-validation of both shader sources.
pub fn line_visible(feature_mask: u32, line_type: u32) -> bool {
    if line_type > 21 {
        return true;
    }
    (feature_mask & Panel::feature_bit(line_type)) != 0
}

/// Mid-span droop sag in mm (CLAIM-1154 squish & droop): bridge (5) and
/// overhang (7) spans sag half a layer at mid-span, zero at the anchors —
/// `sin(pi*t)` with `t` the axial 0..1 segment parameter. Squish itself is
/// inherent (tubes scale by extrusion width x layer height in-shader); this
/// flag adds the gravity sag the v1 builder used to bake into vertices.
/// Derivation: sag(t) = lh/2 * sin(pi*t); max lh/2 at t=1/2, ends pinned.
pub fn droop_sag(t_frac: f32, layer_h_mm: f32) -> f32 {
    0.5 * layer_h_mm * (std::f32::consts::PI * t_frac).sin()
}

/// Wave-stabilizer rib offset in mm (CLAIM-1154): overhang (7) spans grow
/// sinusoidal stiffening ribs, amplitude 0.3 mm, wavelength 4.0 mm, along
/// the segment's in-plane perpendicular. `s_mm` = axial mm from the span
/// start (`local_pos.z * seg_len` in-shader).
/// Derivation: off(s) = 0.3 * sin(2*pi*s/4); zeroes at anchors mod 4 mm.
pub fn wave_offset(s_mm: f32) -> f32 {
    0.3 * (std::f32::consts::TAU * s_mm / 4.0).sin()
}

/// Panel background color: faint tint-scaled lift over near-black.
/// Factored out of `assemble_panel` so the interactive loop can refresh
/// the bg on `viz_set_bg` frames without rebuilding any instances.
pub fn panel_bg(tint: [f32; 3], bg_f: f32) -> [f32; 4] {
    [
        0.02 + tint[0] * bg_f,
        0.02 + tint[1] * bg_f,
        0.03 + tint[2] * bg_f,
        1.0,
    ]
}

/// Camera-invariant content for `layer_idx`: plate chrome + every fully-drawn
/// prior layer (beads solid, travels as hairlines). Derivation (CLAIM-1024
/// orbit/zoom jank): `panel_for` rebuilt this whole stack — O(all prior
/// segments) pushes plus nozzle extends — on EVERY frame, including
/// camera-only gestures where not one instance byte changes (the old
/// CLAIM-1003 buffer-key skip only avoided the GPU upload, never the CPU
/// rebuild). Keyed by (model gen, layer) in the caller; orbit / zoom / pan /
/// viewport-resize-with-same-content never invalidates it. Clamp rule matches
/// `panel_for` exactly (`layer_idx.min(len.saturating_sub(1))`) so split +
/// assemble output is bit-identical to the old whole-panel build.
/// Append all segments of `layers` onto `instances` (extruded beads solid,
/// travels as hairlines). Used by both `prefix_instances` and incremental
/// chunked `.vir` loading so growing loads stay O(chunk) instead of O(N^2).
/// Frozen-layer LOD routing: extruded beads whose role is inner wall
/// (2/12) or infill (4/6) draw with the 6-sided LOD mesh once their layer
/// is frozen (below the playhead layer). Everything else — outer walls,
/// bridges, travels, plate chrome, nozzle, furniture, and the whole live
/// suffix — stays hero. Travels carry `line_type` 0 which maps to the
/// infill bucket, so routing keys off `(extrude, role)` here, never off
/// the instance's `line_type` field.
pub fn is_lod_role(role: u32) -> bool {
    matches!(role, 2 | 4 | 6 | 12)
}

/// Camera-invariant content for `layer_idx`, split by draw LOD: `lod`
/// holds frozen inner/infill (impostor quad), `hero` holds the plate plus every
/// other frozen instance (octagon mesh). The panel concatenates
/// `[lod | hero | suffix]` so `encode_frame` issues two ranged draws from
/// one instance buffer.
#[derive(Clone, Default, Debug)]
pub struct Prefix {
    pub lod: Vec<tessera_render::ToolpathSegmentInstance>,
    pub hero: Vec<tessera_render::ToolpathSegmentInstance>,
}

impl Prefix {
    /// Total resident instances (`lod.len() + hero.len()`): the buffer
    /// offset the suffix appends at.
    pub fn len(&self) -> usize {
        self.lod.len() + self.hero.len()
    }
    pub fn is_empty(&self) -> bool {
        self.lod.is_empty() && self.hero.is_empty()
    }
}

/// Append all segments of `layers` onto a cached `Prefix`, routing each
/// frozen bead to its LOD region. Both regions stay append-only (LOD
/// deltas never splice the hero tail), so playback layer steps pay
/// O(delta) pushes; the lod/hero boundary shift is absorbed by a full GPU
/// re-upload (`prefix_dirty_from = 0` in web.rs), which the layer step
/// already paid before this split existed.
pub fn append_layer_instances(
    prefix: &mut Prefix,
    layers: &[crate::model::Layer],
    heat: &HeatSpec,
) {
    for prev in layers {
        for s in &prev.segs {
            if s.extrude {
                let inst = bead_instance(
                    s.a,
                    s.b,
                    prev.z,
                    s.role,
                    s.width_mm,
                    s.height_mm,
                    heat_albedo(heat, s, prev.z),
                );
                if is_lod_role(s.role) {
                    prefix.lod.push(inst);
                } else {
                    prefix.hero.push(inst);
                }
            } else {
                push_travel(&mut prefix.hero, s.a, s.b, prev.z, heat_albedo(heat, s, prev.z));
            }
        }
    }
}

pub fn prefix_instances(
    m: &crate::model::Model,
    layer_idx: usize,
    heat: &HeatSpec,
) -> Prefix {
    prefix_instances_range(m, 0, layer_idx, heat)
}

/// Camera-invariant content for visible prior layers `layer_min..layer_idx`
/// (with build plate chrome preserved).
pub fn prefix_instances_range(
    m: &crate::model::Model,
    layer_min: usize,
    layer_idx: usize,
    heat: &HeatSpec,
) -> Prefix {
    let li = layer_idx.min(m.layers.len().saturating_sub(1));
    let lo = layer_min.min(li);
    let prior = &m.layers[lo..li];
    let total_segs: usize = prior.iter().map(|l| l.segs.len()).sum();
    let mut lod_cap = 0usize;
    for prev in prior {
        for s in &prev.segs {
            if s.extrude && is_lod_role(s.role) {
                lod_cap += 1;
            }
        }
    }
    let hero_cap = total_segs - lod_cap;
    let mut hero = plate_instances(m);
    hero.reserve(hero_cap);
    let mut prefix = Prefix {
        lod: Vec::with_capacity(lod_cap),
        hero,
    };
    // All prior layers in [lo, li) fully drawn: beads solid, travels as hairlines.
    append_layer_instances(&mut prefix, prior, heat);
    prefix
}

/// Playhead-dependent suffix for `layer_idx` at `t_frac`: current-layer
/// segments drawn up to the playhead (finished fully, current partially,
/// travels as growing hairlines) plus the nozzle assembly + orifice +
/// bed reticle rooted at the exact tip. Only this (small: one layer +
/// ~50 nozzle tubes) rebuilds when the time slider scrubs; the deep-layer
/// stack above stays cached in `prefix_instances`. Empty current layer
/// emits nothing (not even the nozzle) — same rule `panel_for` always had.
pub fn suffix_instances(
    m: &crate::model::Model,
    layer_idx: usize,
    t_frac: f32,
    heat: &HeatSpec,
) -> Vec<tessera_render::ToolpathSegmentInstance> {
    let li = layer_idx.min(m.layers.len().saturating_sub(1));
    let empty_layer = crate::model::Layer::default();
    let layer = m.layers.get(li).unwrap_or(&empty_layer);
    if layer.segs.is_empty() {
        return Vec::new();
    }
    let lt = if t_frac.is_finite() {
        (t_frac * layer.dur()).max(0.0)
    } else {
        0.0
    };
    let t = (layer.t0 + lt).clamp(0.0, m.total_dur);
    let (si, frac) = if li + 1 < m.layers.len() && m.layers[li + 1].t0 <= t {
        // Mirror `model::locate(m, t)` stepping into the last layer with
        // `t0 <= t` (skipping any zero-duration layers) and taking its
        // first segment's frac (0.0 for >1e-9 seg, 1.0 for empty or
        // zero-duration seg).
        let mut next_li = li + 1;
        while next_li + 1 < m.layers.len() && m.layers[next_li + 1].t0 <= t {
            next_li += 1;
        }
        let next = &m.layers[next_li];
        let f = if next.segs.first().map_or(true, |s| s.dur <= 1e-9) {
            1.0
        } else {
            0.0
        };
        (0, f)
    } else {
        let lt = (t - layer.t0).max(0.0);
        let mut acc = 0.0f32;
        let len = layer.segs.len();
        let mut res = (len.saturating_sub(1), 1.0f32);
        for (i, s) in layer.segs.iter().enumerate() {
            if acc + s.dur >= lt || i + 1 == len {
                let f = if s.dur > 1e-9 {
                    ((lt - acc) / s.dur).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                res = (i, f);
                break;
            }
            acc += s.dur;
        }
        res
    };
    let z = layer.z;
    let mut instances = Vec::with_capacity(layer.segs.len().min(si + 1) + 64);
    // Render all finished segments fully: beads solid, travels as
    // hairlines (the nozzle animates through both).
    for s in &layer.segs[..si] {
        if s.extrude {
            instances.push(bead_instance(
                s.a,
                s.b,
                z,
                s.role,
                s.width_mm,
                s.height_mm,
                heat_albedo(heat, s, z),
            ));
        } else {
            push_travel(&mut instances, s.a, s.b, z, heat_albedo(heat, s, z));
        }
    }
    // Render the current segment partially up to frac
    if let Some(s) = layer.segs.get(si) {
        let cur = [
            s.a[0] + (s.b[0] - s.a[0]) * frac,
            s.a[1] + (s.b[1] - s.a[1]) * frac,
            z,
        ];
        if s.extrude && frac > 0.0 {
            instances.push(bead_instance(
                s.a,
                [cur[0], cur[1]],
                z,
                s.role,
                s.width_mm,
                s.height_mm,
                heat_albedo(heat, s, z),
            ));
        } else if !s.extrude && frac > 0.0 {
            // Current travel grows with the playhead like a bead does.
            push_travel(&mut instances, s.a, [cur[0], cur[1]], z, heat_albedo(heat, s, z));
        }
        // Nozzle always at the exact tip center: cone + hex body first
        // (tests pin instances[0] as the tip), then barrel stub, dark
        // orifice mouth, and the bed-projected reticle ring + crosshair.
        instances.extend(crate::nozzle::nozzle_instances(cur));
        instances.extend(crate::nozzle::barrel_instances(cur));
        instances.extend(crate::nozzle::orifice_instances(cur));
        instances.extend(crate::nozzle::reticle_instances(cur));
        // Layer-0 home marker (CLAIM-1153): machine home is the bed-center
        // ENDSTOP origin the entry hop starts from; at fit zoom the 0.12 mm
        // hairline is sub-pixel, so anchor it with the same bed-reticle
        // geometry the tip carries — static, every playhead position, layer
        // 0 only. Same bed z (0.05) and line_type 14 as the tip reticle, so
        // it reads as position chrome, not a bead (unpickable, untinted).
        if li == 0 {
            instances.extend(crate::nozzle::reticle_instances([
                vectra_core::hardware_map::toolhead_eboard::ENDSTOP_ORIGIN_MM,
                vectra_core::hardware_map::toolhead_eboard::ENDSTOP_ORIGIN_MM,
                z,
            ]));
        }
    }
    instances
}

/// Assemble a panel from cached content: `prefix` (camera-invariant stack,
/// already LOD-split) + `suffix` (playhead head). Single memcpy-concat per
/// region; no per-seg branching, so scrub/orbit frames pay O(prefix +
/// suffix) words, not O(segments) instance constructions. Output is the
/// panel the old whole-panel build produced, reordered to
/// `[lod | hero | suffix]` (pinned by `split_assemble_matches_panel_for`
/// + `lod_routes_frozen_inner_infill_first`).
pub fn assemble_panel(
    prefix: &Prefix,
    suffix: &[tessera_render::ToolpathSegmentInstance],
    vp: (f32, f32, f32, f32),
    tint: [f32; 3],
    bg_f: f32,
    cam: &crate::camera::OrbitCamera,
    heat: &HeatSpec,
) -> Panel {
    let mut instances = Vec::with_capacity(prefix.len() + suffix.len());
    instances.extend_from_slice(&prefix.lod);
    instances.extend_from_slice(&prefix.hero);
    instances.extend_from_slice(suffix);
    let aspect = vp.2 / vp.3;
    let bg = panel_bg(tint, bg_f);
    Panel {
        instances,
        lod_count: prefix.lod.len() as u32,
        view_proj: cam.view_proj(aspect),
        camera_pos: cam.eye(),
        role_color: tint_palette(tint),
        color_mode: heat.mode as u32,
        // Display state defaults: full visibility, smooth + droop on. The
        // wasm loop stamps the live App values right after build/refresh
        // (uniform-only, zero rebuild); headless/pick keep the defaults.
        feature_mask: Panel::FEATURE_MASK_ALL,
        render_flags: Panel::RENDER_FLAGS_DEFAULT,
        bg,
        viewport: vp,
    }
}

/// Camera-only refresh: recompute view_proj / camera_pos / viewport after a
/// drag / zoom / pan / fit with UNCHANGED content (same layer + playhead).
/// O(1): no instance rebuild, no allocation, no palette recompute — the
/// caller keeps its GPU instance buffer and rewrites only the 352-byte
/// globals uniform + 16-byte bg uniform. Content fields (instances,
/// role_color, bg) are untouched, so visual output is pixel-identical to a
/// full rebuild at the same camera.
pub fn refresh_camera(
    p: &mut Panel,
    vp: (f32, f32, f32, f32),
    cam: &crate::camera::OrbitCamera,
) {
    let aspect = vp.2 / vp.3;
    p.view_proj = cam.view_proj(aspect);
    p.camera_pos = cam.eye();
    p.viewport = vp;
}

/// Playback frame: advance only the playhead head, reusing the cached
/// prefix instead of memcpy-ing it again. The instance buffer already
/// holds the prefix (web.rs writes only the suffix region), so the CPU
/// panel must not re-copy it either — that copy is what made a deep
/// stack cost ~3x per frame (CLAIM-1068). The lod/hero boundary is
/// unchanged on t_frac-only frames, so `lod_count` is just re-stamped.
pub fn advance_playback(
    p: &mut Panel,
    prefix_lod_len: usize,
    prefix_len: usize,
    suffix: &[tessera_render::ToolpathSegmentInstance],
) {
    p.instances.truncate(prefix_len);
    p.instances.extend_from_slice(suffix);
    p.lod_count = prefix_lod_len as u32;
}

/// Build a panel for `m` at `layer_idx`, progress `t_frac` within the layer.
/// Nozzle marker appended as the last instance. Uses `cam` for the view-projection
/// matrix so the JS-side camera controls (drag/zoom/pan/fit) are reflected in the
/// rendered output without THREE.OrbitControls.
///
/// Thin wrapper over `prefix_instances` + `suffix_instances` +
/// `assemble_panel` (kept for the headless bin, picking, and tests); the
/// interactive wasm loop caches the prefix and calls `refresh_camera` for
/// camera-only frames instead of rebuilding here.
pub fn panel_for(
    m: &crate::model::Model,
    layer_idx: usize,
    t_frac: f32,
    vp: (f32, f32, f32, f32),
    tint: [f32; 3],
    bg_f: f32,
    cam: &crate::camera::OrbitCamera,
    heat: &HeatSpec,
) -> Panel {
    assemble_panel(
        &prefix_instances(m, layer_idx, heat),
        &suffix_instances(m, layer_idx, t_frac, heat),
        vp,
        tint,
        bg_f,
        cam,
        heat,
    )
}

/// Tap-to-pivot picking: unproject an NDC tap through the panel's
/// view-proj and return the nearest bead point under the ray, or `None`.
/// Derivation: unproject the near/far NDC corners to a world-space ray,
/// then scan bead instances for the smallest ray distance, nearest along
/// the ray winning. Only printed beads (line types 1..=12) are pickable —
/// plate/travel (0), nozzle/barrel (21), furniture (13/14) and bed/axes
/// chrome (15..=20) are UI chrome the legacy picker never hit either. Hit tolerance is
/// `max(0.6 mm, 0.002 * t)` with `t` the ray distance: 0.6 mm ≈ a finger
/// tap at any zoom, 0.2% of depth beyond that like a screen-space threshold.
/// Pinned numerically below (bead hit, furniture/plate miss, empty miss).
pub fn pick(panel: &Panel, ndc_x: f32, ndc_y: f32) -> Option<[f32; 3]> {
    if !ndc_x.is_finite() || !ndc_y.is_finite() {
        return None;
    }
    let inv = crate::camera::mat4_inverse(&panel.view_proj)?;
    let unproject = |d: f32| -> Option<[f32; 3]> {
        let h = crate::camera::mat4_transform_point(&inv, [ndc_x, ndc_y, d]);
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
    let mut best: Option<([f32; 3], f32)> = None;
    for i in &panel.instances {
        if !(1..=12).contains(&i.line_type) {
            continue;
        }
        // CLAIM-1154: hidden roles are not pickable (tap-to-pivot lands on
        // what the user actually sees).
        if !line_visible(panel.feature_mask, i.line_type) {
            continue;
        }
        let (t, pt, d) = ray_segment_closest(ro, rd, i.start_pos, i.end_pos);
        if t < 0.0 || d > (0.6f32).max(0.002 * t) {
            continue;
        }
        if best.map(|(_, bt)| t < bt).unwrap_or(true) {
            best = Some((pt, t));
        }
    }
    best.map(|(pt, _)| pt)
}

/// Closest approach between ray `ro + t*rd` (`rd` unit, `t >= 0`) and
/// segment `a -> b`: returns (t_ray, point_on_segment, distance).
/// Derivation (Eberly): minimize |w0 + t*u − s*v|² with u=rd, v=b−a,
/// w0=ro−a. Stationarity gives s=(e−b*d)/D with b=u·v, d=u·w0,
/// e=v·w0, D=c−b² (c=v·v); clamp s to [0,1], t=b*s−d clamped to ≥0
/// (re-solving s with t=0 on the boundary). Parallel (D≈0) or degenerate
/// (c≈0) segments fall back to matching along the segment axis.
fn ray_segment_closest(
    ro: [f32; 3],
    rd: [f32; 3],
    a: [f32; 3],
    b: [f32; 3],
) -> (f32, [f32; 3], f32) {
    let sub = |p: [f32; 3], q: [f32; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let dot = |p: [f32; 3], q: [f32; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let v = sub(b, a);
    let w0 = sub(ro, a);
    let c = dot(v, v);
    let safe_c = c.max(1e-18);
    let b1 = dot(rd, v);
    let d1 = dot(rd, w0);
    let e1 = dot(v, w0);
    let denom = c - b1 * b1;
    let mut s = if denom > 1e-12 {
        ((e1 - b1 * d1) / denom).clamp(0.0, 1.0)
    } else {
        (e1 / safe_c).clamp(0.0, 1.0)
    };
    let mut t = b1 * s - d1;
    if t < 0.0 {
        t = 0.0;
        s = (e1 / safe_c).clamp(0.0, 1.0);
    }
    let pt = [a[0] + v[0] * s, a[1] + v[1] * s, a[2] + v[2] * s];
    let diff = sub([ro[0] + rd[0] * t, ro[1] + rd[1] * t, ro[2] + rd[2] * t], pt);
    (t, pt, dot(diff, diff).sqrt())
}

/// Current text line for HUD: a compact one-liner formatted on demand from the
/// segment's own coordinates + role. Replaces the old `Layer::lines: Vec<String>`
/// indirection (dead-data strip: ~1-2 KB per layer on benchy).
pub fn current_line(m: &crate::model::Model, layer_idx: usize, t_frac: f32) -> String {
    use crate::model::locate;
    if m.layers.is_empty() {
        return String::new();
    }
    let li = layer_idx.min(m.layers.len() - 1);
    let layer = &m.layers[li];
    let (_, si, _) = locate(m, layer.t0 + t_frac * layer.dur());
    let s = match layer.segs.get(si) {
        Some(s) => s,
        None => return String::new(),
    };
    let role_name = match s.role {
        0 if !s.extrude => "TRAVEL",
        1 => "OW",
        2 => "IW",
        3 => "SKIN",
        4 => "INFILL",
        5 => "BRIDGE",
        6 => "SUPP",
        7 => "OH",
        8 => "BRIM",
        9 => "SKIRT",
        10 => "AERO",
        11 => "HOLE",
        12 => "BRICK",
        _ => "?",
    };
    // ~40 chars vs ~60-80 for the old "PKT z=... role=..." format.
    format!(
        "{} ({:.1},{:.1})->({:.1},{:.1}) @{:.2}",
        role_name, s.a[0], s.a[1], s.b[0], s.b[1], layer.z
    )
}

/// Debug clear override (`?clear=` phone probe): `Some([r,g,b])` replaces the
/// pipeline's default clear so a present fault (nothing reaches the screen)
/// reads differently from a content fault (clear shows, geometry missing).
/// `None` keeps the default. Alpha is always opaque.
fn resolve_clear(o: Option<[f32; 3]>, d: [f32; 3]) -> wgpu::Color {
    let c = o.unwrap_or(d);
    wgpu::Color { r: c[0] as f64, g: c[1] as f64, b: c[2] as f64, a: 1.0 }
}

fn begin_v2_color_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    color_view: &'a wgpu::TextureView,
    depth_view: &'a wgpu::TextureView,
    resolve_target: Option<&'a wgpu::TextureView>,
    clear_color: Option<wgpu::Color>,
    discard_transient: bool,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'a>>,
    label: &'static str,
) -> wgpu::RenderPass<'a> {
    let (color_load, depth_load) = match clear_color {
        // V2 main passes use Reversed-Z (near = 1.0, far = 0.0, compare Greater).
        Some(c) => (wgpu::LoadOp::Clear(c), wgpu::LoadOp::Clear(0.0)),
        None => (wgpu::LoadOp::Load, wgpu::LoadOp::Load),
    };
    // Keep resolved MSAA color and transient depth in on-chip tile memory on
    // mobile TBDR GPUs instead of flushing megabytes back to DRAM every frame.
    let color_store = if discard_transient && resolve_target.is_some() {
        wgpu::StoreOp::Discard
    } else {
        wgpu::StoreOp::Store
    };
    let depth_store = if discard_transient {
        wgpu::StoreOp::Discard
    } else {
        wgpu::StoreOp::Store
    };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color_view,
            resolve_target,
            ops: wgpu::Operations {
                load: color_load,
                store: color_store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth_view,
            depth_ops: Some(wgpu::Operations {
                load: depth_load,
                store: depth_store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn draw_swept_list<'a>(pass: &mut wgpu::RenderPass<'a>, draws: &'a [SweptDraw]) {
    for d in draws {
        if d.end > d.start {
            pass.set_vertex_buffer(0, d.vb_hot.slice(..));
            pass.set_vertex_buffer(1, d.vb_cold.slice(..));
            pass.set_index_buffer(d.ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.start..d.end, 0, 0..1);
        }
    }
}

fn draw_swept_hot_list<'a>(pass: &mut wgpu::RenderPass<'a>, draws: &'a [SweptDraw]) {
    for d in draws {
        if d.end > d.start {
            pass.set_vertex_buffer(0, d.vb_hot.slice(..));
            pass.set_index_buffer(d.ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(d.start..d.end, 0, 0..1);
        }
    }
}

/// Upload `ShadowUniforms` for `ubo_slot` when changed, and re-rasterize the
/// 2048x2048 depth map only when geometry, feature mask, or bounds changed.
fn prepare_panel_shadow(
    g: &mut VizGpu,
    encoder: &mut wgpu::CommandEncoder,
    ubo_slot: usize,
    p: &PanelDraw,
    spec: &PanelShadowSpec,
    draws: &[SweptDraw],
    realistic: bool,
    record_ts: bool,
) -> bool {
    let mut total_indices = 0u64;
    for d in draws {
        if d.end > d.start {
            total_indices += (d.end - d.start) as u64;
        }
    }
    let non_empty_draws = usize::from(total_indices > 0);
    let smooth_on = realistic
        || ((p.render_flags & Panel::RENDER_SMOOTH) != 0
            && (p.render_flags & Panel::RENDER_LINES) == 0);
    let shadow_enabled = total_indices > 0 && smooth_on;
    let mask = if realistic {
        p.feature_mask & tessera_render::v2::PRINTED_ROLE_MASK
    } else {
        p.feature_mask
    };
    let mut shadow_u = tessera_render::v2::ShadowUniforms::new_studio_perspective(
        spec.center,
        spec.half_extent,
        g.pt.bed_z_mm,
        mask,
        shadow_enabled,
    );
    let shift_q = if realistic { g.defects.shift_u16() } else { 0 };
    if shift_q != 0 {
        shadow_u.flags[1] = shift_q as u32;
        shadow_u.flags[2] = g.pt.bed_z_mm.to_bits();
    }
    shadow_u.flags[3] = u32::from(realistic);
    let mut ubo_bytes = [0u8; SHADOW_UBO_BYTES];
    ubo_bytes.copy_from_slice(bytemuck::bytes_of(&shadow_u));
    if g.shadow_ubo_bytes[ubo_slot] != Some(ubo_bytes) {
        g.queue.write_buffer(&g.shadow_ubos[ubo_slot], 0, &ubo_bytes);
        g.shadow_ubo_bytes[ubo_slot] = Some(ubo_bytes);
    }
    if realistic {
        let mut rim_shadow_u = shadow_u;
        rim_shadow_u.light_view_proj = shadow_u.rim_light_view_proj;
        let mut rim_ubo_bytes = [0u8; SHADOW_UBO_BYTES];
        rim_ubo_bytes.copy_from_slice(bytemuck::bytes_of(&rim_shadow_u));
        if g.rim_shadow_ubo_bytes[ubo_slot] != Some(rim_ubo_bytes) {
            g.queue.write_buffer(&g.rim_shadow_ubos[ubo_slot], 0, &rim_ubo_bytes);
            g.rim_shadow_ubo_bytes[ubo_slot] = Some(rim_ubo_bytes);
        }
    }
    let dir_tag = 1u8 | (u8::from(realistic) << 1);
    let mut next_key = ShadowCacheKey::build_with_dir(
        spec,
        mask,
        non_empty_draws,
        total_indices,
        dir_tag,
    );
    next_key.defect_shift_q = shift_q;
    if should_rebuild_shadow(shadow_enabled, g.shadow_key, next_key) {
        let qs = record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten();
        let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("layer-viz-shadow-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &g.shadow_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: rp_ts(qs, TS_SHADOW),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let use_hot_shadow = realistic || g.shader_defects.flags[0] == 0;
        spass.set_pipeline(if use_hot_shadow { &g.shadow_hot_pipeline } else { &g.shadow_pipeline });
        spass.set_bind_group(0, &g.shadow_pass_bgs[ubo_slot], &[]);
        spass.set_bind_group(3, &g.shader_defects_bg, &[]);
        if use_hot_shadow {
            draw_swept_hot_list(&mut spass, draws);
        } else {
            draw_swept_list(&mut spass, draws);
        }
        drop(spass);
        if realistic {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("layer-viz-rim-shadow-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &g.rim_shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rpass.set_pipeline(&g.shadow_hot_pipeline);
            rpass.set_bind_group(0, &g.rim_shadow_pass_bgs[ubo_slot], &[]);
            rpass.set_bind_group(3, &g.shader_defects_bg, &[]);
            draw_swept_hot_list(&mut rpass, draws);
            drop(rpass);
        }
        g.shadow_key = Some(next_key);
        return true;
    }
    false
}

fn ensure_editor_targets(g: &mut VizGpu, tw: u32, th: u32) {
    if g.editor_targets.as_ref().is_some_and(|t| t.size == (tw, th)) {
        return;
    }
    g.gtao_cache_key = None;
    let extent = wgpu::Extent3d {
        width: tw,
        height: th,
        depth_or_array_layers: 1,
    };
    let make_tex = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
        g.device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let depth_1x = make_tex(
        "gbuffer-depth-1x",
        tessera_render::v2::V2_DEPTH_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let normal_1x = make_tex(
        "gbuffer-normal-1x",
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let ao_usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
    let gtao_raw = make_tex("gtao-raw", wgpu::TextureFormat::Rgba8Unorm, ao_usage);
    let gtao_out = make_tex("gtao-out", wgpu::TextureFormat::Rgba8Unorm, ao_usage);
    let make_gtao_bg = |label: &str, ubo: &wgpu::Buffer| {
        g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &g.gtao_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&depth_1x) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&normal_1x) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&gtao_raw) },
            ],
        })
    };
    let make_blur_bg = |label: &str, ubo: &wgpu::Buffer, src: &wgpu::TextureView, dst: &wgpu::TextureView| {
        g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &g.gtao_blur_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&depth_1x) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&normal_1x) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(dst) },
            ],
        })
    };
    let gtao_bgs = [
        make_gtao_bg("gtao-bg-0", &g.gtao_ubos[0]),
        make_gtao_bg("gtao-bg-1", &g.gtao_ubos[1]),
    ];
    let blur_bgs = [
        make_blur_bg("gtao-blur-bg-0", &g.blur_ubos[0], &gtao_raw, &gtao_out),
        make_blur_bg("gtao-blur-bg-1", &g.blur_ubos[1], &gtao_raw, &gtao_out),
    ];
    let editor_recv_bg = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("editor-recv-bg"),
        layout: &g.editor_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: g.editor_ubo.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&gtao_out) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&g.gtao_sampler) },
        ],
    });
    let real_bg = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("real-bg"),
        layout: &g.real_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: g.real_ubo.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&gtao_out) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&g.ltc1_view) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&g.ltc2_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&g.gtao_sampler) },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&g.pei_grain_view) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&g.pei_sampler) },
        ],
    });
    let et_size = (tw, th);
    let real_needs_rebuild = g.realistic_targets.as_ref().is_some_and(|rt| rt.size != et_size);
    if real_needs_rebuild {
        g.realistic_targets = None;
    }
    g.editor_targets = Some(EditorTargets {
        size: et_size,
        depth_1x,
        normal_1x,
        gtao_out,
        gtao_bgs,
        blur_bgs,
        editor_recv_bg,
        real_bg,
    });
}

#[derive(Clone, Copy)]
struct GtaoPanelKeyInput {
    viewport: (f32, f32, f32, f32),
    feature_mask: u32,
    render_flags: u32,
    instance_count: u32,
    draw_count: usize,
    total_idx: u64,
    shadow_spec: Option<PanelShadowSpec>,
}

fn hash_gtao_cache_inputs(
    camera: &crate::camera::OrbitCamera,
    tw: u32,
    th: u32,
    fast_mode: bool,
    defect_shift_u16: u16,
    bed_z_mm: f32,
    plate_count: u32,
    panels: &[GtaoPanelKeyInput],
) -> u64 {
    use core::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tw.hash(&mut h);
    th.hash(&mut h);
    for v in camera.target {
        v.to_bits().hash(&mut h);
    }
    camera.dist_mm.to_bits().hash(&mut h);
    camera.yaw_rad.to_bits().hash(&mut h);
    camera.pitch_rad.to_bits().hash(&mut h);
    camera.fov_y_deg.to_bits().hash(&mut h);
    fast_mode.hash(&mut h);
    defect_shift_u16.hash(&mut h);
    bed_z_mm.to_bits().hash(&mut h);
    plate_count.hash(&mut h);
    panels.len().hash(&mut h);
    for p in panels {
        p.viewport.0.to_bits().hash(&mut h);
        p.viewport.1.to_bits().hash(&mut h);
        p.viewport.2.to_bits().hash(&mut h);
        p.viewport.3.to_bits().hash(&mut h);
        p.feature_mask.hash(&mut h);
        (p.render_flags & (Panel::RENDER_LINES | Panel::RENDER_REALISTIC)).hash(&mut h);
        p.instance_count.hash(&mut h);
        p.draw_count.hash(&mut h);
        p.total_idx.hash(&mut h);
        if let Some(spec) = p.shadow_spec {
            spec.model_gen.hash(&mut h);
            spec.layer_min.hash(&mut h);
            spec.layer_idx.hash(&mut h);
            spec.t_q.hash(&mut h);
            spec.half_extent.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

fn compute_gtao_cache_key(
    g: &VizGpu,
    tw: u32,
    th: u32,
    panels: &[PanelDraw],
    swept_bufs: &[Vec<SweptDraw>],
    shadow_specs: &[PanelShadowSpec],
) -> u64 {
    let inputs: Vec<GtaoPanelKeyInput> = panels
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (draw_count, total_idx) = swept_bufs.get(i).map_or((0, 0), |draws| {
                let sum = draws
                    .iter()
                    .filter(|d| d.end > d.start)
                    .map(|d| (d.end - d.start) as u64)
                    .sum();
                (draws.len(), sum)
            });
            GtaoPanelKeyInput {
                viewport: p.viewport,
                feature_mask: p.feature_mask,
                render_flags: p.render_flags,
                instance_count: p.instance_count,
                draw_count,
                total_idx,
                shadow_spec: shadow_specs.get(i).copied(),
            }
        })
        .collect();
    hash_gtao_cache_inputs(
        &g.camera,
        tw,
        th,
        g.perf_tier >= 1,
        g.defects.shift_u16(),
        g.pt.bed_z_mm,
        g.plate_count,
        &inputs,
    )
}

fn encode_editor_gtao(
    g: &mut VizGpu,
    encoder: &mut wgpu::CommandEncoder,
    tw: u32,
    th: u32,
    panels: &[PanelDraw],
    swept_bufs: &[Vec<SweptDraw>],
    shadow_specs: &[PanelShadowSpec],
    globals_bgs: &[wgpu::BindGroup],
    record_ts: bool,
) -> bool {
    ensure_editor_targets(g, tw, th);
    let cache_key = compute_gtao_cache_key(g, tw, th, panels, swept_bufs, shadow_specs);
    if g.gtao_cache_key == Some(cache_key) {
        return false;
    }
    let mut dispatches: Vec<(usize, u32, u32)> = Vec::with_capacity(panels.len());
    for (i, p) in panels.iter().enumerate() {
        let (x, y, w, h) = p.viewport;
        if w < 1.0 || h < 1.0 {
            continue;
        }
        let slot = i.min(1);
        let m = g.camera.v2_matrices(w / h.max(1.0));
        let vp_min_x = ((x - 0.5).ceil() as i32).clamp(0, tw as i32 - 1);
        let vp_min_y = ((y - 0.5).ceil() as i32).clamp(0, th as i32 - 1);
        let vp_end_x = ((x + w - 0.5).ceil() as i32).clamp(vp_min_x + 1, tw as i32);
        let vp_end_y = ((y + h - 0.5).ceil() as i32).clamp(vp_min_y + 1, th as i32);
        let dx = ((vp_end_x - vp_min_x) as u32).div_ceil(8);
        let dy = ((vp_end_y - vp_min_y) as u32).div_ceil(8);
        let gtao_u = tessera_render::v2::GtaoUniforms {
            proj: m.proj,
            inv_proj: m.inv_proj,
            view: m.view,
            vp_rect: [x, y, w, h],
            radii: [1.0 / w.max(1.0), 1.0 / h.max(1.0), 0.55, 18.0],
            depth_params: [m.near, m.far, 0.65, 0.0],
            flags: [0, u32::from(g.perf_tier >= 1), 0, 0],
        };
        let vp_bounds = [vp_min_x, vp_min_y, vp_end_x - 1, vp_end_y - 1];
        let blur_u = tessera_render::v2::BlurUniforms {
            vp_bounds,
            direction: [0, 0],
            near_mm: m.near,
            far_mm: m.far,
        };
        g.queue.write_buffer(&g.gtao_ubos[slot], 0, bytemuck::bytes_of(&gtao_u));
        g.queue.write_buffer(&g.blur_ubos[slot], 0, bytemuck::bytes_of(&blur_u));
        dispatches.push((slot, dx, dy));
    }
    let Some(et) = g.editor_targets.as_ref() else {
        return false;
    };
    let qs = record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten();
    {
        let mut gb = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("layer-viz-gbuffer-1x"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &et.normal_1x,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.0, g: 0.0, b: 1.0, a: 0.0 }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &et.depth_1x,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: rp_ts(qs, TS_GBUF),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        for (i, p) in panels.iter().enumerate() {
            let (x, y, w, h) = p.viewport;
            if w < 1.0 || h < 1.0 {
                continue;
            }
            let sx = ((x - 0.5).ceil() as i32).clamp(0, tw as i32 - 1) as u32;
            let sy = ((y - 0.5).ceil() as i32).clamp(0, th as i32 - 1) as u32;
            let sx_end = ((x + w - 0.5).ceil() as i32).clamp(sx as i32 + 1, tw as i32) as u32;
            let sy_end = ((y + h - 0.5).ceil() as i32).clamp(sy as i32 + 1, th as i32) as u32;
            gb.set_viewport(x, y, w, h, 0.0, 1.0);
            gb.set_scissor_rect(sx, sy, sx_end - sx, sy_end - sy);
            // Front-to-back: opaque beads first so Early-Z rejects occluded plate pixels.
            let draws = swept_bufs.get(i).map(Vec::as_slice).unwrap_or(&[]);
            if p.instance_count > 0 && !draws.is_empty() && (p.render_flags & Panel::RENDER_LINES) == 0 {
                gb.set_pipeline(&g.gbuffer_swept_pipeline);
                gb.set_bind_group(0, &globals_bgs[i], &[]);
                draw_swept_list(&mut gb, draws);
            }
            gb.set_pipeline(&g.gbuffer_plate_pipeline);
            gb.set_bind_group(0, &globals_bgs[i], &[]);
            gb.set_vertex_buffer(0, g.plate_vb.slice(..));
            gb.set_index_buffer(g.plate_ib.slice(..), wgpu::IndexFormat::Uint32);
            gb.draw_indexed(0..g.plate_count, 0, 0..1);
        }
    }
    let run_compute = |encoder: &mut wgpu::CommandEncoder,
                       label: &str,
                       pipeline: &wgpu::ComputePipeline,
                       bgs: &[wgpu::BindGroup; 2],
                       ts_slot: u32| {
        let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some(label),
            timestamp_writes: cp_ts(qs, ts_slot),
        });
        cp.set_pipeline(pipeline);
        for &(slot, dx, dy) in &dispatches {
            cp.set_bind_group(0, &bgs[slot], &[]);
            cp.dispatch_workgroups(dx, dy, 1);
        }
    };
    run_compute(encoder, "layer-viz-gtao", &g.gtao_pipeline, &et.gtao_bgs, TS_GTAO);
    run_compute(encoder, "layer-viz-gtao-blur", &g.gtao_blur_pipeline, &et.blur_bgs, TS_BLUR);
    g.gtao_cache_key = Some(cache_key);
    true
}

fn ensure_realistic_targets(g: &mut VizGpu, tw: u32, th: u32) {
    ensure_editor_targets(g, tw, th);
    if g.realistic_targets.as_ref().is_some_and(|t| t.size == (tw, th)) {
        return;
    }
    let Some(et) = g.editor_targets.as_ref() else {
        return;
    };
    let extent = wgpu::Extent3d { width: tw, height: th, depth_or_array_layers: 1 };
    let make_tex = |label: &str, format: wgpu::TextureFormat, samples: u32, usage: wgpu::TextureUsages| {
        g.device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let hdr_color = make_tex(
        "real-hdr-1x",
        tessera_render::v2::V2_HDR_FORMAT,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let hdr_msaa = (g.hdr_samples > 1).then(|| {
        make_tex(
            "real-hdr-msaa",
            tessera_render::v2::V2_HDR_FORMAT,
            g.hdr_samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
    });
    let hdr_depth = (g.hdr_samples != g.samples).then(|| {
        make_tex(
            "real-hdr-depth",
            tessera_render::v2::V2_DEPTH_FORMAT,
            g.hdr_samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
    });
    let accum_usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
    let accum = [
        make_tex("pt-accum-0", wgpu::TextureFormat::Rgba32Float, 1, accum_usage),
        make_tex("pt-accum-1", wgpu::TextureFormat::Rgba32Float, 1, accum_usage),
    ];
    let make_post = |label: &str, ubo: &wgpu::Buffer, pt_v: &wgpu::TextureView| {
        g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &g.post_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&hdr_color) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&et.depth_1x) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(pt_v) },
            ],
        })
    };
    let post_bgs = [
        [
            make_post("post-bg-0-0", &g.post_ubos[0], &accum[0]),
            make_post("post-bg-0-1", &g.post_ubos[1], &accum[0]),
        ],
        [
            make_post("post-bg-1-0", &g.post_ubos[0], &accum[1]),
            make_post("post-bg-1-1", &g.post_ubos[1], &accum[1]),
        ],
    ];
    g.realistic_targets = Some(RealisticTargets {
        size: (tw, th),
        hdr_color,
        hdr_msaa,
        hdr_depth,
        accum,
        post_bgs,
        pt_bgs: None,
        pt_bgs_key: None,
    });
    g.pt.reset();
}

fn sync_realistic_ubo(g: &mut VizGpu, shadow_half_extent: f32) {
    let mut ru = tessera_render::v2::RealisticUniforms::studio(
        g.pt.scene_center,
        g.pt.scene_radius,
        g.pt.bed_z_mm,
        shadow_half_extent,
    );
    // Keep full PCSS shadows identical at Tier 0 & Tier 1 so touch/drag never shifts shadows.
    ru.flags[0] = u32::from(g.perf_tier >= 2);
    let (da, db) = g.defects.to_uniform_vecs();
    ru.defect_a = da;
    ru.defect_b = db;
    let mut bytes = [0u8; REAL_UBO_BYTES];
    bytes.copy_from_slice(bytemuck::bytes_of(&ru));
    if g.real_ubo_bytes != Some(bytes) {
        g.queue.write_buffer(&g.real_ubo, 0, &bytes);
        g.real_ubo_bytes = Some(bytes);
    }
}

/// Build the HDR Realistic Mode pipelines on first use (one shared shader
/// module parse instead of one per pipeline at startup).
fn ensure_realistic_pipelines(g: &mut VizGpu) {
    if g.realistic_pipelines.is_some() {
        return;
    }
    g.realistic_pipelines = Some(tessera_render::v2::RealisticPipelines::new(
        &g.device,
        &g.realistic_module,
        g.hdr_samples,
        &g.tube_bgl,
        &g.shadow_bgl,
        &g.real_bgl,
    ));
}

/// Build both path-tracer compute specializations on first PT dispatch.
fn ensure_pt_pipelines(g: &mut VizGpu) {
    if g.pt_pipelines.is_some() {
        return;
    }
    g.pt_pipelines = Some(tessera_render::v2::PathtracePipelines::new(
        &g.device,
        &g.pt_bgl,
    ));
}

/// Build the 1px line-preview pipeline on the first RENDER_LINES frame.
fn ensure_line_pipeline(g: &mut VizGpu) {
    if g.line_pipeline.is_some() {
        return;
    }
    g.line_pipeline = Some(tessera_render::v2::create_line_pipeline(
        &g.device,
        g.color_format,
        g.samples,
        &g.tube_bgl,
    ));
}

/// Build the alpha-blended stringing pass on the first frame with strands.
fn ensure_stringing_pipeline(g: &mut VizGpu) {
    if g.stringing_pipeline.is_some() {
        return;
    }
    g.stringing_pipeline = Some(tessera_render::defects::create_stringing_pipeline(
        &g.device,
        g.color_format,
        g.samples,
        &g.tube_bgl,
    ));
}

/// Build the HDR post-process pipeline on first Realistic Mode output.
fn ensure_post_pipeline(g: &mut VizGpu) {
    if g.post_pipeline.is_some() {
        return;
    }
    g.post_pipeline = Some(tessera_render::v2::create_post_pipeline(
        &g.device,
        g.color_format,
        &g.post_bgl,
    ));
}

fn ensure_fast_pipelines(g: &mut VizGpu) {
    if g.fast_pipelines.is_some() {
        return;
    }
    // One shared realistic_v2.wgsl module builds all five 1x pipelines.
    let editor = tessera_render::v2::EditorPipelines::new(
        &g.device, &g.realistic_module, g.color_format, 1,
        &g.tube_bgl, &g.shadow_bgl, &g.real_bgl,
    );
    let real = tessera_render::v2::RealisticPipelines::new(
        &g.device, &g.realistic_module, 1,
        &g.tube_bgl, &g.shadow_bgl, &g.real_bgl,
    );
    let swept = tessera_render::v2::create_swept_pipeline(
        &g.device, g.color_format, 1, &g.tube_bgl, &g.shadow_bgl, &g.editor_bgl,
        &g.shader_defects_bgl,
    );
    g.fast_pipelines = Some(FastPipelines {
        editor_bg: editor.bg,
        editor_plate: editor.plate,
        swept,
        real_bg: real.bg,
        real_plate: real.plate,
        real_swept: real.swept,
    });
}

fn ensure_fast_targets(g: &mut VizGpu, tw: u32, th: u32) {
    if g.fast_targets.as_ref().is_some_and(|t| t.size == (tw, th)) {
        return;
    }
    let (sw, sh) = fast_scaled_dims(tw, th);
    let extent = wgpu::Extent3d { width: sw, height: sh, depth_or_array_layers: 1 };
    let color = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fast-cad-color"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: g.color_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    }).create_view(&wgpu::TextureViewDescriptor::default());
    let depth = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fast-cad-depth"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: tessera_render::v2::V2_DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    }).create_view(&wgpu::TextureViewDescriptor::default());
    let blit_bg = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fast-cad-blit-bg"),
        layout: &g.blit_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&color) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&g.gtao_sampler) },
        ],
    });
    g.fast_targets = Some(FastTargets {
        size: (tw, th),
        scale_size: (sw, sh),
        color,
        depth,
        blit_bg,
    });
}

fn ensure_pt_bgs(g: &mut VizGpu) {
    let (Some(rt), Some(mesh)) = (g.realistic_targets.as_mut(), g.pt_mesh.as_ref()) else {
        return;
    };
    if rt.pt_bgs_key == Some(mesh.key) && rt.pt_bgs.is_some() {
        return;
    }
    let make = |label: &str, read_v: &wgpu::TextureView, write_v: &wgpu::TextureView| {
        g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &g.pt_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: g.pt_ubo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: g.real_ubo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: mesh.nodes_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: mesh.indices_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: mesh.verts_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(read_v) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(write_v) },
                wgpu::BindGroupEntry { binding: 7, resource: mesh.beads_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&g.pei_grain_view) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::Sampler(&g.pei_sampler) },
            ],
        })
    };
    rt.pt_bgs = Some([
        make("pt-bg-0", &rt.accum[0], &rt.accum[1]),
        make("pt-bg-1", &rt.accum[1], &rt.accum[0]),
    ]);
    rt.pt_bgs_key = Some(mesh.key);
}

/// Extract analytic `PtBead` primitives directly from a parsed `Model` without
/// allocating intermediate sweep `Instance` vectors. Shared by `ensure_pt_mesh`
/// and the off-thread `.vir` Web Worker so both produce bit-identical BVHs.
pub fn collect_model_pt_beads(
    m: &crate::model::Model,
    layer_idx: usize,
    t_frac: f32,
    printed_mask: u32,
    shift: f32,
    bed_z: f32,
) -> Vec<tessera_render::bvh::PtBead> {
    collect_model_pt_beads_range(m, 0, layer_idx, t_frac, printed_mask, shift, bed_z)
}

/// Extract analytic `PtBead` primitives for layers `layer_min..=layer_idx`.
pub fn collect_model_pt_beads_range(
    m: &crate::model::Model,
    layer_min: usize,
    layer_idx: usize,
    t_frac: f32,
    printed_mask: u32,
    shift: f32,
    bed_z: f32,
) -> Vec<tessera_render::bvh::PtBead> {
    if m.layers.is_empty() {
        return Vec::new();
    }
    let li = layer_idx.min(m.layers.len() - 1);
    let lo = layer_min.min(li);
    let est_segs: usize = m.layers[lo..=li].iter().map(|l| l.segs.len()).sum();
    let mut raw_beads = Vec::with_capacity(est_segs);
    const VERTICAL_OVERLAP: f32 = 1.02;
    let full_end = if t_frac >= 0.9999 { li + 1 } else { li };
    for layer in &m.layers[lo..full_end] {
        let z = layer.z;
        for seg in &layer.segs {
            if !seg.extrude {
                continue;
            }
            let lt = (seg.role as u32).max(1);
            if lt >= 13 || ((printed_mask >> lt) & 1) == 0 {
                continue;
            }
            let dx = seg.b[0] - seg.a[0];
            let dy = seg.b[1] - seg.a[1];
            if dx * dx + dy * dy < 1e-12 {
                continue;
            }
            let w = if seg.width_mm > 0.01 { seg.width_mm } else { 0.42 };
            let h = if seg.height_mm > 0.01 { seg.height_mm } else { 0.2 };
            let r_xy = w.max(0.05) * 0.5;
            let r_z = (h * VERTICAL_OVERLAP).max(0.02) * 0.5;
            raw_beads.push(tessera_render::bvh::PtBead::new(
                [seg.a[0], seg.a[1], z],
                [seg.b[0], seg.b[1], z],
                r_xy,
                r_z,
            ));
        }
    }
    if t_frac < 0.9999 {
        let role = HeatSpec::role();
        let suffix = suffix_instances(m, li, t_frac, &role);
        tessera_render::sweep::collect_pt_beads(&suffix, printed_mask, &mut raw_beads);
    }
    if shift > 1e-4 {
        for b in &mut raw_beads {
            let [dax, day] = tessera_render::v2::layer_shift_xy(b.a_rxy[2], bed_z, shift);
            b.a_rxy[0] += dax;
            b.a_rxy[1] += day;
            let [dbx, dby] = tessera_render::v2::layer_shift_xy(b.b_rz[2], bed_z, shift);
            b.b_rz[0] += dbx;
            b.b_rz[1] += dby;
        }
    }
    raw_beads
}

/// Upload pre-built analytic bead BVH buffers (e.g. from the off-thread `.vir`
/// Web Worker) directly into GPU storage buffers without rebuilding on the main thread.
pub fn upload_prebuilt_pt_bvh(
    g: &mut VizGpu,
    key: PtMeshKey,
    nodes_bytes: &[u8],
    beads_bytes: &[u8],
    bead_count: u32,
) -> Result<u32, &'static str> {
    let node_stride = std::mem::size_of::<tessera_render::bvh::BvhNode>();
    let bead_stride = std::mem::size_of::<tessera_render::bvh::PtBead>();
    if nodes_bytes.is_empty() || nodes_bytes.len() % node_stride != 0 {
        return Err("invalid prebuilt BVH nodes buffer size");
    }
    if bead_count > 0 && beads_bytes.len() != (bead_count as usize) * bead_stride {
        return Err("invalid prebuilt BVH beads buffer size");
    }
    let dummy_idx = [0u32; 3];
    let dummy_vert = [tessera_render::bvh::PtVertex::default(); 1];
    let dummy_bead = [tessera_render::bvh::PtBead::default(); 1];
    let has_prims = bead_count > 0;
    let nodes_buf = upload_buffer_chunked(
        &g.device, &g.queue, "pt-bvh-nodes", wgpu::BufferUsages::STORAGE, nodes_bytes,
    );
    let indices_buf = upload_buffer_chunked(
        &g.device, &g.queue, "pt-bvh-indices", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&dummy_idx),
    );
    let verts_buf = upload_buffer_chunked(
        &g.device, &g.queue, "pt-bvh-verts", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&dummy_vert),
    );
    let beads_slice = if has_prims {
        beads_bytes
    } else {
        bytemuck::cast_slice(&dummy_bead)
    };
    let beads_buf = upload_buffer_chunked(
        &g.device, &g.queue, "pt-bvh-beads", wgpu::BufferUsages::STORAGE, beads_slice,
    );
    g.pt_mesh = Some(PtMeshGpu {
        key,
        nodes_buf,
        indices_buf,
        verts_buf,
        beads_buf,
        has_tris: has_prims,
        prim_mode: 1u32,
        tri_count: bead_count,
    });
    if let Some(rt) = g.realistic_targets.as_mut() {
        rt.pt_bgs = None;
        rt.pt_bgs_key = None;
    }
    g.pt.reset();
    Ok(bead_count)
}

/// Lazily build and upload the printed-only flat-BVH mesh for Tier 2B path tracing.
/// Returns the triangle count on completion (drops all CPU `Vec`s immediately).
pub fn ensure_pt_mesh(
    g: &mut VizGpu,
    key: PtMeshKey,
    model: Option<&crate::model::Model>,
    layer_idx: usize,
    t_frac: f32,
    sides: usize,
) -> u32 {
    ensure_pt_mesh_range(g, key, model, key.1, layer_idx, t_frac, sides)
}

pub fn ensure_pt_mesh_range(
    g: &mut VizGpu,
    key: PtMeshKey,
    model: Option<&crate::model::Model>,
    layer_min: usize,
    layer_idx: usize,
    t_frac: f32,
    sides: usize,
) -> u32 {
    if let Some(m) = g.pt_mesh.as_ref().filter(|m| m.key == key) {
        return m.tri_count;
    }
    let printed_mask = key.4 & tessera_render::v2::PRINTED_ROLE_MASK;
    let use_analytic_beads = !g.defects.has_geometry();
    let dummy_idx = [0u32; 3];
    let dummy_vert = [tessera_render::bvh::PtVertex::default(); 1];
    let dummy_bead = [tessera_render::bvh::PtBead::default(); 1];

    let (nodes_buf, indices_buf, verts_buf, beads_buf, has_tris, prim_mode, tri_count) =
        if use_analytic_beads {
            let raw_beads = if let Some(m) = model.filter(|m| !m.layers.is_empty()) {
                collect_model_pt_beads_range(
                    m,
                    layer_min,
                    layer_idx,
                    t_frac,
                    printed_mask,
                    g.defects.layer_shift(),
                    g.pt.bed_z_mm,
                )
            } else {
                Vec::new()
            };
            let (nodes, beads) = tessera_render::bvh::build_bead_bvh(&raw_beads, 4);
            drop(raw_beads);
            let bead_count = beads.len() as u32;
            let has_prims = bead_count > 0;
            let nodes_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-nodes", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&nodes),
            );
            drop(nodes);
            let indices_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-indices", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&dummy_idx),
            );
            let verts_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-verts", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&dummy_vert),
            );
            let beads_bytes = if has_prims {
                bytemuck::cast_slice(&beads)
            } else {
                bytemuck::cast_slice(&dummy_bead)
            };
            let beads_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-beads", wgpu::BufferUsages::STORAGE, beads_bytes,
            );
            drop(beads);
            (nodes_buf, indices_buf, verts_buf, beads_buf, has_prims, 1u32, bead_count)
        } else {
            let mut verts = Vec::new();
            let mut raw_indices = Vec::new();
            if let Some(m) = model.filter(|m| !m.layers.is_empty()) {
                let li = layer_idx.min(m.layers.len() - 1);
                let lo = layer_min.min(li);
                let role = HeatSpec::role();
                let mut tmp = Prefix::default();
                for layer in &m.layers[lo..li] {
                    tmp.lod.clear();
                    tmp.hero.clear();
                    append_layer_instances(&mut tmp, core::slice::from_ref(layer), &role);
                    tessera_render::sweep::sweep_segments_into_pt_mesh(
                        &tmp.lod, sides, printed_mask, &mut verts, &mut raw_indices,
                    );
                    tessera_render::sweep::sweep_segments_into_pt_mesh(
                        &tmp.hero, sides, printed_mask, &mut verts, &mut raw_indices,
                    );
                }
                let suffix = suffix_instances(m, li, t_frac, &role);
                tessera_render::sweep::sweep_segments_into_pt_mesh(
                    &suffix, sides, printed_mask, &mut verts, &mut raw_indices,
                );
                let shift = g.defects.layer_shift();
                let bed_z = g.pt.bed_z_mm;
                if shift > 1e-4 {
                    for v in &mut verts {
                        let [dx, dy] = tessera_render::v2::layer_shift_xy(v.pz, bed_z, shift);
                        v.px += dx;
                        v.py += dy;
                    }
                }
                if g.defects.has_geometry() {
                    crate::defects::append_model_defects_pt_range(
                        m, lo, layer_idx, t_frac, printed_mask, bed_z, g.defects, &mut verts, &mut raw_indices,
                    );
                }
            }
            let (nodes, indices) = tessera_render::bvh::build_flat_bvh(&verts, &raw_indices, 4);
            drop(raw_indices);
            let tri_count = (indices.len() / 3) as u32;
            let has_tris = tri_count > 0;
            let nodes_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-nodes", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&nodes),
            );
            drop(nodes);
            let indices_bytes = if has_tris {
                bytemuck::cast_slice(&indices)
            } else {
                bytemuck::cast_slice(&dummy_idx)
            };
            let indices_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-indices", wgpu::BufferUsages::STORAGE, indices_bytes,
            );
            drop(indices);
            let verts_bytes = if has_tris {
                bytemuck::cast_slice(&verts)
            } else {
                bytemuck::cast_slice(&dummy_vert)
            };
            let verts_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-verts", wgpu::BufferUsages::STORAGE, verts_bytes,
            );
            drop(verts);
            let beads_buf = upload_buffer_chunked(
                &g.device, &g.queue, "pt-bvh-beads", wgpu::BufferUsages::STORAGE, bytemuck::cast_slice(&dummy_bead),
            );
            (nodes_buf, indices_buf, verts_buf, beads_buf, has_tris, 0u32, tri_count)
        };
    g.pt_mesh = Some(PtMeshGpu {
        key,
        nodes_buf,
        indices_buf,
        verts_buf,
        beads_buf,
        has_tris,
        prim_mode,
        tri_count,
    });
    if let Some(rt) = g.realistic_targets.as_mut() {
        rt.pt_bgs = None;
        rt.pt_bgs_key = None;
    }
    g.pt.reset();
    tri_count
}

/// Encode the HDR post-process + AgX Punchy + sRGB blit into `target`.
pub fn encode_realistic_post(
    g: &mut VizGpu,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    tw: u32,
    th: u32,
    panels: &[PanelDraw],
    is_pathtraced: bool,
) {
    encode_realistic_post_inner(g, encoder, target, tw, th, panels, is_pathtraced, false);
}

fn encode_realistic_post_inner(
    g: &mut VizGpu,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    tw: u32,
    th: u32,
    panels: &[PanelDraw],
    is_pathtraced: bool,
    record_ts: bool,
) {
    ensure_realistic_targets(g, tw, th);
    ensure_post_pipeline(g);
    let focus = g.pt.focus_distance_mm(g.camera.dist_mm);
    let aperture = g.pt.effective_aperture_mm(focus);
    let scaled = !is_pathtraced && g.perf_tier >= 3;
    let (sw, sh) = fast_scaled_dims(tw, th);
    let dof_flag = if is_pathtraced {
        // Reuse dof_params.w to pass completed_spp into denoise_pt_hdr so bilateral
        // smoothing tapers down as Monte Carlo samples converge (keeps 64-256 SPP crisp).
        g.pt.completed_spp as f32
    } else if scaled || !g.pt.dof_enabled || aperture <= 0.0 || g.perf_tier >= 2 {
        0.0
    } else if g.perf_tier == 1 {
        0.5
    } else {
        1.0
    };
    let pt_flag = if is_pathtraced { 1.0 } else if scaled { 2.0 } else { 0.0 };
    for (i, p) in panels.iter().enumerate() {
        let (x, y, w, h) = p.viewport;
        if w < 1.0 || h < 1.0 {
            continue;
        }
        let slot = i.min(1);
        let m = g.camera.v2_matrices(w / h.max(1.0));
        let vp_min_x = ((x - 0.5).ceil() as i32).clamp(0, tw as i32 - 1);
        let vp_min_y = ((y - 0.5).ceil() as i32).clamp(0, th as i32 - 1);
        let vp_end_x = ((x + w - 0.5).ceil() as i32).clamp(vp_min_x + 1, tw as i32);
        let vp_end_y = ((y + h - 0.5).ceil() as i32).clamp(vp_min_y + 1, th as i32);
        let dof_params = if scaled {
            scaled_panel_rect(p.viewport, tw, th, sw, sh)
        } else {
            [focus, aperture, 0.5 * m.proj[1][1].abs() * h, dof_flag]
        };
        let pu = tessera_render::v2::PostUniforms {
            vp_bounds: [vp_min_x, vp_min_y, vp_end_x - 1, vp_end_y - 1],
            dof_params,
            depth_params: [m.near, m.far, 1.0, pt_flag],
            vp_uv: [x, y, 1.0 / w.max(1.0), 1.0 / h.max(1.0)],
        };
        let mut post_bytes = [0u8; POST_UBO_BYTES];
        post_bytes.copy_from_slice(bytemuck::bytes_of(&pu));
        if g.post_ubo_bytes[slot] != Some(post_bytes) {
            g.queue.write_buffer(&g.post_ubos[slot], 0, &post_bytes);
            g.post_ubo_bytes[slot] = Some(post_bytes);
        }
    }
    let Some(rt) = g.realistic_targets.as_ref() else {
        return;
    };
    let Some(post_pipeline) = g.post_pipeline.as_ref() else {
        return;
    };
    let qs = record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten();
    let read_idx = g.pt.read_idx.min(1);
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("layer-viz-realistic-post"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.01, g: 0.01, b: 0.014, a: 1.0 }),
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: rp_ts(qs, TS_POST),
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(post_pipeline);
    for (i, p) in panels.iter().enumerate() {
        let (x, y, w, h) = p.viewport;
        if w < 1.0 || h < 1.0 {
            continue;
        }
        pass.set_viewport(x, y, w, h, 0.0, 1.0);
        pass.set_bind_group(0, &rt.post_bgs[read_idx][i.min(1)], &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Dispatch one progressive path-tracer tile (or the entire viewport when
/// `tile_size == 0`) for the current `g.pt.completed_spp` sample. Returns
/// `true` when this dispatch completed a full sample sweep and flipped `read_idx`.
pub fn encode_pt_step(
    g: &mut VizGpu,
    encoder: &mut wgpu::CommandEncoder,
    tw: u32,
    th: u32,
    tile_size: u32,
    shadow_half_extent: f32,
) -> bool {
    let (tw, th) = (tw.max(1), th.max(1));
    if g.pt.completed_spp >= g.pt.max_spp {
        return false;
    }
    if g.pt.tile_idx == 0 {
        sync_realistic_ubo(g, shadow_half_extent);
    }
    ensure_realistic_targets(g, tw, th);
    ensure_pt_bgs(g);
    ensure_pt_pipelines(g);
    let has_tris = g.pt_mesh.as_ref().is_some_and(|m| m.has_tris);
    let prim_mode = g.pt_mesh.as_ref().map_or(0u32, |m| m.prim_mode);
    let ts = if tile_size == 0 { tw.max(th) } else { tile_size.max(8) };
    let nx = tw.div_ceil(ts);
    let ny = th.div_ceil(ts);
    let total_tiles = (nx * ny).max(1);
    let ti = g.pt.tile_idx % total_tiles;
    let tx = (ti % nx) * ts;
    let ty = (ti / nx) * ts;
    let tx_end = (tx + ts).min(tw);
    let ty_end = (ty + ts).min(th);

    let m = g.camera.v2_matrices(tw as f32 / th as f32);
    let eye = g.camera.eye();
    let (right, up) = g.camera.basis_right_up();
    let is_ortho = g.camera.is_ortho();
    // Exact vertical world-space radians per pixel (`2 * tan(fov_y / 2) / th`)
    // so `pathtrace_v2.wgsl` mirrors `724f97d`'s Nyquist bead-normal AA filter.
    let px_tan = if is_ortho {
        (2.0 * g.camera.half_height_mm()) / ((th as f32) * g.camera.dist_mm.max(1.0))
    } else {
        (2.0 / m.proj[1][1].abs().max(1e-4)) / (th as f32)
    };
    let pu = tessera_render::v2::PtUniforms {
        inv_view_proj: m.inv_view_proj,
        cam_pos_aperture: {
            let f = g.pt.focus_distance_mm(g.camera.dist_mm);
            let ap = if is_ortho { 0.0 } else { g.pt.effective_aperture_mm(f) };
            [eye[0], eye[1], eye[2], ap]
        },
        cam_right_focus: [right[0], right[1], right[2], g.pt.focus_distance_mm(g.camera.dist_mm)],
        cam_up_pad: [up[0], up[1], up[2], px_tan],
        dims_sample: [tw, th, g.pt.completed_spp, g.pt.max_bounces],
        tile_rect: [tx, ty, tx_end, ty_end],
        flags: [u32::from(has_tris), prim_mode, u32::from(is_ortho), 0],
    };
    g.queue.write_buffer(&g.pt_ubo, 0, bytemuck::bytes_of(&pu));
    let read_idx = g.pt.read_idx.min(1);
    let record_ts = g.gpu_timer.as_ref().is_some_and(GpuPassTimer::can_record);
    let qs = record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten();
    let Some(pt_bg) = g
        .realistic_targets
        .as_ref()
        .and_then(|rt| rt.pt_bgs.as_ref())
        .map(|bgs| &bgs[read_idx])
    else {
        return false;
    };
    {
        let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("layer-viz-pathtrace"),
            timestamp_writes: cp_ts(qs, 0),
        });
        let Some(pt) = g.pt_pipelines.as_ref() else {
            return false;
        };
        let active_pt_pipe = if prim_mode == 1 { &pt.beads } else { &pt.tris };
        cp.set_pipeline(active_pt_pipe);
        cp.set_bind_group(0, pt_bg, &[]);
        cp.dispatch_workgroups((tx_end - tx).div_ceil(8), (ty_end - ty).div_ceil(8), 1);
    }
    g.last_pass_mask = crate::pacing::PASS_PT;
    g.last_shadow_rebuilt = false;
    if record_ts {
        if let Some(t) = g.gpu_timer.as_mut() {
            t.resolve(encoder, crate::pacing::PASS_PT, true);
        }
    }
    g.pt.tile_idx += 1;
    if g.pt.tile_idx >= total_tiles {
        g.pt.tile_idx = 0;
        g.pt.read_idx = 1 - read_idx;
        g.pt.completed_spp += 1;
        true
    } else {
        false
    }
}

pub fn encode_v2_frame(
    g: &mut VizGpu,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    target_size: (u32, u32),
    depth: Option<&wgpu::TextureView>,
    aa: Option<(&wgpu::TextureView, &wgpu::TextureView)>,
    panels: &[PanelDraw],
    panel_bufs: &[Option<wgpu::Buffer>],
    swept_bufs: &[Vec<SweptDraw>],
    shadow_specs: &[PanelShadowSpec],
    globals_bgs: &[wgpu::BindGroup],
    clear: Option<[f32; 3]>,
) {
    debug_assert!(panels.len() <= 2, "encode_v2_frame supports at most 2 panels");
    let (tw, th) = (target_size.0.max(1), target_size.1.max(1));
    let (color_view, resolve_target, depth_view) = match aa {
        Some((c, d)) => (c, Some(target), d),
        None => {
            let Some(d) = depth else {
                return;
            };
            (target, None, d)
        }
    };
    let realistic_on = panels.iter().any(|p| {
        p.viewport.2 >= 1.0
            && p.viewport.3 >= 1.0
            && (p.render_flags & Panel::RENDER_REALISTIC) != 0
            && (p.render_flags & Panel::RENDER_LINES) == 0
    });
    let editor_on = !realistic_on;
    let editor_u = tessera_render::v2::EditorParams::new(editor_on);
    let mut editor_bytes = [0u8; EDITOR_UBO_BYTES];
    editor_bytes.copy_from_slice(bytemuck::bytes_of(&editor_u));
    if g.editor_ubo_bytes != Some(editor_bytes) {
        g.queue.write_buffer(&g.editor_ubo, 0, &editor_bytes);
        g.editor_ubo_bytes = Some(editor_bytes);
    }
    let default_clear = if editor_on {
        tessera_render::v2::V2_EDITOR_CLEAR_RGB
    } else {
        tessera_render::v2::V2_CLEAR_RGB
    };
    let clear_rgb = resolve_clear(clear, default_clear);
    let last_active = panels
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, p)| (p.viewport.2 >= 1.0 && p.viewport.3 >= 1.0).then_some(i));
    g.last_pass_mask = 0;
    g.last_shadow_rebuilt = false;
    let Some(last_active) = last_active else {
        let _ = begin_v2_color_pass(
            encoder,
            color_view,
            depth_view,
            resolve_target,
            Some(clear_rgb),
            true,
            None,
            "layer-viz-v2-clear",
        );
        return;
    };
    let active_count = panels
        .iter()
        .filter(|p| p.viewport.2 >= 1.0 && p.viewport.3 >= 1.0)
        .count();
    let record_ts = active_count == 1 && g.gpu_timer.as_ref().is_some_and(GpuPassTimer::can_record);
    let tier = g.perf_tier.min(3);
    let has_swept_geometry = panels.iter().enumerate().any(|(i, p)| {
        p.viewport.2 >= 1.0
            && p.viewport.3 >= 1.0
            && p.instance_count > 0
            && (p.render_flags & Panel::RENDER_LINES) == 0
            && swept_bufs.get(i).is_some_and(|d| !d.is_empty())
    });
    let run_gtao = tier < 2 && has_swept_geometry;
    // Lazy-pipeline triggers: one predicate per pipeline, reused at the draw
    // site so the ensure/create condition cannot drift from the draw check.
    let lines_on = panels.iter().any(|p| (p.render_flags & Panel::RENDER_LINES) != 0);
    let stringing_on = g.stringing_count > 0
        && (g.shader_defects.flags[0] & tessera_render::defects::defect_flags::STRINGING) != 0;
    if !realistic_on && lines_on {
        ensure_line_pipeline(g);
    }
    if !realistic_on && stringing_on {
        ensure_stringing_pipeline(g);
    }

    if realistic_on {
        ensure_realistic_pipelines(g);
        let he0 = shadow_specs
            .first()
            .map(|s| s.half_extent)
            .unwrap_or(tessera_render::v2::SHADOW_DEFAULT_BOUNDS.1);
        sync_realistic_ubo(g, he0);
        if active_count == 1 && g.pt.completed_spp > 0 && g.realistic_targets.is_some() {
            encode_realistic_post_inner(g, encoder, target, tw, th, panels, true, record_ts);
            g.last_pass_mask = crate::pacing::PASS_POST;
            if record_ts {
                if let Some(t) = g.gpu_timer.as_mut() {
                    t.resolve(encoder, crate::pacing::PASS_POST, false);
                }
            }
            return;
        }
        // Tier 2A interactive HDR raster: 1x G-Buffer + dual-scale GTAO (tiers 0-1),
        // key-aligned shadow map, HDR pass (studio bg + Voronoi PEI + single-color
        // crimson PLA; full-res 1x-MSAA on tier 2, 0.68x 1x-MSAA on tier 3), then
        // Bokeh DoF + AgX + sRGB blit.
        let mut pass_mask = 0u8;
        if run_gtao
            && encode_editor_gtao(g, encoder, tw, th, panels, swept_bufs, shadow_specs, globals_bgs, record_ts)
        {
            pass_mask |= crate::pacing::PASS_GBUF | crate::pacing::PASS_GTAO;
        }
        ensure_realistic_targets(g, tw, th);
        let scaled = tier >= 3;
        let use_1x = tier >= 2;
        if use_1x {
            ensure_fast_pipelines(g);
        }
        let (sw, sh) = fast_scaled_dims(tw, th);
        let mut cleared = false;
        for (i, p) in panels.iter().enumerate() {
            let (x, y, w, h) = p.viewport;
            if w < 1.0 || h < 1.0 {
                continue;
            }
            let ubo_slot = i.min(1);
            let draws = swept_bufs.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let spec = shadow_specs
                .get(i)
                .copied()
                .unwrap_or_else(|| PanelShadowSpec::from_model_dir(
                    i as u8, None, 0, 0, 0, tessera_render::v2::REALISTIC_KEY_LIGHT_DIR,
                ));
            if prepare_panel_shadow(g, encoder, ubo_slot, p, &spec, draws, true, record_ts) {
                g.last_shadow_rebuilt = true;
                pass_mask |= crate::pacing::PASS_SHADOW;
            }
            let (Some(et), Some(rt)) = (g.editor_targets.as_ref(), g.realistic_targets.as_ref()) else {
                continue;
            };
            let qs = record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten();
            let real_bg = if run_gtao { &et.real_bg } else { &g.real_dummy_bg };
            let is_last = i == last_active;
            let (hdr_v, hdr_res, hdr_d) = if use_1x {
                (&rt.hdr_color, None, &et.depth_1x)
            } else {
                let (v, r) = match rt.hdr_msaa.as_ref() {
                    Some(m) => (m, if is_last { Some(&rt.hdr_color) } else { None }),
                    None => (&rt.hdr_color, None),
                };
                (v, r, rt.hdr_depth.as_ref().unwrap_or(depth_view))
            };
            let is_first = !cleared;
            cleared = true;
            let mut pass = begin_v2_color_pass(
                encoder,
                hdr_v,
                hdr_d,
                hdr_res,
                if is_first {
                    Some(wgpu::Color { r: 0.015, g: 0.017, b: 0.022, a: 1.0 })
                } else {
                    None
                },
                is_last,
                rp_ts(qs, TS_MAIN),
                "layer-viz-realistic-hdr",
            );
            let (bg_pipe, plate_pipe, swept_pipe) = if let (true, Some(fp)) = (scaled, g.fast_pipelines.as_ref()) {
                let sr = scaled_panel_rect(p.viewport, tw, th, sw, sh);
                pass.set_viewport(sr[0], sr[1], sr[2] - sr[0], sr[3] - sr[1], 0.0, 1.0);
                pass.set_scissor_rect(sr[0] as u32, sr[1] as u32, (sr[2] - sr[0]) as u32, (sr[3] - sr[1]) as u32);
                (&fp.real_bg, &fp.real_plate, &fp.real_swept)
            } else if let (true, Some(fp)) = (use_1x, g.fast_pipelines.as_ref()) {
                pass.set_viewport(x, y, w, h, 0.0, 1.0);
                (&fp.real_bg, &fp.real_plate, &fp.real_swept)
            } else {
                pass.set_viewport(x, y, w, h, 0.0, 1.0);
                let Some(rp) = g.realistic_pipelines.as_ref() else {
                    return;
                };
                (&rp.bg, &rp.plate, &rp.swept)
            };
            // Front-to-back (Reversed-Z): opaque beads -> PEI plate -> backdrop (Equal 0.0)
            // so Early-Z skips expensive Voronoi/LTC/PCSS on every print-occluded pixel.
            pass.set_bind_group(0, &globals_bgs[i], &[]);
            pass.set_bind_group(1, &g.shadow_bgs[ubo_slot], &[]);
            pass.set_bind_group(2, real_bg, &[]);
            if p.instance_count > 0 && !draws.is_empty() {
                pass.set_pipeline(swept_pipe);
                draw_swept_list(&mut pass, draws);
            }
            pass.set_pipeline(plate_pipe);
            pass.set_vertex_buffer(0, g.plate_vb.slice(..));
            pass.set_index_buffer(g.plate_ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..g.plate_count, 0, 0..1);
            pass.set_pipeline(bg_pipe);
            pass.draw(0..3, 0..1);
        }
        pass_mask |= crate::pacing::PASS_MAIN | crate::pacing::PASS_POST;
        encode_realistic_post_inner(g, encoder, target, tw, th, panels, false, record_ts);
        g.last_pass_mask = pass_mask;
        if record_ts {
            if let Some(t) = g.gpu_timer.as_mut() {
                t.resolve(encoder, pass_mask, false);
            }
        }
        return;
    }

    let mut pass_mask = 0u8;
    if editor_on {
        let he0 = shadow_specs
            .first()
            .map(|s| s.half_extent)
            .unwrap_or(tessera_render::v2::SHADOW_DEFAULT_BOUNDS.1);
        sync_realistic_ubo(g, he0);
        if run_gtao
            && encode_editor_gtao(g, encoder, tw, th, panels, swept_bufs, shadow_specs, globals_bgs, record_ts)
        {
            pass_mask |= crate::pacing::PASS_GBUF | crate::pacing::PASS_GTAO;
        }
        let all_swept = panels.iter().enumerate().all(|(i, p)| {
            p.viewport.2 < 1.0
                || p.viewport.3 < 1.0
                || ((p.render_flags & Panel::RENDER_LINES) == 0
                    && (p.instance_count == 0 || swept_bufs.get(i).is_some_and(|d| !d.is_empty())))
        });
        if tier >= 3 && all_swept {
            // Dynamic Tier 3 CAD: render at 0.68x (1x MSAA, no GTAO) and bilinearly
            // upscale straight into `target` with zero `surface.configure()`.
            ensure_fast_pipelines(g);
            ensure_fast_targets(g, tw, th);
            let Some((sw, sh)) = g.fast_targets.as_ref().map(|ft| ft.scale_size) else {
                return;
            };
            let mut cleared = false;
            for (i, p) in panels.iter().enumerate() {
                if p.viewport.2 < 1.0 || p.viewport.3 < 1.0 {
                    continue;
                }
                let ubo_slot = i.min(1);
                let draws = swept_bufs.get(i).map(Vec::as_slice).unwrap_or(&[]);
                let spec = shadow_specs
                    .get(i)
                    .copied()
                    .unwrap_or_else(|| PanelShadowSpec::from_model_dir(
                        i as u8, None, 0, 0, 0, tessera_render::v2::REALISTIC_KEY_LIGHT_DIR,
                    ));
                if prepare_panel_shadow(g, encoder, ubo_slot, p, &spec, draws, false, record_ts) {
                    g.last_shadow_rebuilt = true;
                    pass_mask |= crate::pacing::PASS_SHADOW;
                }
                let (Some(fp), Some(ft)) = (g.fast_pipelines.as_ref(), g.fast_targets.as_ref()) else {
                    continue;
                };
                let qs = record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten();
                let is_first = !cleared;
                cleared = true;
                let mut pass = begin_v2_color_pass(
                    encoder,
                    &ft.color,
                    &ft.depth,
                    None,
                    if is_first { Some(clear_rgb) } else { None },
                    i == last_active,
                    rp_ts(qs, TS_MAIN),
                    "layer-viz-v2-fast",
                );
                let sr = scaled_panel_rect(p.viewport, tw, th, sw, sh);
                pass.set_viewport(sr[0], sr[1], sr[2] - sr[0], sr[3] - sr[1], 0.0, 1.0);
                pass.set_scissor_rect(sr[0] as u32, sr[1] as u32, (sr[2] - sr[0]) as u32, (sr[3] - sr[1]) as u32);
                pass.set_bind_group(0, &globals_bgs[i], &[]);
                pass.set_bind_group(1, &g.shadow_bgs[ubo_slot], &[]);
                let draws = swept_bufs.get(i).map(Vec::as_slice).unwrap_or(&[]);
                if p.instance_count > 0 && !draws.is_empty() {
                    pass.set_pipeline(&fp.swept);
                    pass.set_bind_group(2, &g.editor_dummy_bg, &[]);
                    pass.set_bind_group(3, &g.shader_defects_bg, &[]);
                    draw_swept_list(&mut pass, draws);
                }
                pass.set_pipeline(&fp.editor_plate);
                pass.set_bind_group(2, &g.real_dummy_bg, &[]);
                pass.set_vertex_buffer(0, g.plate_vb.slice(..));
                pass.set_index_buffer(g.plate_ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..g.plate_count, 0, 0..1);
                if clear.is_none() {
                    pass.set_pipeline(&fp.editor_bg);
                    pass.draw(0..3, 0..1);
                }
            }
            let Some(ft) = g.fast_targets.as_ref() else {
                return;
            };
            let mut bpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("layer-viz-v2-blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_rgb),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            bpass.set_pipeline(&g.blit_pipeline);
            bpass.set_bind_group(0, &ft.blit_bg, &[]);
            bpass.draw(0..3, 0..1);
            drop(bpass);
            pass_mask |= crate::pacing::PASS_MAIN;
            g.last_pass_mask = pass_mask;
            if record_ts {
                if let Some(t) = g.gpu_timer.as_mut() {
                    t.resolve(encoder, pass_mask, false);
                }
            }
            return;
        }
    }

    let mut cleared = false;
    for (i, p) in panels.iter().enumerate() {
        let (x, y, w, h) = p.viewport;
        if w < 1.0 || h < 1.0 {
            continue;
        }
        let ubo_slot = i.min(1);
        let draws = swept_bufs.get(i).map(Vec::as_slice).unwrap_or(&[]);
        {
            let spec = shadow_specs
                .get(i)
                .copied()
                .unwrap_or_else(|| {
                    if editor_on {
                        PanelShadowSpec::from_model_dir(
                            i as u8, None, 0, 0, 0, tessera_render::v2::REALISTIC_KEY_LIGHT_DIR,
                        )
                    } else {
                        PanelShadowSpec::from_model(i as u8, None, 0, 0, 0)
                    }
                });
            if prepare_panel_shadow(g, encoder, ubo_slot, p, &spec, draws, false, record_ts) {
                g.last_shadow_rebuilt = true;
                pass_mask |= crate::pacing::PASS_SHADOW;
            }
        }
        let editor_bg = if editor_on && run_gtao {
            g.editor_targets.as_ref().map_or(&g.editor_dummy_bg, |et| &et.editor_recv_bg)
        } else {
            &g.editor_dummy_bg
        };

        let is_first = !cleared;
        cleared = true;
        let is_last = i == last_active;
        let mut pass = begin_v2_color_pass(
            encoder,
            color_view,
            depth_view,
            if is_last { resolve_target } else { None },
            if is_first { Some(clear_rgb) } else { None },
            is_last,
            rp_ts(record_ts.then(|| g.gpu_timer.as_ref().map(|t| &t.query_set)).flatten(), TS_MAIN),
            "layer-viz-v2",
        );
        pass.set_viewport(x, y, w, h, 0.0, 1.0);
        // CLAIM-1154 Volumetric card: LINES bit draws 1px role-color centerlines;
        // otherwise prefer pre-swept hulls, falling back to instanced octagons.
        if p.instance_count > 0 {
            let inst_buf = panel_bufs.get(i).and_then(Option::as_ref);
            if (p.render_flags & Panel::RENDER_LINES) != 0 {
                if let (Some(pb), Some(lp)) = (inst_buf, g.line_pipeline.as_ref()) {
                    pass.set_pipeline(lp);
                    pass.set_bind_group(0, &globals_bgs[i], &[]);
                    pass.set_vertex_buffer(0, pb.slice(..));
                    pass.draw(0..2, 0..p.instance_count);
                }
            } else if !draws.is_empty() {
                pass.set_pipeline(&g.swept_pipeline);
                pass.set_bind_group(0, &globals_bgs[i], &[]);
                pass.set_bind_group(1, &g.shadow_bgs[ubo_slot], &[]);
                pass.set_bind_group(2, editor_bg, &[]);
                pass.set_bind_group(3, &g.shader_defects_bg, &[]);
                draw_swept_list(&mut pass, draws);
                if stringing_on {
                    if let (Some(svb), Some(sp)) = (&g.stringing_vb, g.stringing_pipeline.as_ref()) {
                        pass.set_pipeline(sp);
                        pass.set_bind_group(0, &globals_bgs[i], &[]);
                        pass.set_vertex_buffer(0, g.stringing_mesh_vb.slice(..));
                        pass.set_vertex_buffer(1, svb.slice(..));
                        pass.set_index_buffer(g.stringing_mesh_ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..g.stringing_index_count, 0, 0..g.stringing_count);
                    }
                }
            }
        }
        if editor_on {
            // Front-to-back: draw shared Voronoi PEI plate and backdrop (Equal 0.0)
            // after beads so Early-Z rejects pixels covered by the print.
            let real_bg = if run_gtao {
                g.editor_targets.as_ref().map_or(&g.real_dummy_bg, |et| &et.real_bg)
            } else {
                &g.real_dummy_bg
            };
            pass.set_pipeline(&g.editor_plate_pipeline);
            pass.set_bind_group(0, &globals_bgs[i], &[]);
            pass.set_bind_group(1, &g.shadow_bgs[ubo_slot], &[]);
            pass.set_bind_group(2, real_bg, &[]);
            pass.set_vertex_buffer(0, g.plate_vb.slice(..));
            pass.set_index_buffer(g.plate_ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..g.plate_count, 0, 0..1);
            if clear.is_none() {
                pass.set_pipeline(&g.editor_bg_pipeline);
                pass.draw(0..3, 0..1);
            }
        }
    }
    pass_mask |= crate::pacing::PASS_MAIN;
    g.last_pass_mask = pass_mask;
    if record_ts {
        if let Some(t) = g.gpu_timer.as_mut() {
            t.resolve(encoder, pass_mask, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Layer, Model, Seg};

    /// Pin the lazy-startup contract: heavy pipelines (Realistic HDR, path
    /// tracer, post, line preview, stringing) are built by their `ensure_*`
    /// helpers on first use, never in `init_with_hdr_samples`. Re-adding an
    /// eager call there restores ~1.35 s of debug/naga startup cost.
    #[test]
    fn startup_init_keeps_heavy_pipelines_lazy() {
        let src = include_str!("viz.rs");
        let start = src.find("pub fn init_with_hdr_samples").expect("init fn");
        let end = start + src[start..].find("impl VizGpu").expect("impl VizGpu");
        let init = &src[start..end];
        for needle in [
            "RealisticPipelines::new",
            "PathtracePipelines::new",
            "create_pathtrace_shader_module",
            "create_line_pipeline",
            "create_stringing_pipeline",
            "create_post_pipeline",
        ] {
            assert!(
                !init.contains(needle),
                "init_with_hdr_samples must stay lazy: found {needle}"
            );
        }
        assert!(init.contains("EditorPipelines::new"), "editor display pipes stay eager");
    }

    #[test]
    fn fast_tier_scaling_and_rect_bounds() {
        assert_eq!(fast_scaled_dims(720, 636), (490, 432));
        assert_eq!(fast_scaled_dims(720, 1600), (490, 1088));
        assert_eq!(fast_scaled_dims(1, 1), (1, 1));
        assert_eq!(fast_scaled_dims(32, 20), (32, 20));
        let (sw, sh) = fast_scaled_dims(800, 600);
        let full = scaled_panel_rect((0.0, 0.0, 800.0, 600.0), 800, 600, sw, sh);
        assert_eq!(full, [0.0, 0.0, sw as f32, sh as f32]);
        let left = scaled_panel_rect((0.0, 0.0, 400.0, 600.0), 800, 600, sw, sh);
        let right = scaled_panel_rect((400.0, 0.0, 400.0, 600.0), 800, 600, sw, sh);
        assert!(left[0] == 0.0 && left[2] <= right[0] && right[2] == sw as f32);
        assert!(left[3] == sh as f32 && right[3] == sh as f32);
    }

    #[test]
    fn bead_instance_preserves_width_and_height() {
        let mut s = hot_seg();
        s.width_mm = 0.74;
        s.height_mm = 0.228;
        let layer = Layer {
            z: 1.14,
            segs: vec![s],
            t0: 0.0,
        };
        let mut prefix = Prefix::default();
        append_layer_instances(&mut prefix, &[layer], &HeatSpec::role());
        let inst = prefix
            .hero
            .first()
            .or_else(|| prefix.lod.first())
            .expect("expected 1 extruded instance");
        assert!(
            (inst.extrusion_width - 0.74).abs() < 1e-5,
            "expected preserved swell width 0.74mm, got {}",
            inst.extrusion_width
        );
        assert!(
            (inst.layer_height - 0.228).abs() < 1e-5,
            "expected preserved layer height 0.228mm, got {}",
            inst.layer_height
        );
    }

    /// Minimal extruding seg for heat-bake tests (10 mm @ 1 s = 10 mm/s).
    fn hot_seg() -> Seg {
        Seg {
            a: [0.0, 0.0],
            b: [10.0, 0.0],
            extrude: true,
            dur: 1.0,
            _line_reserved: 0,
            role: 1,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.5,
            pressure_mpa: 9.0,
            width_mm: 0.42,
            height_mm: 0.2,
        }
    }

    #[test]
    fn heat_wire_clamps_inputs() {
        assert_eq!(HeatSpec::wire(99, f32::NAN, f32::INFINITY).mode, 0);
        let w = HeatSpec::wire(2, 25.0, 215.0);
        assert_eq!((w.mode, w.amb_c, w.noz_c), (2, 25.0, 215.0));
        assert_eq!(HeatSpec::wire(1, f32::NAN, 215.0).amb_c, 25.0);
    }

    #[test]
    fn heat_role_mode_bakes_zeros() {
        assert_eq!(heat_albedo(&HeatSpec::role(), &hot_seg(), 0.2), [0.0; 3]);
    }

    #[test]
    fn heat_velocity_matches_legacy_hue() {
        // Legacy `getSpeedColor`: hue 0.65*(1-t), s 0.95, l 0.5; 10 mm/s is
        // near-still so the baked color must be blue-dominant like t=0.
        let c = heat_albedo(&HeatSpec::wire(1, 25.0, 215.0), &hot_seg(), 0.2);
        assert!(c[2] > c[0], "slow bead should read blue, got {c:?}");
        assert!(c.iter().all(|v| v.is_finite() && *v >= 0.0));
    }

    #[test]
    fn heat_thermal_spans_ambient_to_nozzle() {
        // temp == noz normalizes to t=1 (yellow end); temp == amb to t=0.
        let mut hi = hot_seg();
        hi.temp_c = 215.0;
        let mut lo = hot_seg();
        lo.temp_c = 25.0;
        let spec = HeatSpec::wire(2, 25.0, 215.0);
        let ch = heat_albedo(&spec, &hi, 0.2);
        let cl = heat_albedo(&spec, &lo, 0.2);
        assert!(ch[0] > 0.5 && cl[2] > cl[0], "hot={ch:?} cold={cl:?}");
    }

    #[test]
    fn heat_healing_and_pressure_ramps_monotone() {
        let spec_h = HeatSpec::wire(6, 25.0, 215.0);
        let spec_p = HeatSpec::wire(7, 25.0, 215.0);
        let at = |dh: f32, p: f32| {
            let mut s = hot_seg();
            s.heal_dh = dh;
            s.pressure_mpa = p;
            (heat_albedo(&spec_h, &s, 0.2), heat_albedo(&spec_p, &s, 0.2))
        };
        let (h0, p0) = at(0.0, 0.0);
        let (h1, p1) = at(1.0, 18.0);
        // Cold seam reads red, full weld reads green-dominant.
        assert!(h0[0] > h0[1] && h1[1] > h1[0], "heal {h0:?} -> {h1:?}");
        // Zero pressure reads blue, max reads magenta/red.
        assert!(p0[2] > p0[0] && p1[0] >= p1[2], "press {p0:?} -> {p1:?}");
    }

    #[test]
    fn heat_travels_read_ambient_and_zero() {
        let mut s = hot_seg();
        s.extrude = false;
        let spec = HeatSpec::wire(6, 25.0, 215.0);
        let c = heat_albedo(&spec, &s, 0.2);
        // Travel healing is forced to 0 like the legacy viewer.
        assert!(c[0] > c[1], "travel heal must read cold-seam red, got {c:?}");
    }

    #[test]
    fn bead_physics_is_finite_and_bounded() {
        for (sp, fan, dur, z) in [(0.0, 0.0, 0.0, 0.0), (10.0, 0.0, 1.0, 0.2), (300.0, 1.0, 0.05, 50.0)] {
            let (t, dh, p) = bead_physics(sp, 0.42, 0.2, dur, fan, 215.0, z);
            assert!(t.is_finite() && dh.is_finite() && p.is_finite(), "sp={sp} fan={fan}");
            assert!((0.0..=1.0).contains(&dh), "heal {dh}");
            assert!(p >= 0.0, "pressure {p}");
        }
    }

    fn def_cam() -> crate::camera::OrbitCamera {
        crate::camera::OrbitCamera::default()
    }

    #[test]
    fn panel_bake_follows_heat_mode() {
        // End-to-end CPU bake: role mode leaves every instance at zero heat
        // (shader takes the role-palette path); velocity mode bakes nonzero
        // heat into toolpath instances and stamps color_mode on the panel
        // (which `make_globals` mirrors into the shader uniform).
        let m = make_model();
        let vp = (0.0, 0.0, 800.0, 600.0);
        let role = panel_for(&m, 0, 0.5, vp, [1.0; 3], 0.0, &def_cam(), &HeatSpec::role());
        assert_eq!(role.color_mode, 0);
        assert!(
            role.instances.iter().all(|i| i.heat_rgb == [0.0; 3]),
            "role mode must bake zero heat"
        );
        let heat = HeatSpec::wire(1, 25.0, 215.0);
        let vel = panel_for(&m, 0, 0.5, vp, [1.0; 3], 0.0, &def_cam(), &heat);
        assert_eq!(vel.color_mode, 1);
        assert!(
            vel.instances
                .iter()
                .filter(|i| i.line_type <= 12)
                .any(|i| i.heat_rgb != [0.0; 3]),
            "velocity mode must bake nonzero heat into toolpath instances"
        );
        let g = make_globals(&vel);
        assert_eq!(g.color_mode[0], 1);
    }

    #[test]
    fn display_state_packs_into_color_mode_yz() {
        // CLAIM-1154: defaults are full-visibility + smooth/droop; the mask
        // and flags ride color_mode[.y/.z] with the 352-byte layout intact.
        let mut p = Panel {
            instances: vec![],
            lod_count: 0,
            view_proj: [[0.0; 4]; 4],
            camera_pos: [0.0; 3],
            role_color: [[0.0; 4]; 15],
            color_mode: 3,
            feature_mask: Panel::FEATURE_MASK_ALL,
            render_flags: Panel::RENDER_FLAGS_DEFAULT,
            bg: [0.0; 4],
            viewport: (0., 0., 800., 600.),
        };
        let g = make_globals(&p);
        assert_eq!(g.color_mode, [3, Panel::FEATURE_MASK_ALL, Panel::RENDER_FLAGS_DEFAULT, 0]);
        assert_eq!(std::mem::size_of::<tessera_render::Globals>(), 352);
        p.feature_mask &= !Panel::feature_bit(4); // hide infill
        p.render_flags |= Panel::RENDER_WAVE;
        let g2 = make_globals(&p);
        assert!(!line_visible(g2.color_mode[1], 4));
        assert!(line_visible(g2.color_mode[1], 1));
        assert_eq!(g2.color_mode[2] & Panel::RENDER_WAVE, Panel::RENDER_WAVE);
    }

    #[test]
    fn line_visible_bits_roles_and_chrome() {
        // CLAIM-1154: every checkbox bit does what its label says; reticle
        // (14) + debug chrome (15..=20) have no checkbox and always draw.
        let all = Panel::FEATURE_MASK_ALL;
        for lt in 0..=12u32 {
            assert!(line_visible(all, lt), "role {lt} visible by default");
        }
        assert!(line_visible(all, 13) && line_visible(all, 21)); // nozzle set
        assert!(line_visible(all, 14)); // reticle chrome
        for lt in 15..=20u32 {
            assert!(line_visible(all, lt), "debug {lt} always draws");
        }
        let no_travel = all & !Panel::feature_bit(0);
        assert!(!line_visible(no_travel, 0));
        assert!(line_visible(no_travel, 1));
        let nozzle_off = all & !(Panel::feature_bit(13) | Panel::feature_bit(21));
        assert!(!line_visible(nozzle_off, 13) && !line_visible(nozzle_off, 21));
        assert!(line_visible(nozzle_off, 14)); // reticle survives nozzle-off
        assert!(line_visible(all, 22)); // future chrome draws
        assert!(line_visible(all, 99));
    }

    #[test]
    fn droop_sag_pins_half_layer_midspan() {
        // CLAIM-1154: sag(t) = lh/2 * sin(pi*t) — zero at anchors, half a
        // layer at mid-span, linear in layer height. 1e-5 pins the WGSL port.
        let lh = 0.2f32;
        assert!((droop_sag(0.0, lh)).abs() < 1e-6);
        assert!((droop_sag(1.0, lh)).abs() < 1e-6);
        assert!((droop_sag(0.5, lh) - 0.1).abs() < 1e-5);
        assert!((droop_sag(0.5, 0.3) - 0.15).abs() < 1e-5);
        assert!((droop_sag(0.25, lh) - 0.1 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    }

    #[test]
    fn wave_offset_pins_amplitude_and_wavelength() {
        // CLAIM-1154: 0.3 mm * sin(2*pi*s/4) — zeroes every 2 mm, peaks 0.3.
        assert!((wave_offset(0.0)).abs() < 1e-6);
        assert!((wave_offset(2.0)).abs() < 1e-5);
        assert!((wave_offset(4.0)).abs() < 1e-5);
        assert!((wave_offset(1.0) - 0.3).abs() < 1e-5);
        assert!((wave_offset(3.0) + 0.3).abs() < 1e-5);
    }

    #[test]
    fn draw_spec_carries_render_flags_for_line_routing() {
        // CLAIM-1154: encode_v2_frame routes on PanelDraw.render_flags, so
        // draw_spec must carry them — otherwise the Volumetric toggle could
        // never reach the LineList branch.
        let mut p = Panel {
            instances: vec![],
            lod_count: 0,
            view_proj: [[0.0; 4]; 4],
            camera_pos: [0.0; 3],
            role_color: [[0.0; 4]; 15],
            color_mode: 0,
            feature_mask: Panel::FEATURE_MASK_ALL,
            render_flags: Panel::RENDER_FLAGS_DEFAULT | Panel::RENDER_LINES,
            bg: [0.0; 4],
            viewport: (0.0, 0.0, 8.0, 8.0),
        };
        let d = p.draw_spec();
        assert_eq!(d.render_flags & Panel::RENDER_LINES, Panel::RENDER_LINES);
        p.render_flags = Panel::RENDER_FLAGS_DEFAULT;
        assert_eq!(p.draw_spec().render_flags & Panel::RENDER_LINES, 0);
    }

    #[test]
    fn hud_density_tag_names_msaa_level() {
        assert_eq!(msaa_tag(4), "msaa=4x");
        assert_eq!(msaa_tag(2), "msaa=2x");
        assert_eq!(msaa_tag(1), "msaa=1x");
    }

    #[test]
    fn sample_policy_prefers_widest_supported_msaa() {
        // CLAIM-1124 + WebGPU spec: only 4x and 1x are legal (sample_count=2
        // is forbidden in WebGPU); resolve support is mandatory.
        assert_eq!(resolve_samples(true, true, false), 4);
        assert_eq!(resolve_samples(true, false, false), 4);
        assert_eq!(resolve_samples(false, true, false), 1);
        assert_eq!(resolve_samples(false, false, false), 1);
        assert_eq!(resolve_samples(true, true, true), 1);
        assert_eq!(resolve_samples(false, false, true), 1);
    }

    fn make_model() -> Model {
        let segs = vec![
            Seg {
                a: [0.0, 0.0],
                b: [10.0, 0.0],
                extrude: true,
                dur: 1.0,
                _line_reserved: 0,
                role: 1,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
            },
            Seg {
                a: [10.0, 0.0],
                b: [10.0, 10.0],
                extrude: false,
                dur: 0.5,
                _line_reserved: 0,
                role: 0,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
            },
            Seg {
                a: [10.0, 10.0],
                b: [0.0, 10.0],
                extrude: true,
                dur: 2.0,
                _line_reserved: 0,
                role: 1,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
            },
        ];
        let layer = Layer {
            z: 0.2,
            segs,
            t0: 0.0,
        };
        Model {
            name: "test".into(),
            layers: vec![layer],
            total_dur: 3.5,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 10.0],
        }
    }

    #[test]
    fn panel_for_nozzle_syncs_with_segment_interpolation() {
        let m = make_model();
        for t_frac in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let panel = panel_for(
                &m,
                0,
                t_frac,
                (0., 0., 800., 600.),
                [1., 1., 1.],
                0.5,
                &def_cam(),
 &HeatSpec::role(),
            );
            let nozzle_insts: Vec<_> = panel
                .instances
                .iter()
                .filter(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
                .collect();
            assert!(
                !nozzle_insts.is_empty(),
                "nozzle missing at t_frac {t_frac}"
            );
            let tip = nozzle_insts[0].start_pos;
            let layer = &m.layers[0];
            let lt = t_frac * layer.dur();
            let (_, si, frac) = crate::model::locate(&m, layer.t0 + lt);
            let s = &layer.segs[si];
            let expected = [
                s.a[0] + (s.b[0] - s.a[0]) * frac,
                s.a[1] + (s.b[1] - s.a[1]) * frac,
                layer.z,
            ];
            assert!((tip[0] - expected[0]).abs() < 1e-5);
            assert!((tip[1] - expected[1]).abs() < 1e-5);
            assert!((tip[2] - expected[2]).abs() < 1e-5);
            if s.extrude && frac > 0.0 {
                let extruded: Vec<_> = panel
                    .instances
                    .iter()
                    .filter(|i| {
                        i.line_type != crate::nozzle::NOZZLE_LINE_TYPE
                            && i.line_type != 0
                            && i.line_type != 13
                            && i.line_type != 14
                            && !(15..=20).contains(&i.line_type)
                    })
                    .collect();
                let last = extruded.last().expect("no extruded instances");
                assert!((last.end_pos[0] - tip[0]).abs() < 1e-5);
                assert!((last.end_pos[1] - tip[1]).abs() < 1e-5);
            }
            for inst in panel
                .instances
                .iter()
                .filter(|i| i.line_type != crate::nozzle::NOZZLE_LINE_TYPE)
            {
                // line_type 0 is travel hairlines at the layer z; plate and
                // axes chrome live in rows 15..=20 (z=0, Z-axis rises to 30).
                // beads always carry their role code 1..=12; furniture rows
                // 13/14 are UI chrome and pass the first arm trivially.
                assert!(
                    inst.line_type != 0
                        || (inst.start_pos[2] - layer.z).abs() < 0.01,
                    "line_type 0 outside travel at t_frac {t_frac}"
                );
            }
        }
    }

    #[test]
    fn panel_for_renders_travel_hairlines_that_grow_with_playhead() {
        // make_model: seg0 bead (dur 1.0), seg1 travel [10,0]->[10,10]
        // (dur 0.5), seg2 bead (dur 2.0); layer z=0.2, total dur 3.5.
        let m = make_model();
        // Mid-travel: lt=1.25, frac=0.5 along the travel.
        let panel = panel_for(
            &m, 0, 1.25 / 3.5,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        // Travel hairline at layer z, grown halfway to the nozzle.
        let travel: Vec<_> = panel
            .instances
            .iter()
            .filter(|i| i.line_type == 0 && i.start_pos[2] > 0.01)
            .collect();
        assert_eq!(travel.len(), 1);
        assert!((travel[0].start_pos[0] - 10.0).abs() < 1e-5);
        assert!((travel[0].start_pos[1] - 0.0).abs() < 1e-5);
        assert!((travel[0].end_pos[0] - 10.0).abs() < 1e-5);
        assert!((travel[0].end_pos[1] - 5.0).abs() < 1e-5);
        assert!((travel[0].start_pos[2] - 0.2).abs() < 1e-5);
        // Thin section: hairline, not bead (0.42) or plate (0.6).
        assert!((travel[0].extrusion_width - 0.12).abs() < 1e-6);
        // Nozzle rides the travel tip; HUD names the move.
        let tip = panel
            .instances
            .iter()
            .find(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .expect("nozzle")
            .start_pos;
        assert!((tip[0] - 10.0).abs() < 1e-5 && (tip[1] - 5.0).abs() < 1e-5);
        assert!(crate::viz::current_line(&m, 0, 1.25 / 3.5).starts_with("TRAVEL"));
        // Finished travel (t_frac past seg1) draws the full hairline.
        let full = panel_for(
            &m, 0, 2.0 / 3.5,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        let done: Vec<_> = full
            .instances
            .iter()
            .filter(|i| i.line_type == 0 && i.start_pos[2] > 0.01)
            .collect();
        assert_eq!(done.len(), 1);
        assert!((done[0].end_pos[1] - 10.0).abs() < 1e-5);
    }

    #[test]
    fn layer0_suffix_marks_machine_home_with_bed_reticle() {
        // CLAIM-1153: machine home (bed-center ENDSTOP origin) is where the
        // layer-0 entry hop starts; at fit zoom the 0.12 mm hairline is
        // sub-pixel, so the suffix anchors it with the tip's bed-reticle
        // geometry — static across the whole layer-0 scrub, layer 0 only.
        let seg = |a: [f32; 2], b: [f32; 2]| Seg {
            a,
            b,
            extrude: true,
            dur: 1.0,
            _line_reserved: 0,
            role: 1,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.0,
            pressure_mpa: 0.0,
            width_mm: 0.42,
            height_mm: 0.2,
        };
        let m = Model {
            name: "home".into(),
            layers: vec![
                Layer { z: 0.2, segs: vec![seg([0.0, 0.0], [10.0, 0.0])], t0: 0.0 },
                Layer { z: 0.4, segs: vec![seg([10.0, 0.0], [20.0, 0.0])], t0: 1.0 },
            ],
            total_dur: 2.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [20.0, 0.0],
        };
        // Reticle instances rooted at home: ring starts on the 3.5 mm
        // circle, crosshair starts 5.25 mm out — both within 6 mm of
        // [110,110] at bed z. The tip reticle rides [0..20, 0], far away.
        let home_count = |ss: &Vec<tessera_render::ToolpathSegmentInstance>| {
            ss.iter()
                .filter(|i| {
                    i.line_type == crate::nozzle::RETICLE_LINE_TYPE
                        && {
                            let dx = i.start_pos[0] - 110.0;
                            let dy = i.start_pos[1] - 110.0;
                            dx * dx + dy * dy < 36.0
                        }
                        && (i.start_pos[2] - crate::nozzle::RETICLE_Z_MM).abs() < 1e-6
                })
                .count()
        };
        let want = crate::nozzle::RETICLE_SEGS as usize + 2;
        for t_frac in [0.0, 0.5, 1.0] {
            let s0 = suffix_instances(&m, 0, t_frac, &HeatSpec::role());
            assert_eq!(home_count(&s0), want, "home reticle at layer-0 t_frac {t_frac}");
        }
        let s1 = suffix_instances(&m, 1, 1.0, &HeatSpec::role());
        assert_eq!(home_count(&s1), 0, "no home reticle above layer 0");
    }

    #[test]
    fn panel_for_skips_zero_length_hop_travels_but_keeps_nozzle() {
        // Pure Z-hop lift collapses to a 2D point: no hairline, but the
        // nozzle still animates through the (degenerate) move.
        let m = Model {
            name: "hop".into(),
            layers: vec![Layer {
                z: 0.2,
                segs: vec![Seg {
                    a: [5.0, 5.0],
                    b: [5.0, 5.0],
                    extrude: false,
                    dur: 0.5,
                    _line_reserved: 0,
                    role: 0,
                    temp_c: 200.0,
                    fan_01: 0.0,
                    heal_dh: 0.0,
                    pressure_mpa: 0.0,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
                t0: 0.0,
            }],
            total_dur: 0.5,
            bbox_min: [5.0, 5.0],
            bbox_max: [5.0, 5.0],
        };
        let panel = panel_for(
            &m, 0, 0.5,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        assert!(panel
            .instances
            .iter()
            .filter(|i| i.line_type == 0 && i.start_pos[2] > 0.01)
            .next()
            .is_none());
        assert!(panel.instances.iter().any(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE));
    }

    #[test]
    fn panel_for_empty_layer_still_emits_camera_and_bg() {
        let m = Model {
            name: "empty".into(),
            layers: vec![Layer {
                z: 0.2,
                segs: vec![],
                t0: 0.0,
            }],
            total_dur: 0.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [0.0, 0.0],
        };
        let panel = panel_for(
            &m,
            0,
            0.0,
            (0., 0., 800., 600.),
            [0.5, 0.5, 0.5],
            0.3,
            &def_cam(),
 &HeatSpec::role(),
        );
        // Plate bed is always emitted, even for empty layers: no beads, no
        // nozzle (no current segment), only flat bed chrome — grid (15),
        // border (16), green center (17) and RGB axes (18/19/20).
        assert!(!panel.instances.is_empty());
        assert!(panel
            .instances
            .iter()
            .all(|i| (15..=20).contains(&i.line_type)));
        assert_eq!(panel.instances.iter().filter(|i| i.line_type == 17).count(), 2);
        assert!(panel
            .instances
            .iter()
            .filter(|i| i.line_type != 20 && i.line_type != 17)
            .all(|i| i.start_pos[2].abs() < 1e-6 && i.end_pos[2].abs() < 1e-6));
        assert_eq!(panel.viewport, (0.0, 0.0, 800.0, 600.0));
        // bg = [0.02 + tint*bg_f, ...]
        assert!((panel.bg[0] - (0.02 + 0.5 * 0.3)).abs() < 1e-5);
        assert_eq!(
            panel.camera_pos,
            crate::camera::OrbitCamera::default().eye()
        );
    }

    #[test]
    fn panel_for_out_of_range_layer_idx_clamps() {
        let m = make_model();
        let panel = panel_for(
            &m,
            999,
            0.0,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        assert!(!panel.instances.is_empty()); // still renders layer 0
    }

    #[test]
    fn panel_for_all_role_codes_1_to_12_produce_instances() {
        let mut m = Model {
            name: "roles".into(),
            layers: vec![Layer {
                z: 0.2,
                segs: vec![],
                t0: 0.0,
            }],
            total_dur: 12.0, // 12 segs x dur 1.0
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 10.0],
        };
        for role in 1..=12u32 {
            m.layers[0].segs.push(Seg {
                a: [0.0, 0.0],
                b: [10.0, 0.0],
                extrude: true,
                dur: 1.0,
                _line_reserved: 0,
                role,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
            });
        }
        // t_frac just under 1.0: all 12 segs rendered (11 finished + 1 partial)
        let panel = panel_for(
            &m,
            0,
            0.999,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        // nozzle instances (brass row 21) always appended
        let nozzle: Vec<_> = panel
            .instances
            .iter()
            .filter(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .collect();
        assert!(!nozzle.is_empty());
        // one extruded instance per role (1..=12); the nozzle left row 10,
        // so a role-10 (aero) presence assert now pins a real printed fin
        for role in 1..=12u32 {
            assert!(
                panel.instances.iter().any(|i| i.line_type == role),
                "role {role} missing"
            );
        }
        // Bead presence keys off the role-code range 1..=12 (the (extrude,
        // role) contract at the instance level: instances carry no `extrude`
        // flag). `line_type != 0` would conflate travel hairlines (row 0)
        // with beads and count furniture/nozzle rows; role 0 is travel or
        // unknown-role, never a printed bead.
        let extruded: usize =
            panel.instances.iter().filter(|i| (1..=12).contains(&i.line_type)).count();
        assert_eq!(extruded, 12);
    }

    #[test]
    fn panel_for_t_frac_zero_no_partial_segment() {
        let m = make_model();
        let panel = panel_for(
            &m,
            0,
            0.0,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        // at t_frac=0 we're at the start of seg 0; frac=0 => no partial extruded segment
        let extruded: Vec<_> = panel
            .instances
            .iter()
            .filter(|i| {
                i.line_type != crate::nozzle::NOZZLE_LINE_TYPE
                    && i.line_type != 0
                    && i.line_type != 13
                    && i.line_type != 14
                    && !(15..=20).contains(&i.line_type)
            })
            .collect();
        // only finished segs (none before seg 0) + nozzle
        assert!(extruded.is_empty());
        // nozzle still present at tip = seg.a
        let nozzle = panel
            .instances
            .iter()
            .find(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .expect("nozzle");
        assert!((nozzle.start_pos[0] - 0.0).abs() < 1e-5);
        assert!((nozzle.start_pos[1] - 0.0).abs() < 1e-5);
    }

    #[test]
    fn panel_for_t_frac_one_finishes_current_segment() {
        let m = make_model();
        let panel = panel_for(
            &m,
            0,
            1.0,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        // at t_frac=1.0, current seg is fully drawn (frac=1)
        let extruded: Vec<_> = panel
            .instances
            .iter()
            .filter(|i| {
                i.line_type != crate::nozzle::NOZZLE_LINE_TYPE
                    && i.line_type != 0
                    && i.line_type != 13
                    && i.line_type != 14
                    && !(15..=20).contains(&i.line_type)
            })
            .collect();
        assert!(!extruded.is_empty());
        // nozzle at end of last segment
        let nozzle = panel
            .instances
            .iter()
            .find(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .expect("nozzle");
        assert!((nozzle.start_pos[1] - 10.0).abs() < 1e-5);
    }

    #[test]
    fn panel_for_tint_and_bg_f_blend() {
        let m = make_model();
        let p1 = panel_for(
            &m,
            0,
            0.5,
            (0., 0., 800., 600.),
            [0.0, 0.0, 0.0],
            0.0,
            &def_cam(),
 &HeatSpec::role(),
        );
        let p2 = panel_for(
            &m,
            0,
            0.5,
            (0., 0., 800., 600.),
            [1.0, 0.5, 0.25],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        assert!((p1.bg[0] - 0.02).abs() < 1e-5);
        assert!((p2.bg[0] - (0.02 + 1.0 * 0.5)).abs() < 1e-5);
        assert!((p2.bg[1] - (0.02 + 0.5 * 0.5)).abs() < 1e-5);
        assert!((p2.bg[2] - (0.03 + 0.25 * 0.5)).abs() < 1e-5);
    }

    #[test]
    fn panel_for_view_proj_matches_camera() {
        let m = make_model();
        let cam = crate::camera::OrbitCamera {
            target: [10.0, 10.0, 0.0],
            yaw_rad: 0.0,
            pitch_rad: 0.0,
            dist_mm: 100.0,
            fov_y_deg: 42.0,
            near_mm: 1.0,
            far_mm: 6000.0,
            pinch_anchor: None,
        };
        let panel = panel_for(&m, 0, 0.5, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &cam, &HeatSpec::role());
        // view_proj is derived from the passed camera; confirm it matches.
        assert_eq!(panel.camera_pos, cam.eye());
        assert!(panel.view_proj.iter().any(|c| c.iter().any(|v| *v != 0.0)));
    }

    #[test]
    fn srgb_to_linear_pins_transfer_curve() {
        // Piecewise sRGB transfer: linear segment at/below 0.04045, power
        // 2.4 above. Calibration pins (python3 reference): s2l(0.5) =
        // 0.21404114, s2l(0.0) = 0.0, s2l(1.0) = 1.0, s2l(0.04045) =
        // 0.04045/12.92 = 0.00313080.
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert_eq!(srgb_to_linear(1.0), 1.0);
        assert!((srgb_to_linear(0.5) - 0.21404114).abs() < 1e-6);
        assert!((srgb_to_linear(0.04045) - 0.00313080).abs() < 1e-7);
        // Grid green 0x00d26a channel: 0.8235 -> 0.6445 linear.
        assert!((srgb_to_linear(0.8235) - 0.6445).abs() < 1e-3);
    }

    #[test]
    fn neutral_tint_keeps_true_filament_colors() {
        // Single/shared-model tint must be neutral so beads + nozzle render in
        // true role colors and the bg stays neutral gray (purple came from the
        // old [0.7, 0.3, 1.0] tint multiplied into both palette and bg).
        let neutral = tint_palette([1.0, 1.0, 1.0]);
        // Neutral tint yields the linearized palette (sRGB-authored rows
        // decoded for the shader's linear math), not the raw constant.
        for (a, b) in neutral.iter().zip(tessera_render::ROLE_COLORS_DEFAULT.iter()) {
            for k in 0..3 {
                assert!((a[k] - srgb_to_linear(b[k])).abs() < 1e-6);
            }
            assert_eq!(a[3], b[3]);
        }
        let m = make_model();
        let panel = panel_for(&m, 0, 0.5, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        assert!((panel.bg[0] - (0.02 + 0.5)).abs() < 1e-5);
        assert!((panel.bg[1] - (0.02 + 0.5)).abs() < 1e-5);
        assert!((panel.bg[2] - (0.03 + 0.5)).abs() < 1e-5);
    }

    #[test]
    fn plate_is_fixed_220_bed_for_small_models() {
        // Legacy-faithful bed (CLAIM-1002): the three.js viewer showed a
        // fixed 220x220 plate at 0..220 with a green center cross and a
        // border frame. Small models must reproduce that frame exactly.
        let m = make_model(); // bbox [0,0]..[10,10]
        let plate = plate_instances(&m);
        assert!(!plate.is_empty());
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for i in &plate {
            if i.line_type == 20 {
                continue; // Z axis rises to z=30
            }
            if i.line_type == 17 {
                continue; // green center rides 0.02 above the grid (CLAIM-1018)
            }
            assert!(i.start_pos[2].abs() < 1e-6 && i.end_pos[2].abs() < 1e-6);
            min_x = min_x.min(i.start_pos[0]).min(i.end_pos[0]);
            max_x = max_x.max(i.start_pos[0]).max(i.end_pos[0]);
            min_y = min_y.min(i.start_pos[1]).min(i.end_pos[1]);
            max_y = max_y.max(i.start_pos[1]).max(i.end_pos[1]);
        }
        assert!((min_x - 0.0).abs() < 1e-4, "bed starts at x=0, got {min_x}");
        assert!((max_x - 220.0).abs() < 1e-4, "bed ends at x=220, got {max_x}");
        assert!((min_y - 0.0).abs() < 1e-4, "bed starts at y=0, got {min_y}");
        assert!((max_y - 220.0).abs() < 1e-4, "bed ends at y=220, got {max_y}");
        // Green center cross (flat shader row 17 = legacy 0x00d26a).
        assert!(
            plate.iter().any(|i| i.line_type == 17
                && (i.start_pos[0] - 110.0).abs() < 1e-4
                && (i.end_pos[0] - 110.0).abs() < 1e-4),
            "vertical center line at x=110"
        );
        assert!(
            plate.iter().any(|i| i.line_type == 17
                && (i.start_pos[1] - 110.0).abs() < 1e-4
                && (i.end_pos[1] - 110.0).abs() < 1e-4),
            "horizontal center line at y=110"
        );
        // Border frame (flat row 16 = legacy 0x3d4b66) emits first.
        assert_eq!(plate.first().unwrap().line_type, 16);
        // Grid interior (flat row 15 = legacy 0x1f2738) + RGB axes (18/19/20).
        assert!(plate.iter().any(|i| i.line_type == 15));
        assert!(plate.iter().any(|i| i.line_type == 18
            && (i.end_pos[0] - 30.0).abs() < 1e-4));
        assert!(plate.iter().any(|i| i.line_type == 19
            && (i.end_pos[1] - 30.0).abs() < 1e-4));
        assert!(plate.iter().any(|i| i.line_type == 20
            && (i.end_pos[2] - 30.0).abs() < 1e-4));
    }

    #[test]
    fn plate_green_center_draws_above_dark_grid() {
        // Green center cross (row 17) must read unbroken over the dark
        // grid (row 15): the tube pipeline tests depth Less with writes
        // on, so coplanar crossings keep whichever instance emitted
        // first. Emit every dark grid line before both green center
        // lines AND lift green +0.02 mm (same value as the Z-axis
        // column) so its top face is strictly nearer at each crossing.
        let m = make_model(); // bbox [0,0]..[10,10]
        let plate = plate_instances(&m);
        let dark_last = plate.iter().rposition(|i| i.line_type == 15).unwrap();
        let greens: Vec<usize> = plate
            .iter()
            .enumerate()
            .filter(|(_, i)| i.line_type == 17)
            .map(|(k, _)| k)
            .collect();
        assert_eq!(greens.len(), 2, "one vertical + one horizontal center line");
        assert!(
            greens.iter().all(|&k| k > dark_last),
            "green emits after every dark grid line"
        );
        for &k in &greens {
            assert!(
                (plate[k].start_pos[2] - 0.02).abs() < 1e-6
                    && (plate[k].end_pos[2] - 0.02).abs() < 1e-6,
                "green rides 0.02 mm above the grid"
            );
        }
        // Border frame still promises instances[0]; axes triad still last.
        assert_eq!(plate.first().unwrap().line_type, 16);
        assert_eq!(plate.last().unwrap().line_type, 20);
    }

    #[test]
    fn plate_expands_for_models_beyond_bed() {
        let m = Model {
            name: "big".into(),
            layers: vec![],
            total_dur: 0.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [300.0, 100.0],
        };
        let plate = plate_instances(&m);
        let max_x = plate.iter().fold(f32::NEG_INFINITY, |a, i| {
            a.max(i.start_pos[0]).max(i.end_pos[0])
        });
        let min_x = plate.iter().fold(f32::INFINITY, |a, i| {
            a.min(i.start_pos[0]).min(i.end_pos[0])
        });
        assert!((min_x - 0.0).abs() < 1e-4, "bed still starts at 0, got {min_x}");
        assert!(
            (max_x - (300.0 + PLATE_MARGIN_MM)).abs() < 1e-4,
            "bed expands past 220 for big models, got {max_x}"
        );
    }

    #[test]
    fn plate_fit_bbox_empty_is_fixed_bed() {
        // CLAIM-1132: boot fits the bed with no models loaded — the
        // camera target lands on the plate center (110,110,0), not the
        // default corner (0,0,0).
        let (mn, mx) = plate_fit_bbox(&[]);
        assert_eq!(mn, [0.0, 0.0, 0.0]);
        assert_eq!(mx, [BED_SIZE_MM, BED_SIZE_MM, 0.0]);
    }

    #[test]
    fn plate_fit_bbox_expands_like_plate_chrome() {
        // Same expansion rule as plate_instances: past-bed by margin 10,
        // in-bed models keep the exact 220 frame (no zoom creep per load).
        let (mn, mx) = plate_fit_bbox(&[([80.0, 100.0], [140.0, 120.0])]);
        assert_eq!((mn, mx), ([0.0, 0.0, 0.0], [220.0, 220.0, 0.0]));
        let (mn, mx) = plate_fit_bbox(&[([-5.0, 10.0], [230.0, 200.0])]);
        assert_eq!((mn, mx), ([-15.0, 0.0, 0.0], [240.0, 220.0, 0.0]));
        // Non-finite bboxes never poison the fixed bed.
        let inf = f32::INFINITY;
        let (mn, mx) = plate_fit_bbox(&[([inf, inf], [inf, inf])]);
        assert_eq!((mn, mx), ([0.0, 0.0, 0.0], [220.0, 220.0, 0.0]));
    }

    #[test]
    fn prefix_of_empty_model_is_plate_only() {
        // CLAIM-1132: the empty slot (boot, `begin`-cleared) paints exactly
        // the plate chrome — byte-identical to plate_instances, zero beads.
        let empty = Model::default();
        let prefix = prefix_instances(&empty, 0, &HeatSpec::role());
        let plate = plate_instances(&empty);
        assert!(!plate.is_empty(), "plate chrome must be non-empty");
        assert!(prefix.lod.is_empty(), "empty model has no frozen beads for LOD");
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&prefix.hero),
            bytemuck::cast_slice::<_, u8>(&plate),
        );
    }

    #[test]
    fn lod_routes_frozen_inner_infill_first() {
        // LOD pin: frozen inner-wall (2/12) + infill (4/6) beads lead the
        // panel in the impostor-drawn lod region; outer (1), bridge (5),
        // travels, plate chrome and the live suffix stay hero. `lod_count`
        // tiles the buffer: [lod | hero | suffix].
        let seg = |a: [f32; 2], b: [f32; 2], extrude: bool, role: u32| Seg {
            a,
            b,
            extrude,
            dur: 1.0,
            _line_reserved: 0,
            role,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.0,
            pressure_mpa: 0.0,
            width_mm: 0.42,
            height_mm: 0.2,
        };
        let m = Model {
            name: "lod".into(),
            layers: vec![
                Layer {
                    z: 0.2,
                    segs: vec![
                        seg([0., 0.], [10., 0.], true, 1), // frozen outer -> hero
                        seg([0., 1.], [10., 1.], true, 2), // frozen inner -> lod
                        seg([0., 2.], [10., 2.], true, 4), // frozen infill -> lod
                        seg([0., 3.], [10., 3.], true, 5), // frozen bridge -> hero
                        seg([0., 4.], [10., 4.], false, 0), // frozen travel -> hero
                    ],
                    t0: 0.0,
                },
                Layer {
                    z: 0.4,
                    segs: vec![
                        seg([0., 5.], [10., 5.], true, 2), // live inner -> hero suffix
                    ],
                    t0: 6.0,
                },
            ],
            total_dur: 7.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 5.0],
        };
        let prefix = prefix_instances(&m, 1, &HeatSpec::role());
        assert_eq!(prefix.lod.len(), 2, "frozen inner + infill only");
        assert!(prefix.lod.iter().all(|i| i.line_type == 2 || i.line_type == 4));
        // hero = plate chrome + frozen outer/bridge/travel, in that order.
        let plate_len = plate_instances(&m).len();
        assert_eq!(prefix.hero.len(), plate_len + 3);
        assert_eq!(prefix.hero[plate_len].line_type, 1);
        assert_eq!(prefix.hero[plate_len + 1].line_type, 5);
        assert_eq!(prefix.hero[plate_len + 2].line_type, 0);
        let suffix = suffix_instances(&m, 1, 0.5, &HeatSpec::role());
        assert!(
            suffix.iter().any(|i| i.line_type == 2),
            "live inner stays in suffix (hero)"
        );
        let panel = assemble_panel(
            &prefix,
            &suffix,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
            &HeatSpec::role()
        );
        assert_eq!(panel.lod_count as usize, prefix.lod.len());
        assert_eq!(panel.instances.len(), prefix.len() + suffix.len());
        // Tiling: [lod | hero | suffix] exactly.
        assert_same_instances(&panel.instances[..prefix.lod.len()], &prefix.lod);
        assert_same_instances(
            &panel.instances[prefix.lod.len()..prefix.len()],
            &prefix.hero
        );
        assert_same_instances(&panel.instances[prefix.len()..], &suffix);
        let draw = panel.draw_spec();
        assert_eq!(draw.lod_count, panel.lod_count);
        assert_eq!(draw.instance_count as usize, panel.instances.len());
    }

    #[test]
    fn panel_for_draws_prior_layers_under_current() {
        // Two layers: scrubbing layer 1 must still show layer 0's beads.
        let seg = |a: [f32; 2], b: [f32; 2]| Seg {
            a,
            b,
            extrude: true,
            dur: 1.0,
            _line_reserved: 0,
            role: 1,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.0,
            pressure_mpa: 0.0,
            width_mm: 0.42,
            height_mm: 0.2,
        };
        let m = Model {
            name: "two".into(),
            layers: vec![
                Layer { z: 0.2, segs: vec![seg([0.0, 0.0], [10.0, 0.0])], t0: 0.0 },
                Layer { z: 0.4, segs: vec![seg([0.0, 5.0], [10.0, 5.0])], t0: 1.0 },
            ],
            total_dur: 2.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 5.0],
        };
        let panel = panel_for(&m, 1, 0.5, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        // layer-0 bead fully drawn at z=0.2
        assert!(
            panel.instances.iter().any(|i| i.line_type == 1
                && (i.start_pos[2] - 0.2).abs() < 1e-5
                && (i.start_pos[0] - 0.0).abs() < 1e-5
                && (i.end_pos[0] - 10.0).abs() < 1e-5),
            "prior-layer bead missing"
        );
        // plate still first (border frame, flat row 16)
        assert_eq!(panel.instances.first().unwrap().line_type, 16);
        // nozzle still last-ish (brass row 21 present)
        assert!(panel.instances.iter().any(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE));
    }

    #[test]
    fn current_line_empty_model_is_empty() {
        let m = Model::default();
        assert_eq!(current_line(&m, 0, 0.0), "");
        assert_eq!(current_line(&m, 5, 0.5), "");
    }

    #[test]
    fn current_line_all_role_codes_1_to_12_and_unknown() {
        let role_names: Vec<(u32, &str)> = vec![
            (1, "OW"),
            (2, "IW"),
            (3, "SKIN"),
            (4, "INFILL"),
            (5, "BRIDGE"),
            (6, "SUPP"),
            (7, "OH"),
            (8, "BRIM"),
            (9, "SKIRT"),
            (10, "AERO"),
            (11, "HOLE"),
            (12, "BRICK"),
        ];
        for (role, name) in &role_names {
            let m = Model {
                name: "r".into(),
                layers: vec![Layer {
                    z: 0.2,
                    segs: vec![Seg {
                        a: [1.0, 2.0],
                        b: [3.0, 4.0],
                        extrude: true,
                        dur: 1.0,
                        _line_reserved: 0,
                        role: *role,
                        temp_c: 200.0,
                        fan_01: 0.0,
                        heal_dh: 0.0,
                        pressure_mpa: 0.0,
                        width_mm: 0.42,
                        height_mm: 0.2,
                    }],
                    t0: 0.0,
                }],
                total_dur: 1.0,
                bbox_min: [0.0, 0.0],
                bbox_max: [10.0, 10.0],
            };
            let line = current_line(&m, 0, 0.5);
            assert!(line.starts_with(name), "role {role}: got {line:?}");
            assert!(line.contains("1.0")); // a.x
            assert!(line.contains("2.0")); // a.y
            assert!(line.contains("3.0")); // b.x
            assert!(line.contains("4.0")); // b.y
            assert!(line.contains("0.20") || line.contains("0.2")); // z
        }
        // unknown role (0 or >12) -> "?"
        let mut m0 = Model {
            name: "r0".into(),
            layers: vec![Layer {
                z: 0.2,
                segs: vec![Seg {
                    a: [0.0, 0.0],
                    b: [1.0, 1.0],
                    extrude: true,
                    dur: 1.0,
                    _line_reserved: 0,
                    role: 0,
                    temp_c: 200.0,
                    fan_01: 0.0,
                    heal_dh: 0.0,
                    pressure_mpa: 0.0,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
                t0: 0.0,
            }],
            total_dur: 1.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 10.0],
        };
        assert!(current_line(&m0, 0, 0.5).starts_with("?"));
        m0.layers[0].segs[0].role = 99;
        assert!(current_line(&m0, 0, 0.5).starts_with("?"));
    }

    #[test]
    fn current_line_role_0_unknown_prints_question_mark() {
        let m = Model {
            name: "u".into(),
            layers: vec![Layer {
                z: 0.2,
                segs: vec![Seg {
                    a: [0.0, 0.0],
                    b: [10.0, 0.0],
                    extrude: true,
                    dur: 1.0,
                    _line_reserved: 0,
                    role: 0,
                    temp_c: 200.0,
                    fan_01: 0.0,
                    heal_dh: 0.0,
                    pressure_mpa: 0.0,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
                t0: 0.0,
            }],
            total_dur: 1.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 10.0],
        };
        let line = current_line(&m, 0, 0.5);
        assert!(line.starts_with("?"));
    }

    #[test]
    fn current_line_empty_layer_seg_list_is_empty() {
        let m = Model {
            name: "e".into(),
            layers: vec![Layer {
                z: 0.2,
                segs: vec![],
                t0: 0.0,
            }],
            total_dur: 0.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [0.0, 0.0],
        };
        // layer exists but has no segs: locate returns (0,0,0.0), segs.get(0) = None
        let line = current_line(&m, 0, 0.0);
        assert_eq!(line, "");
    }

    #[test]
    fn current_line_t_frac_out_of_range_clamps_to_layer_end() {
        let m = make_model();
        let line_end = current_line(&m, 0, 999.0);
        let line_mid = current_line(&m, 0, 1.75); // total_dur=3.5, halfway through layer 0 = 1.75
                                                  // both should land somewhere valid within layer 0
        assert!(!line_end.is_empty());
        assert!(!line_mid.is_empty());
    }

    #[test]
    fn current_line_negative_t_clamps_to_zero() {
        let m = make_model();
        let line = current_line(&m, 0, -5.0);
        assert!(!line.is_empty());
        assert!(line.starts_with("OW")); // role 1 at seg 0
    }

    #[test]
    fn pick_hits_bead_midpoint_projected_to_ndc() {
        // Project a known bead midpoint through the panel's own view-proj,
        // then pick that NDC: must return the bead, not chrome or nothing.
        let m = make_model();
        let panel = panel_for(&m, 0, 0.5, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        let mid = [5.0, 0.0, 0.2]; // midpoint of seg0 bead [0,0]->[10,0] at z=0.2
        let clip = crate::camera::mat4_transform_point(&panel.view_proj, mid);
        assert!(clip[3] > 0.0);
        let (nx, ny) = (clip[0] / clip[3], clip[1] / clip[3]);
        let hit = pick(&panel, nx, ny).expect("bead pick missed");
        let d = ((hit[0] - mid[0]).powi(2) + (hit[1] - mid[1]).powi(2) + (hit[2] - mid[2]).powi(2)).sqrt();
        assert!(d < 1.5, "hit {hit:?} too far from bead mid {mid:?}");
    }

    #[test]
    fn pick_ignores_furniture_and_plate() {
        // Synthetic panel: one reticle-style furniture tube + one plate line,
        // no beads. Tapping the furniture's own NDC must miss (not pickable).
        let cam = def_cam();
        let vp = (0., 0., 800., 600.);
        let aspect = 800.0 / 600.0;
        let inst = tessera_render::ToolpathSegmentInstance::new(
            [0.0, 0.0, 0.05], [7.0, 0.0, 0.05], 14, 0.1, 0.1, 0.1 / 1.18, 0.1 / 1.18,
        );
        let plate = tessera_render::ToolpathSegmentInstance::new(
            [-10.0, -10.0, 0.0], [10.0, -10.0, 0.0], 0, 0.6, 0.6, 0.6 / 1.18, 0.6 / 1.18,
        );
        let panel = Panel {
            instances: vec![inst, plate],
            lod_count: 0,
            view_proj: cam.view_proj(aspect),
            camera_pos: cam.eye(),
            role_color: tint_palette([1.0, 1.0, 1.0]),
            color_mode: 0,
            feature_mask: Panel::FEATURE_MASK_ALL,
            render_flags: Panel::RENDER_FLAGS_DEFAULT,
            bg: [0.5, 0.5, 0.5, 1.0],
            viewport: vp,
        };
        let mid = [3.5, 0.0, 0.05];
        let clip = crate::camera::mat4_transform_point(&panel.view_proj, mid);
        let hit = pick(&panel, clip[0] / clip[3], clip[1] / clip[3]);
        assert!(hit.is_none(), "furniture/plate must not be pickable, got {hit:?}");
    }

    #[test]
    fn pick_empty_layer_panel_misses() {
        // Empty layer: plate only at z=0, no beads/nozzle/furniture.
        // A center tap unprojects through the plate (skipped) -> None.
        let m = Model {
            name: "empty".into(),
            layers: vec![Layer { z: 0.2, segs: vec![], t0: 0.0 }],
            total_dur: 0.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [0.0, 0.0],
        };
        let panel = panel_for(&m, 0, 0.0, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        assert!(pick(&panel, 0.0, 0.0).is_none());
        assert!(pick(&panel, f32::NAN, 0.0).is_none());
    }

    #[test]
    fn tint_palette_uses_tint_multipliers() {
        let p0 = tint_palette([0.0, 0.0, 0.0]);
        // bead/plate rows 0..=12 zero out; furniture rows 13/14 are
        // tint-exempt UI chrome and keep their palette colors.
        assert!(p0[..13].iter().all(|c| c[0] == 0.0 && c[1] == 0.0 && c[2] == 0.0));
        for k in 0..3 {
            assert!((p0[13][k] - srgb_to_linear(tessera_render::ROLE_COLORS_DEFAULT[13][k])).abs() < 1e-6);
            assert!((p0[14][k] - srgb_to_linear(tessera_render::ROLE_COLORS_DEFAULT[14][k])).abs() < 1e-6);
        }
        let p1 = tint_palette([1.0, 1.0, 1.0]);
        for (a, b) in p1.iter().zip(tessera_render::ROLE_COLORS_DEFAULT.iter()) {
            for k in 0..3 {
                assert!((a[k] - srgb_to_linear(b[k])).abs() < 1e-6);
            }
        }
        let p2 = tint_palette([0.5, 1.0, 0.0]);
        // per-channel scaling against the linearized palette (role 1 = outer wall)
        let base = tessera_render::ROLE_COLORS_DEFAULT[1];
        assert!((p2[1][0] - srgb_to_linear(base[0]) * 0.5).abs() < 1e-5);
        assert!((p2[1][1] - srgb_to_linear(base[1]) * 1.0).abs() < 1e-5);
        assert!((p2[1][2] - srgb_to_linear(base[2]) * 0.0).abs() < 1e-5);
    }

    #[test]
    fn panel_for_emits_nozzle_furniture_orifice_and_reticle() {
        // make_model layer z=0.2; at t_frac 0.5 the tip sits mid-seg2.
        let m = make_model();
        let panel = panel_for(
            &m, 0, 0.5,
            (0., 0., 800., 600.),
            [1., 1., 1.],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        let tip = panel
            .instances
            .iter()
            .find(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .expect("nozzle")
            .start_pos;
        // cone rings + hex body + collar groove + barrel, all brass row 21
        let nozzle_count = panel
            .instances
            .iter()
            .filter(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .count();
        assert_eq!(
            nozzle_count as u32,
            crate::nozzle::CONE_RINGS + 2,
            "cone rings + hex body + barrel (groove is row 13)"
        );
        // orifice mouth: dark disc at the tip (row 13 is shared with the
        // collar groove, so pin by z: orifice rides 0.01 above the tip)
        let ori: Vec<_> = panel
            .instances
            .iter()
            .filter(|i| {
                i.line_type == 13 && (i.start_pos[2] - (tip[2] + 0.01)).abs() < 1e-6
            })
            .collect();
        assert_eq!(ori.len(), 1);
        // collar groove: dark band straddling the cone/body plane
        let groove: Vec<_> = panel
            .instances
            .iter()
            .filter(|i| {
                i.line_type == crate::nozzle::COLLAR_GROOVE_LINE_TYPE
                    && (i.start_pos[2]
                        - (tip[2] + crate::nozzle::cone_height_mm()
                            - crate::nozzle::GROOVE_HEIGHT_MM / 2.0))
                        .abs()
                        < 1e-6
            })
            .collect();
        assert_eq!(groove.len(), 1);
        assert!((ori[0].start_pos[2] - (tip[2] + 0.01)).abs() < 1e-6);
        // reticle: 32 ring segs + crosshair on the bed under the tip (z=0.05),
        // plus the identical static set at machine home on layer 0
        // (CLAIM-1153 home marker anchors the entry hop): 2 x 34 total.
        let ret: Vec<_> = panel.instances.iter().filter(|i| i.line_type == 14).collect();
        let bed_ret: Vec<_> = ret
            .iter()
            .filter(|i| (i.start_pos[2] - crate::nozzle::RETICLE_Z_MM).abs() < 1e-6)
            .collect();
        assert_eq!(bed_ret.len(), 2 * (crate::nozzle::RETICLE_SEGS + 2) as usize);
        // Tip set centers on the tip, home set on bed center [110,110].
        let near = |x: f32, y: f32, cx: f32, cy: f32| {
            let dx = x - cx;
            let dy = y - cy;
            dx * dx + dy * dy < 36.0
        };
        let tip_set = bed_ret
            .iter()
            .filter(|i| near(i.start_pos[0], i.start_pos[1], tip[0], tip[1]))
            .count();
        let home_set = bed_ret
            .iter()
            .filter(|i| near(i.start_pos[0], i.start_pos[1], 110.0, 110.0))
            .count();
        assert_eq!(tip_set as u32, crate::nozzle::RETICLE_SEGS + 2);
        assert_eq!(home_set as u32, crate::nozzle::RETICLE_SEGS + 2);
        assert!(bed_ret.iter().all(|i| (i.start_pos[2] - crate::nozzle::RETICLE_Z_MM).abs() < 1e-6));
        // bed's own green center cross (z=0, flat row 17 = legacy 0x00d26a).
        let bed_cross: Vec<_> =
            panel.instances.iter().filter(|i| i.line_type == 17).collect();
        assert_eq!(bed_cross.len(), 2, "bed center cross");
        let cx = (tip[0] - crate::nozzle::RETICLE_RADIUS_MM).abs();
        assert!(
            ret.iter().any(|i| (i.start_pos[0] - cx).abs() < 1e-3 || (i.end_pos[0] - cx).abs() < 1e-3),
            "ring reaches tip.x - r"
        );
        // furniture survives a black panel tint (exempt rows)
        let dark = panel_for(
            &m, 0, 0.5,
            (0., 0., 800., 600.),
            [0.0, 0.0, 0.0],
            0.5,
            &def_cam(),
 &HeatSpec::role(),
        );
        for k in 0..3 {
            assert!(
                (dark.role_color[13][k]
                    - srgb_to_linear(tessera_render::ROLE_COLORS_DEFAULT[13][k]))
                .abs() < 1e-6
            );
            assert!(
                (dark.role_color[14][k]
                    - srgb_to_linear(tessera_render::ROLE_COLORS_DEFAULT[14][k]))
                .abs() < 1e-6
            );
        }
    }

    fn assert_same_instances(
        a: &[tessera_render::ToolpathSegmentInstance],
        b: &[tessera_render::ToolpathSegmentInstance],
    ) {
        assert_eq!(a.len(), b.len(), "instance count");
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            assert_eq!(x.line_type, y.line_type, "line_type {i}");
            for k in 0..3 {
                assert!(
                    (x.start_pos[k] - y.start_pos[k]).abs() < 1e-6,
                    "start_pos {i}[{k}]"
                );
                assert!(
                    (x.end_pos[k] - y.end_pos[k]).abs() < 1e-6,
                    "end_pos {i}[{k}]"
                );
            }
            assert!(
                (x.extrusion_width - y.extrusion_width).abs() < 1e-6,
                "width {i}"
            );
            assert!(
                (x.layer_height - y.layer_height).abs() < 1e-6,
                "height {i}"
            );
        }
    }

    fn multi_layer_model() -> Model {
        // 3 layers: layer 0 mixed extrude/travel + zero-length hop (degenerate
        // branch), layer 1 travel-only, layer 2 empty. Covers every content
        // branch of prefix/suffix assembly.
        let mut layers = Vec::new();
        for li in 0..2 {
            let segs = vec![
                Seg {
                    a: [0.0, 0.0],
                    b: [10.0, 0.0],
                    extrude: true,
                    dur: 1.0,
                    _line_reserved: 0,
                    role: 1,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
                },
                Seg {
                    a: [10.0, 0.0],
                    b: [10.0, 10.0],
                    extrude: false,
                    dur: 0.5,
                    _line_reserved: 0,
                    role: 0,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
                },
                Seg {
                    a: [5.0, 5.0],
                    b: [5.0, 5.0],
                    extrude: false,
                    dur: 0.1,
                    _line_reserved: 0,
                    role: 0,
                temp_c: 200.0,
                fan_01: 0.0,
                heal_dh: 0.0,
                pressure_mpa: 0.0,
                width_mm: 0.42,
                height_mm: 0.2,
                },
            ];
            layers.push(Layer {
                z: 0.2 + li as f32 * 0.2,
                segs,
                t0: li as f32 * 1.6,
            });
        }
        layers.push(Layer {
            z: 0.6,
            segs: vec![],
            t0: 3.2,
        });
        Model {
            name: "multi".into(),
            layers,
            total_dur: 3.2,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 10.0],
        }
    }

    #[test]
    fn split_assemble_matches_panel_for() {
        // Pin: the CLAIM-1024 split (prefix + suffix + assemble) is
        // bit-identical to the old whole-panel build on every branch:
        // mid-layer partial, t_frac extremes, travel-only layer, empty
        // layer, and out-of-range layer_idx clamp.
        let m = multi_layer_model();
        for (li, t) in [
            (0, 0.0),
            (0, 0.5),
            (0, 1.0),
            (1, 0.25),
            (1, 1.0),
            (2, 0.5),
            (99, 0.5),
        ] {
            let vp = (0., 0., 800., 600.);
            let whole = panel_for(&m, li, t, vp, [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
            let split = assemble_panel(
                &prefix_instances(&m, li, &HeatSpec::role()),
                &suffix_instances(&m, li, t, &HeatSpec::role()),
                vp,
                [1., 1., 1.],
                0.5,
                &def_cam(),
 &HeatSpec::role(),
            );
            assert_same_instances(&whole.instances, &split.instances);
            assert_eq!(whole.view_proj, split.view_proj);
            assert_eq!(whole.camera_pos, split.camera_pos);
            assert_eq!(whole.role_color, split.role_color);
            assert_eq!(whole.bg, split.bg);
            assert_eq!(whole.viewport, split.viewport);
        }
    }

    #[test]
    fn refresh_camera_matches_full_rebuild() {
        // Pin: camera-only refresh == full rebuild at the new camera, and
        // content fields are untouched (pixel-identical output, O(1) work).
        let m = multi_layer_model();
        let vp0 = (0., 0., 800., 600.);
        let mut p = panel_for(&m, 1, 0.5, vp0, [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        let before = p.instances.clone();
        let mut cam2 = def_cam();
        cam2.drag(37.0, -12.0);
        cam2.zoom(0.5);
        let vp1 = (0., 0., 400., 600.);
        refresh_camera(&mut p, vp1, &cam2);
        let rebuilt = panel_for(&m, 1, 0.5, vp1, [1., 1., 1.], 0.5, &cam2, &HeatSpec::role());
        assert_same_instances(&before, &p.instances);
        assert_same_instances(&rebuilt.instances, &p.instances);
        assert_eq!(p.view_proj, rebuilt.view_proj);
        assert_eq!(p.camera_pos, rebuilt.camera_pos);
        assert_eq!(p.viewport, vp1);
        assert_eq!(p.role_color, rebuilt.role_color);
        assert_eq!(p.bg, rebuilt.bg);
    }

    fn bench_model(layers: usize, segs_per_layer: usize) -> Model {
        // Cal-cube-scale synthetic stack: alternating bead/travel segs with
        // distinct roles, so the timing test below measures realistic
        // per-seg branch + nozzle-extend work, not a degenerate loop.
        let mut ls = Vec::with_capacity(layers);
        let mut t0 = 0.0;
        for li in 0..layers {
            let mut segs = Vec::with_capacity(segs_per_layer);
            for si in 0..segs_per_layer {
                let f = si as f32;
                segs.push(Seg {
                    a: [f, li as f32],
                    b: [f + 1.0, li as f32 + 1.0],
                    extrude: si % 3 != 2,
                    dur: 0.01,
                    _line_reserved: 0,
                    role: 1 + (si % 12) as u32,
                    temp_c: 200.0,
                    fan_01: 0.0,
                    heal_dh: 0.0,
                    pressure_mpa: 0.0,
                    width_mm: 0.42,
                    height_mm: 0.2,
                });
            }
            let dur = segs_per_layer as f32 * 0.01;
            ls.push(Layer {
                z: 0.2 + li as f32 * 0.2,
                segs,
                t0,
            });
            t0 += dur;
        }
        Model {
            name: "bench".into(),
            layers: ls,
            total_dur: t0,
            bbox_min: [0.0, 0.0],
            bbox_max: [220.0, 220.0],
        }
    }

    #[test]
    fn camera_only_frame_avoids_content_rebuild() {
        // Timing pin (CLAIM-1024): on a 60-layer x 400-seg stack (~24k segs,
        // benchy-review scale at the deep layers), a camera-only frame via
        // prefix-reuse + refresh must cost a fraction of a full `panel_for`
        // rebuild. Derivation: full = O(stack) instance constructions +
        // ~50 nozzle tubes + palette; refresh = one matmul + memcpy-concat.
        // Margin 2x holds on shared CI (measured ~10x locally); failure
        // means the gesture path regressed to per-frame rebuilds.
        let m = bench_model(60, 400);
        let li = 59;
        let t = 0.5;
        let vp = (0., 0., 800., 600.);
        let cam = def_cam();
        // Warm up.
        let _ = panel_for(&m, li, t, vp, [1., 1., 1.], 0.5, &cam, &HeatSpec::role());
        let prefix = prefix_instances(&m, li, &HeatSpec::role());
        let reps = 5;
        let t_full = {
            let start = std::time::Instant::now();
            for _ in 0..reps {
                let _ = panel_for(&m, li, t, vp, [1., 1., 1.], 0.5, &cam, &HeatSpec::role());
            }
            start.elapsed()
        };
        let t_cached = {
            let start = std::time::Instant::now();
            for _ in 0..reps {
                let suffix = suffix_instances(&m, li, t, &HeatSpec::role());
                let mut p = assemble_panel(&prefix, &suffix, vp, [1., 1., 1.], 0.5, &cam, &HeatSpec::role());
                let mut cam2 = def_cam();
                cam2.drag(3.0, 1.0);
                refresh_camera(&mut p, vp, &cam2);
            }
            start.elapsed()
        };
        eprintln!(
            "panel_for full={:?} cached+refresh={:?} ({} reps, {} prefix instances)",
            t_full,
            t_cached,
            reps,
            prefix.len()
        );
        assert!(
            t_cached * 2 < t_full,
            "cached path must be >=2x faster: full={:?} cached={:?}",
            t_full,
            t_cached
        );
    }

    #[test]
    fn playback_frame_rebuilds_only_the_suffix() {
        // Perf pin (user report: "the 3d viewer is very slow"). Playback is
        // the hot path: every animation frame advances `t_frac`, which
        // invalidates the content key and rebuilds the panel. The contract
        // is that a playback frame must NOT re-walk the whole layer stack —
        // only the current layer's segments (the suffix) plus one
        // memcpy-concat with the cached prefix.
        //
        // Derivation: the per-frame CPU cost that scales with the stack is
        // `Layer::dur()` (viz_tick calls it twice per frame, and it sums
        // every segment duration in the layer). A 4x deeper stack must not
        // cost 4x per frame; it is O(segs_in_one_layer).
        let vp = (0., 0., 800., 600.);
        let cam = def_cam();
        let frame = |m: &Model, li: usize, prefix: &Prefix, p: &mut Panel| {
            let suffix = suffix_instances(m, li, 0.5, &HeatSpec::role());
            advance_playback(p, prefix.lod.len(), prefix.len(), &suffix);
        };
        let shallow = bench_model(15, 400);
        let deep = bench_model(60, 400);
        let p_shallow = prefix_instances(&shallow, 14, &HeatSpec::role());
        let p_deep = prefix_instances(&deep, 59, &HeatSpec::role());
        // Warm up both paths (panel starts as the assembled prefix+suffix).
        let mut panel_shallow = assemble_panel(&p_shallow, &suffix_instances(&shallow, 14, 0.5, &HeatSpec::role()), vp, [1., 1., 1.], 0.5, &cam, &HeatSpec::role());
        let mut panel_deep = assemble_panel(&p_deep, &suffix_instances(&deep, 59, 0.5, &HeatSpec::role()), vp, [1., 1., 1.], 0.5, &cam, &HeatSpec::role());
        frame(&shallow, 14, &p_shallow, &mut panel_shallow);
        frame(&deep, 59, &p_deep, &mut panel_deep);
        let reps = 20;
        let time = |m: &Model, li: usize, prefix: &Prefix, p: &mut Panel| {
            let start = std::time::Instant::now();
            for _ in 0..reps {
                frame(m, li, prefix, p);
            }
            start.elapsed()
        };
        let t_shallow = time(&shallow, 14, &p_shallow, &mut panel_shallow);
        let t_deep = time(&deep, 59, &p_deep, &mut panel_deep);
        // `Layer::dur()` is the stack-scaling per-frame cost (twice a tick).
        let dur = |m: &Model, li: usize| {
            let start = std::time::Instant::now();
            for _ in 0..(reps * 10) {
                let _ = m.layers[li].dur();
            }
            start.elapsed()
        };
        let d_shallow = dur(&shallow, 14);
        let d_deep = dur(&deep, 59);
        eprintln!(
            "playback frame: 15-layer={:?} 60-layer={:?} | Layer::dur 15={:?} 60={:?} ({} reps)",
            t_shallow, t_deep, d_shallow, d_deep, reps
        );
        // Layer::dur must be flat in stack depth (same segs per layer): the
        // 60-layer call must cost < 2x the 15-layer one. A regression that
        // sums the whole stack shows up as ~4x.
        assert!(
            d_deep * 2 < d_shallow * 5,
            "Layer::dur must be per-layer, not per-stack: \
             15={:?} 60={:?}",
            d_shallow,
            d_deep
        );
        // And the whole frame must not blow up with depth either.
        assert!(
            t_deep * 5 < t_shallow * 12,
            "playback must scale with one layer, not the stack: \
             15-layer={:?} 60-layer={:?}",
            t_shallow,
            t_deep
        );
    }

    #[test]
    fn playback_frame_uploads_only_the_suffix_bytes() {
        // Perf pin (user report: "the 3d viewer is very slow"), the GPU half
        // of the same contract as `playback_frame_rebuilds_only_the_suffix`.
        // The cached prefix (plate + every prior layer) is camera-invariant
        // and already resident in the instance buffer, so a playback frame
        // must re-upload ONLY the suffix (one layer + nozzle). Re-uploading
        // prefix+suffix every frame is ~1.16 MB/frame at benchy depth, i.e.
        // ~70 MB/s at 60 fps of pure waste on the wasm heap path.
        //
        // Derivation: bytes = instances * size_of::<ToolpathSegmentInstance>()
        // (48 B, pinned in tessera-render). The suffix is one layer, so the
        // ratio suffix/prefix must shrink as the stack deepens.
        let m = bench_model(60, 400);
        let li = 59;
        let prefix = prefix_instances(&m, li, &HeatSpec::role());
        let suffix = suffix_instances(&m, li, 0.5, &HeatSpec::role());
        // What a playback frame UPLOADS is the suffix, written at byte offset
        // prefix_len*stride (web.rs CLAIM-1068). The assembled panel still
        // memcpy's prefix+suffix on the CPU — that is the cached prefix reuse,
        // not the upload — so pin the upload region, not the panel length.
        let b = std::mem::size_of::<tessera_render::ToolpathSegmentInstance>();
        let prefix_bytes = prefix.len() * b;
        let suffix_bytes = suffix.len() * b;
        let suffix_offset = prefix.len() * b;
        eprintln!(
            "per-frame upload: prefix={} inst ({} B) suffix={} inst ({} B) at offset {}",
            prefix.len(),
            prefix_bytes,
            suffix.len(),
            suffix_bytes,
            suffix_offset
        );
        // The prefix | suffix pair must tile the buffer exactly, so a suffix
        // write at `suffix_offset` never touches the resident prefix.
        let p = assemble_panel(&prefix, &suffix, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        assert_eq!(
            suffix_offset + suffix_bytes,
            p.instances.len() * b,
            "prefix | suffix must tile the buffer exactly"
        );
        assert!(
            suffix_bytes * 20 < prefix_bytes,
            "a playback frame must upload the suffix only: \
             prefix={} B suffix={} B",
            prefix_bytes,
            suffix_bytes
        );
    }

    #[test]
    fn suffix_instances_boundary_cases() {
        let m = multi_layer_model();
        let heat = HeatSpec::role();

        // 1. t_frac = 0.0 on li = 0: no finished segments, nozzle at seg[0].a, home reticle present (2 sets of reticles)
        let s0 = suffix_instances(&m, 0, 0.0, &heat);
        assert!(s0.iter().all(|i| i.line_type > 12), "t_frac=0 must draw no beads/travels");
        let ret0 = s0.iter().filter(|i| i.line_type == crate::nozzle::RETICLE_LINE_TYPE).count();
        assert_eq!(ret0, 2 * (crate::nozzle::RETICLE_SEGS + 2) as usize);

        // 2. t_frac = 0.0 on li = 1: no home reticle (1 set of reticles)
        let s1 = suffix_instances(&m, 1, 0.0, &heat);
        let ret1 = s1.iter().filter(|i| i.line_type == crate::nozzle::RETICLE_LINE_TYPE).count();
        assert_eq!(ret1, (crate::nozzle::RETICLE_SEGS + 2) as usize);

        // 3. t_frac = 1.0 on non-final layer li = 0: steps into layers[1].t0 <= t -> (0, 0.0)
        let s0_end = suffix_instances(&m, 0, 1.0, &heat);
        assert_same_instances(&s0, &s0_end);

        // 4. t_frac = 1.0 on final non-empty layer (single-layer model): draws entire layer
        let single = Model {
            name: "single".into(),
            layers: vec![m.layers[0].clone()],
            total_dur: m.layers[0].dur(),
            bbox_min: m.bbox_min,
            bbox_max: m.bbox_max,
        };
        let s_final = suffix_instances(&single, 0, 1.0, &heat);
        let tip_final = s_final
            .iter()
            .find(|i| i.line_type == crate::nozzle::NOZZLE_LINE_TYPE)
            .expect("nozzle")
            .start_pos;
        // Last seg in layer 0 is zero-length [5,5]->[5,5]
        assert!((tip_final[0] - 5.0).abs() < 1e-5 && (tip_final[1] - 5.0).abs() < 1e-5);
        // Should include bead 0 ([0,0]->[10,0]) and travel 1 ([10,0]->[10,10])
        assert!(s_final.iter().any(|i| i.line_type == 1));
        assert!(s_final.iter().any(|i| i.line_type == 0));

        // 5. Empty layer (li = 2 in multi_layer_model): returns empty Vec (even on empty li=0 model)
        assert!(suffix_instances(&m, 2, 0.5, &heat).is_empty());
        let empty_m = Model {
            name: "empty0".into(),
            layers: vec![Layer { z: 0.2, segs: vec![], t0: 0.0 }],
            total_dur: 0.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [0.0, 0.0],
        };
        assert!(suffix_instances(&empty_m, 0, 0.5, &heat).is_empty());

        // 6. t_frac = 1.0 on li = 1 where layers[2] is empty: matches locate() returning frac = 1.0
        let s1_end = suffix_instances(&m, 1, 1.0, &heat);
        assert!(s1_end.iter().any(|i| i.line_type == 1));
        assert!(s1_end.iter().all(|i| i.start_pos.iter().chain(i.end_pos.iter()).all(|v| v.is_finite())));

        // 7. t_frac < 0.0, t_frac > 1.0, and t_frac = NaN stay finite and clamped
        assert_same_instances(&s0, &suffix_instances(&m, 0, -0.5, &heat));
        assert_same_instances(&s1, &suffix_instances(&m, 1, -0.5, &heat));
        assert_same_instances(&s0, &suffix_instances(&m, 0, f32::NAN, &heat));
        assert_same_instances(&s1, &suffix_instances(&m, 1, f32::NAN, &heat));
        assert_same_instances(&s_final, &suffix_instances(&single, 0, 2.5, &heat));

        // 8. Zero-duration layer followed by another layer: matches locate() stepping into layer 1
        let zero_seg = Seg {
            a: [0.0, 0.0],
            b: [10.0, 0.0],
            extrude: true,
            dur: 0.0,
            _line_reserved: 0,
            role: 1,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.0,
            pressure_mpa: 0.0,
            width_mm: 0.42,
            height_mm: 0.2,
        };
        let mut normal_seg = zero_seg.clone();
        normal_seg.dur = 1.0;
        let zm = Model {
            name: "zlayer".into(),
            layers: vec![
                Layer { z: 0.2, segs: vec![zero_seg], t0: 0.0 },
                Layer { z: 0.4, segs: vec![normal_seg], t0: 0.0 },
            ],
            total_dur: 1.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [10.0, 0.0],
        };
        let sz = suffix_instances(&zm, 0, 0.5, &heat);
        assert!(sz.iter().all(|i| i.line_type > 12), "zero-dur layer steps to layer 1 seg0 at frac 0.0");
    }

    #[test]
    fn prefix_instances_mixed_lod_hero_and_empty_model() {
        let heat = HeatSpec::role();
        let empty = Model::default();
        let p_empty = prefix_instances(&empty, 0, &heat);
        let plate_len = plate_instances(&empty).len();
        assert!(p_empty.lod.is_empty());
        assert_eq!(p_empty.hero.len(), plate_len);

        let mk = |extrude: bool, role: u32, a: [f32; 2], b: [f32; 2]| Seg {
            a,
            b,
            extrude,
            dur: 0.5,
            _line_reserved: 0,
            role,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.0,
            pressure_mpa: 0.0,
            width_mm: 0.42,
            height_mm: 0.2,
        };
        let m = Model {
            name: "mix".into(),
            layers: vec![
                Layer {
                    z: 0.2,
                    segs: vec![
                        mk(true, 1, [0., 0.], [5., 0.]),   // outer -> hero
                        mk(true, 2, [5., 0.], [10., 0.]),  // inner -> lod
                        mk(true, 4, [10., 0.], [10., 5.]), // infill -> lod
                        mk(true, 6, [10., 5.], [5., 5.]),  // support -> lod
                        mk(true, 12, [5., 5.], [0., 5.]),  // brick -> lod
                        mk(true, 5, [0., 5.], [0., 0.]),   // bridge -> hero
                        mk(false, 0, [0., 0.], [2., 2.]),  // travel -> hero
                    ],
                    t0: 0.0,
                },
                Layer {
                    z: 0.4,
                    segs: vec![mk(true, 1, [0., 0.], [1., 0.])],
                    t0: 3.5,
                },
            ],
            total_dur: 4.0,
            bbox_min: [0., 0.],
            bbox_max: [10., 5.],
        };
        let p = prefix_instances(&m, 1, &heat);
        assert_eq!(p.lod.len(), 4);
        assert_eq!(p.hero.len(), plate_len + 3);
    }

    #[test]
    fn pick_edge_cases_nan_masked_and_zero_length() {
        let m = make_model();
        let mut panel = panel_for(&m, 0, 0.5, (0., 0., 800., 600.), [1., 1., 1.], 0.5, &def_cam(), &HeatSpec::role());
        let mid = [5.0, 0.0, 0.2];
        let clip = crate::camera::mat4_transform_point(&panel.view_proj, mid);
        let (nx, ny) = (clip[0] / clip[3], clip[1] / clip[3]);

        // NaN / Inf NDC must miss cleanly
        assert!(pick(&panel, f32::NAN, ny).is_none());
        assert!(pick(&panel, nx, f32::NAN).is_none());
        assert!(pick(&panel, f32::INFINITY, 0.0).is_none());
        assert!(pick(&panel, 0.0, f32::NEG_INFINITY).is_none());

        // Masked-out role via feature_mask must not be pickable
        assert!(pick(&panel, nx, ny).is_some());
        panel.feature_mask &= !Panel::feature_bit(1);
        assert!(pick(&panel, nx, ny).is_none(), "masked role 1 must not be picked");

        // Degenerate zero-length instance: must not NaN/panic, and hits only near point
        let cam = def_cam();
        let vp = (0., 0., 800., 600.);
        let zero_inst = tessera_render::ToolpathSegmentInstance::new(
            [5.0, 5.0, 0.2],
            [5.0, 5.0, 0.2],
            1,
            0.42,
            0.42,
            0.2,
            0.2,
        );
        let z_panel = Panel {
            instances: vec![zero_inst],
            lod_count: 0,
            view_proj: cam.view_proj(800.0 / 600.0),
            camera_pos: cam.eye(),
            role_color: tint_palette([1.0, 1.0, 1.0]),
            color_mode: 0,
            feature_mask: Panel::FEATURE_MASK_ALL,
            render_flags: Panel::RENDER_FLAGS_DEFAULT,
            bg: [0.5, 0.5, 0.5, 1.0],
            viewport: vp,
        };
        let z_clip = crate::camera::mat4_transform_point(&z_panel.view_proj, [5.0, 5.0, 0.2]);
        let hit = pick(&z_panel, z_clip[0] / z_clip[3], z_clip[1] / z_clip[3]);
        assert!(hit.is_some(), "direct tap on zero-length bead should hit");
        let pt = hit.unwrap();
        assert!(pt.iter().all(|v| v.is_finite()));
        assert!((pt[0] - 5.0).abs() < 1e-4 && (pt[1] - 5.0).abs() < 1e-4);
    }

    #[test]
    fn shadow_cache_key_skips_unchanged_and_invalidates_on_scene_change() {
        let m = Model {
            name: "box.vir".into(),
            bbox_min: [80.0, 94.5],
            bbox_max: [140.0, 125.5],
            layers: vec![
                crate::model::Layer { z: 0.2, segs: vec![], t0: 0.0 },
                crate::model::Layer { z: 48.0, segs: vec![], t0: 1.0 },
            ],
            total_dur: 2.0,
        };
        // Full-model shadow bounds stay identical regardless of layer_idx or t_q.
        let s0 = PanelShadowSpec::from_model(0, Some(&m), 1, 10, 0);
        let s1 = PanelShadowSpec::from_model(0, Some(&m), 1, 200, 50_000);
        assert_eq!(s0.center, s1.center);
        assert_eq!(s0.half_extent, s1.half_extent);

        // -0.0 and +0.0 canonicalize to the same key; None/empty falls back cleanly.
        let mut s_neg = s0;
        s_neg.center[0] = -0.0;
        let mut s_pos = s0;
        s_pos.center[0] = 0.0;
        assert_eq!(
            ShadowCacheKey::build(&s_neg, Panel::FEATURE_MASK_ALL, 1, 100),
            ShadowCacheKey::build(&s_pos, Panel::FEATURE_MASK_ALL, 1, 100),
        );
        let empty = PanelShadowSpec::from_model(0, None, 0, 0, 0);
        assert_eq!(empty.half_extent, tessera_render::v2::SHADOW_DEFAULT_BOUNDS.1);

        let k0 = ShadowCacheKey::build(&s0, Panel::FEATURE_MASK_ALL, 2, 5000);
        assert!(should_rebuild_shadow(true, None, k0), "cold cache must build");
        assert!(!should_rebuild_shadow(false, None, k0), "disabled shadow skips pass");
        assert!(!should_rebuild_shadow(true, Some(k0), k0), "camera-only frame skips pass");

        // Changing mask, layer, model_gen, panel_slot, or index count forces rebuild.
        let k_mask = ShadowCacheKey::build(&s0, Panel::FEATURE_MASK_ALL ^ 2, 2, 5000);
        let k_layer = ShadowCacheKey::build(&s1, Panel::FEATURE_MASK_ALL, 2, 5000);
        let k_slot = ShadowCacheKey::build(&PanelShadowSpec::from_model(1, Some(&m), 1, 10, 0), Panel::FEATURE_MASK_ALL, 2, 5000);
        let k_gen = ShadowCacheKey::build(&PanelShadowSpec::from_model(0, Some(&m), 2, 10, 0), Panel::FEATURE_MASK_ALL, 2, 5000);
        let k_cnt = ShadowCacheKey::build(&s0, Panel::FEATURE_MASK_ALL, 2, 5006);
        for changed in [k_mask, k_layer, k_slot, k_gen, k_cnt] {
            assert!(should_rebuild_shadow(true, Some(k0), changed), "must rebuild on {changed:?}");
        }
    }

    #[test]
    fn gtao_cache_key_hits_on_static_frame_and_invalidates_on_any_visual_change() {
        let cam = crate::camera::OrbitCamera::default();
        let spec = PanelShadowSpec {
            panel_slot: 0,
            model_gen: 1,
            layer_min: 0,
            layer_idx: 120,
            t_q: 1000,
            center: [110.0, 110.0, 24.0],
            half_extent: 45.0,
        };
        let panel = GtaoPanelKeyInput {
            viewport: (0.0, 0.0, 960.0, 540.0),
            feature_mask: Panel::FEATURE_MASK_ALL,
            render_flags: Panel::RENDER_REALISTIC,
            instance_count: 1000,
            draw_count: 2,
            total_idx: 240_000,
            shadow_spec: Some(spec),
        };
        let base = hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 1, &[panel]);
        assert_eq!(
            base,
            hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 1, &[panel]),
            "identical static frame must hit GTAO cache"
        );

        // Camera orbit, zoom, target, and FOV changes must invalidate.
        let mut cam_yaw = cam.clone();
        cam_yaw.yaw_rad += 0.01;
        assert_ne!(base, hash_gtao_cache_inputs(&cam_yaw, 960, 540, false, 0, 0.114, 1, &[panel]));
        let mut cam_fov = cam.clone();
        cam_fov.set_fov_deg(60.0);
        assert_ne!(base, hash_gtao_cache_inputs(&cam_fov, 960, 540, false, 0, 0.114, 1, &[panel]));

        // Target size, perf tier, defects, bed_z, plate_count must invalidate.
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 1280, 720, false, 0, 0.114, 1, &[panel]));
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, true, 0, 0.114, 1, &[panel]));
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 12, 0.114, 1, &[panel]));
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.20, 1, &[panel]));
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 0, &[panel]));

        // Panel mask, layer, t_q, index count, and render mode must invalidate.
        let mut p_mask = panel;
        p_mask.feature_mask ^= 4;
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 1, &[p_mask]));
        let mut p_layer = panel;
        p_layer.shadow_spec.as_mut().unwrap().layer_idx = 121;
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 1, &[p_layer]));
        let mut p_mode = panel;
        p_mode.render_flags = 0;
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 1, &[p_mode]));
        let mut p_idx = panel;
        p_idx.total_idx += 6;
        assert_ne!(base, hash_gtao_cache_inputs(&cam, 960, 540, false, 0, 0.114, 1, &[p_idx]));
    }

    #[test]
    fn post_uniforms_dirty_bytes_match_cache_width_and_track_changes() {
        let a = tessera_render::v2::PostUniforms {
            vp_bounds: [0, 0, 960, 540],
            dof_params: [100.0, 0.0, 500.0, 0.0],
            depth_params: [0.5, 2000.0, 1.0, 0.0],
            vp_uv: [0.0, 0.0, 1.0 / 960.0, 1.0 / 540.0],
        };
        let b = a;
        let mut c = a;
        c.depth_params[2] = 1.2;
        let ba = bytemuck::bytes_of(&a);
        assert_eq!(ba.len(), POST_UBO_BYTES);
        assert_eq!(ba, bytemuck::bytes_of(&b));
        assert_ne!(ba, bytemuck::bytes_of(&c));
    }

    #[test]
    fn layer_range_filters_prefix_and_pt_beads() {
        let mut m = crate::model::Model::default();
        for i in 0..5 {
            m.layers.push(crate::model::Layer {
                z: (i + 1) as f32 * 0.2,
                t0: i as f32,
                segs: vec![crate::model::Seg {
                    a: [0.0, i as f32 * 2.0],
                    b: [10.0, i as f32 * 2.0],
                    extrude: true,
                    dur: 1.0,
                    _line_reserved: 0,
                    role: 1,
                    temp_c: 210.0,
                    fan_01: 1.0,
                    heal_dh: 0.8,
                    pressure_mpa: 10.0,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
            });
        }
        m.total_dur = 5.0;
        let heat = HeatSpec::role();
        let full = prefix_instances(&m, 4, &heat);
        let sliced = prefix_instances_range(&m, 2, 4, &heat);
        assert_eq!(full.hero.len() - sliced.hero.len(), 2, "layers 0..2 omitted from prefix");

        let mask = tessera_render::v2::PRINTED_ROLE_MASK;
        let full_beads = collect_model_pt_beads(&m, 4, 1.0, mask, 0.0, 0.0);
        let sliced_beads = collect_model_pt_beads_range(&m, 2, 4, 1.0, mask, 0.0, 0.0);
        assert_eq!(full_beads.len(), 5);
        assert_eq!(sliced_beads.len(), 3, "only layers 2..=4 present");
        assert!((sliced_beads[0].a_rxy[2] - 0.6).abs() < 1e-4);
    }

    #[test]
    fn auto_focus_updates_on_zoom_and_respects_layer_range() {
        let mut m = crate::model::Model::default();
        m.bbox_min = [0.0, 0.0];
        m.bbox_max = [20.0, 20.0];
        for i in 0..4 {
            m.layers.push(crate::model::Layer {
                z: (i + 1) as f32 * 0.5,
                t0: i as f32,
                segs: vec![crate::model::Seg {
                    a: [0.0, 10.0],
                    b: [20.0, 10.0],
                    extrude: true,
                    dur: 1.0,
                    _line_reserved: 0,
                    role: 1,
                    temp_c: 210.0,
                    fan_01: 1.0,
                    heal_dh: 0.8,
                    pressure_mpa: 10.0,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }],
            });
        }
        let mut cam = crate::camera::OrbitCamera::default();
        cam.target = [10.0, 10.0, 1.0];
        cam.yaw_rad = 0.0;
        cam.pitch_rad = 0.4;
        cam.dist_mm = 80.0;
        let mask = tessera_render::v2::PRINTED_ROLE_MASK;
        let mut pt = PtState::default();

        let changed1 = pt.sync(&cam, (1, 0, 3, 100_000, mask, 800, 600, 0));
        assert!(changed1);
        pt.auto_focus_mm = compute_auto_focus_mm_range(Some(&m), &cam, 0, 3, mask);
        let d_far = pt.focus_distance_mm(cam.dist_mm);
        assert!(d_far > 60.0 && d_far < 90.0, "expected focus near far eye distance, got {d_far}");

        // Zoom in: sync MUST return true, clear stale auto_focus_mm, and allow immediate refocus
        cam.dist_mm = 25.0;
        let changed2 = pt.sync(&cam, (1, 0, 3, 100_000, mask, 800, 600, 0));
        assert!(changed2);
        assert!(pt.auto_focus_mm.is_none(), "stale auto_focus_mm must be cleared on camera move");
        pt.auto_focus_mm = compute_auto_focus_mm_range(Some(&m), &cam, 0, 3, mask);
        let d_near = pt.focus_distance_mm(cam.dist_mm);
        assert!(d_near < 30.0 && d_near < d_far - 40.0, "expected closer focus after zoom, got {d_near}");

        // Static frame: sync returns false and preserves cached auto_focus_mm
        assert!(!pt.sync(&cam, (1, 0, 3, 100_000, mask, 800, 600, 0)));
        assert_eq!(pt.auto_focus_mm, Some(d_near));

        // Hiding bottom layers changes intersection distance to visible layers
        let af_upper = compute_auto_focus_mm_range(Some(&m), &cam, 2, 3, mask);
        assert!(af_upper.is_some());
    }
}
