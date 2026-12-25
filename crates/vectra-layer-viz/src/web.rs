//! wasm32 app shell: wgpu surface from `<canvas>`, file loading into 1-2
//! model slots, time-based playback state, per-frame panel render through
//! the shared `viz` module. All logic in Rust; the HTML is a boot shim.

use std::cell::RefCell;
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::model::{
    append_vir_layers, load_file, vir_layer_count, vir_layer_records, vir_prefix_layer_record,
    Layer, Model,
};
use tessera_export::vir_container::{open_prefix, VirReader};
use crate::viz::{self, Panel, PanelDraw, VizGpu};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn perf_now_ms() -> f64;
}

struct ModelSweptCache {
    model_gen: usize,
    layer_count: usize,
    heat_key: (u8, u32, u32),
    vb_hot: wgpu::Buffer,
    vb_cold: wgpu::Buffer,
    ib: wgpu::Buffer,
    /// `layer_idx_end[L]` = index count in `ib` covering all layers `0..=L`.
    layer_idx_end: Vec<u32>,
}

const SLOT_LRU_MAX: usize = 4;

struct CachedSlot {
    key: String,
    model: Model,
    model_swept: Option<ModelSweptCache>,
    model_gen: usize,
}

struct SuffixSweptCache {
    key: (usize, usize, u32, (u8, u32, u32)),
    vb_hot: wgpu::Buffer,
    vb_hot_cap_bytes: usize,
    vb_cold: wgpu::Buffer,
    vb_cold_cap_bytes: usize,
    ib: wgpu::Buffer,
    ib_cap_bytes: usize,
    idx_cnt: u32,
}

struct ModelDefectCache {
    key: (usize, usize, u32, u64),
    vb_hot: wgpu::Buffer,
    vb_cold: wgpu::Buffer,
    ib: wgpu::Buffer,
    layer_idx_end: Vec<u32>,
}

struct SuffixDefectCache {
    key: (usize, usize, u32, u32, u64),
    vb_hot: wgpu::Buffer,
    vb_cold: wgpu::Buffer,
    ib: wgpu::Buffer,
    vb_hot_cap_bytes: usize,
    vb_cold_cap_bytes: usize,
    ib_cap_bytes: usize,
    idx_cnt: u32,
}

struct App {
    gpu: VizGpu,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// Single-sample depth view, allocated ONLY when `aa` is `None` (1x MSAA).
    depth: Option<wgpu::TextureView>,
    // CLAIM-1006: MSAA color + depth views (`None` on 1x adapters).
    aa: Option<viz::AaTargets>,
    max_tex_dim: u32,
    models: [Option<Model>; 2],
    layer_min: usize,
    layer_idx: usize,
    t_frac: f32,
    playing: bool,
    speed: f32,
    layout_side: bool,
    bg_f: f32,
    /// Active visualization heatmap (viewer `data-mode` buttons +
    /// ambient/nozzle inputs). Baked per-instance at panel build; every
    /// setter that changes it must invalidate prefix+content caches.
    heat: viz::HeatSpec,
    /// Sidebar display state (CLAIM-1154): feature-visibility bitmask +
    /// render-effect flags. Uniform-only (re-uploaded per frame from the
    /// cached panel by `make_globals`) — setters render, never rebuild.
    feature_mask: u32,
    render_flags: u32,
    model_gen: usize,
    prefix_keys: [Option<(usize, usize, usize)>; 2],
    prefixes: [viz::Prefix; 2],
    /// Start index in `prefixes[slot]` that needs GPU upload on the next frame
    /// (0 = full upload, `usize::MAX` = resident prefix is already up to date).
    prefix_dirty_from: [usize; 2],
    content_keys: [Option<(usize, usize, usize, u32)>; 2],
    model_swept: [Option<ModelSweptCache>; 2],
    swept_cache: [Option<SuffixSweptCache>; 2],
    model_defects: [Option<ModelDefectCache>; 2],
    suffix_defects: [Option<SuffixDefectCache>; 2],
    panels: [Option<Panel>; 2],
    /// Lazily uploaded per-slot instance vertex buffer (only needed for the
    /// 1px line-preview or octagon fallback when swept buffers aren't drawn).
    inst_bufs: [Option<wgpu::Buffer>; 2],
    inst_caps: [usize; 2],
    inst_dirty_from: [usize; 2],
    globals_bufs: [Option<wgpu::Buffer>; 2],
    globals_bgs: [Option<wgpu::BindGroup>; 2],
    /// Phone-probe clear override (`?clear=`): replaces the pipeline clear
    /// color in `render` so present vs content faults discriminate by eye.
    /// `None` (default) keeps each pipeline's own clear.
    clear_override: Option<[f32; 3]>,
    /// Bounded LRU of already-parsed models + pre-swept GPU buffers for <5ms mode switches.
    slot_lru: Vec<CachedSlot>,
    active_slot_key: [Option<String>; 2],
    /// Just-in-time pre-`rAF` frame pacer & per-workload CPU/GPU timing model.
    pacer: crate::pacing::FramePacer,
    target_hz: f64,
    next_render_is_gesture: bool,
    /// Cached primary-model scene bounds (model_gen, bed_z, center, rad, shadow_he)
    /// so `viz_pt_step` does zero CPU bbox/shadow-bound recomputation per tile.
    pt_bounds_cache: Option<(usize, f32, [f32; 3], f32, f32)>,
}

fn park_active_slot(app: &mut App, slot: usize) {
    let Some(key) = app.active_slot_key[slot].take() else {
        return;
    };
    let Some(model) = app.models[slot].take() else {
        return;
    };
    let model_swept = app.model_swept[slot].take();
    let model_gen = app.model_gen;
    if let Some(pos) = app.slot_lru.iter().position(|e| e.key == key) {
        app.slot_lru.remove(pos);
    }
    app.slot_lru.push(CachedSlot {
        key,
        model,
        model_swept,
        model_gen,
    });
    while app.slot_lru.len() > SLOT_LRU_MAX {
        app.slot_lru.remove(0);
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static GPU_DONE_CB: RefCell<Option<js_sys::Function>> = const { RefCell::new(None) };
    /// CLAIM-1128: chunked `.vir` load state. `bytes` is an owned copy of
    /// the fetched container; parsed layers are appended directly onto
    /// `app.models[slot]` so chunked loading stays O(N) instead of O(N^2).
    static PENDING_VIR: RefCell<Option<PendingVir>> = const { RefCell::new(None) };
    /// CLAIM-1136: streaming `.vir` load state. `bytes` is the download so
    /// far; `next` counts prefix-parsed layers, `total` is known once the
    /// offset table lands, `prev_z_mm` is the running elevation for bead
    /// widths. Parsed layers append straight onto the model (O(N) total).
    static PENDING_STREAM: RefCell<Option<PendingStream>> = const { RefCell::new(None) };
    static NEXT_GEN: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
}

struct PendingVir {
    gen: u32,
    slot: usize,
    bytes: Vec<u8>,
    next: u32,
    total: u32,
    /// Running elevation for bead widths across polls (z of layer
    /// `next - 1`, 0.0 before layer 0) — same role as the stream's.
    prev_z_mm: f32,
    /// Incrementally swept mesh buffers built per chunked poll so the final
    /// render never freezes the main thread sweeping all layers at once.
    heat_key: (u8, u32, u32),
    swept_hot: Vec<tessera_render::sweep::SweptVertexHot>,
    swept_cold: Vec<tessera_render::sweep::SweptVertexCold>,
    swept_indices: Vec<u32>,
    layer_idx_end: Vec<u32>,
}

fn build_model_swept_cache(
    gpu: &VizGpu,
    model_gen: usize,
    layer_count: usize,
    heat_key: (u8, u32, u32),
    all_hot: &[tessera_render::sweep::SweptVertexHot],
    all_cold: &[tessera_render::sweep::SweptVertexCold],
    all_indices: &[u32],
    layer_idx_end: Vec<u32>,
) -> ModelSweptCache {
    let vb_hot = viz::upload_buffer_chunked(
        &gpu.device,
        &gpu.queue,
        "swept-model-vb-hot",
        wgpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(all_hot),
    );
    let vb_cold = viz::upload_buffer_chunked(
        &gpu.device,
        &gpu.queue,
        "swept-model-vb-cold",
        wgpu::BufferUsages::VERTEX,
        bytemuck::cast_slice(all_cold),
    );
    let ib = viz::upload_buffer_chunked(
        &gpu.device,
        &gpu.queue,
        "swept-model-ib",
        wgpu::BufferUsages::INDEX,
        bytemuck::cast_slice(all_indices),
    );
    ModelSweptCache {
        model_gen,
        layer_count,
        heat_key,
        vb_hot,
        vb_cold,
        ib,
        layer_idx_end,
    }
}

fn sweep_layers_into(
    layers: &[Layer],
    heat: &viz::HeatSpec,
    all_hot: &mut Vec<tessera_render::sweep::SweptVertexHot>,
    all_cold: &mut Vec<tessera_render::sweep::SweptVertexCold>,
    all_indices: &mut Vec<u32>,
    layer_idx_end: &mut Vec<u32>,
) {
    let mut tmp_prefix = viz::Prefix::default();
    let mut sweep_scratch = tessera_render::sweep::SweepScratch::default();
    for layer in layers {
        tmp_prefix.lod.clear();
        tmp_prefix.hero.clear();
        viz::append_layer_instances(&mut tmp_prefix, core::slice::from_ref(layer), heat);
        // Emit outer walls (`hero`) before inner infill (`lod`) so Early-Z rejects
        // hidden interior beads on every layer with zero extra draw calls.
        for slice in [&tmp_prefix.hero[..], &tmp_prefix.lod[..]] {
            if slice.is_empty() {
                continue;
            }
            tessera_render::sweep::sweep_segments_into(
                slice,
                4,
                &mut sweep_scratch,
                all_hot,
                all_cold,
                all_indices,
            );
        }
        layer_idx_end.push(all_indices.len() as u32);
    }
}

struct PendingStream {
    gen: u32,
    slot: usize,
    bytes: Vec<u8>,
    next: u32,
    total: u32,
    prev_z_mm: f32,
}

fn report_gpu_error(msg: &str) {
    if let Some(win) = web_sys::window() {
        if let Ok(val) = js_sys::Reflect::get(&win, &JsValue::from_str("__onNativeGpuError")) {
            if let Some(func) = val.dyn_ref::<js_sys::Function>() {
                let _ = func.call1(&JsValue::NULL, &JsValue::from_str(msg));
                return;
            }
        }
        if let Ok(con) = js_sys::Reflect::get(&win, &JsValue::from_str("console")) {
            if let Ok(err_fn) = js_sys::Reflect::get(&con, &JsValue::from_str("error")) {
                if let Some(func) = err_fn.dyn_ref::<js_sys::Function>() {
                    let _ = func.call1(&con, &JsValue::from_str(msg));
                }
            }
        }
    }
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: tessera_render::v2::V2_DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn err(s: impl Into<String>) -> JsValue {
    JsValue::from_str(&s.into())
}

fn page_is_secure(win: &web_sys::Window) -> bool {
    js_sys::Reflect::get(win, &JsValue::from_str("isSecureContext"))
        .ok()
        .and_then(|v| v.as_bool())
        // Unknown (old browser without the flag): do not mis-accuse the URL;
        // the browser-support arm covers the rest.
        .unwrap_or(true)
}

fn canvas_by_id(id: &str) -> Result<HtmlCanvasElement, JsValue> {
    let w = web_sys::window().ok_or_else(|| err("no window"))?;
    let d = w.document().ok_or_else(|| err("no document"))?;
    d.get_element_by_id(id)
        .ok_or_else(|| err("no canvas"))?
        .dyn_into::<HtmlCanvasElement>()
        .map_err(|_| err("not a canvas"))
}

/// Per-slot tint, factored out of `build_panels` so picking rebuilds the
/// identical panel the tap was rendered with: neutral when single/shared,
/// red/blue in compare mode (furniture rows stay constant regardless —
/// see `tint_palette`).
fn slot_tint(app: &App, slot: usize) -> [f32; 3] {
    let shared = match (&app.models[0], &app.models[1]) {
        (Some(a), Some(b)) => a.name == b.name,
        _ => true,
    };
    match (slot, shared, app.models[1].is_some()) {
        (0, true, _) => [1.0, 1.0, 1.0],       // shared/single: neutral (true filament colors)
        (0, false, true) => [1.0, 0.25, 0.25], // left: red
        (_, false, true) => [0.25, 0.45, 1.0], // right: blue
        _ => [1.0, 1.0, 1.0],
    }
}

/// Per-slot viewport in device px, factored out of `build_panels` for the
/// same reason: a tap NDC is only meaningful against the panel viewport
/// (half-canvas in compare mode) it was rendered in.
fn slot_viewport(app: &App, slot: usize) -> Option<(f32, f32, f32, f32)> {
    let w = app.config.width.max(1) as f32;
    let h = app.config.height.max(1) as f32;
    match (&app.models[0], &app.models[1]) {
        (Some(_), Some(_)) if slot < 2 => Some(if app.layout_side {
            if slot == 0 { (0.0, 0.0, w / 2.0, h) } else { (w / 2.0, 0.0, w / 2.0, h) }
        } else if slot == 0 {
            (0.0, 0.0, w, h / 2.0)
        } else {
            (0.0, h / 2.0, w, h / 2.0)
        }),
        // CLAIM-1132: an empty slot still owns the full canvas (single
        // plate at boot, `begin`-cleared slot) — otherwise the empty
        // model below paints nothing and boot stays black.
        (_, None) if slot == 0 => Some((0.0, 0.0, w, h)),
        _ => None,
    }
}

fn ensure_slot_uniforms(app: &mut App, slot: usize) {
    if app.globals_bgs[slot].is_none() {
        let ub = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<tessera_render::Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let gb = app.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("g"),
            layout: &app.gpu.tube_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ub.as_entire_binding(),
            }],
        });
        app.globals_bufs[slot] = Some(ub);
        app.globals_bgs[slot] = Some(gb);
    }
}

/// Ensure `app.inst_bufs[slot]` holds `instances`, uploading only the dirty
/// tail when the existing buffer fits. Called lazily only for line-preview or
/// octagon-fallback frames so swept-tube playback skips unused ~10 MB uploads.
fn sync_inst_buf(
    gpu: &VizGpu,
    inst_buf: &mut Option<wgpu::Buffer>,
    inst_cap: &mut usize,
    dirty_from: &mut usize,
    instances: &[tessera_render::ToolpathSegmentInstance],
) -> Option<wgpu::Buffer> {
    let need = instances.len();
    if need == 0 {
        *dirty_from = usize::MAX;
        return None;
    }
    let stride = std::mem::size_of::<tessera_render::ToolpathSegmentInstance>();
    let fits = inst_buf.is_some() && *inst_cap >= need;
    if !fits {
        let cap = need.max(64).next_power_of_two();
        let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("panel-inst"),
            size: (cap * stride) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue
            .write_buffer(&buf, 0, bytemuck::cast_slice(instances));
        *inst_buf = Some(buf);
        *inst_cap = cap;
    } else if *dirty_from < need {
        if let Some(buf) = inst_buf.as_ref() {
            let start = *dirty_from;
            gpu.queue.write_buffer(
                buf,
                (start * stride) as u64,
                bytemuck::cast_slice(&instances[start..]),
            );
        }
    }
    *dirty_from = usize::MAX;
    inst_buf.clone()
}

fn realistic_active(app: &App) -> bool {
    (app.render_flags & Panel::RENDER_REALISTIC) != 0
        && (app.render_flags & Panel::RENDER_LINES) == 0
}

fn shared_stage_active(app: &App) -> bool {
    (app.render_flags & (Panel::RENDER_EDITOR | Panel::RENDER_REALISTIC)) != 0
}

fn build_panels(app: &mut App) -> (Vec<PanelDraw>, Vec<wgpu::BindGroup>) {
    let mut panels = Vec::new();
    let mut gbs = Vec::new();
    let empty = crate::model::Model::default();
    for slot in 0..2 {
        let vp = match slot_viewport(app, slot) {
            Some(v) => v,
            None => continue,
        };
        let tint = slot_tint(app, slot);
        ensure_slot_uniforms(app, slot);
        // V2 shares the v1 instance buffers (flat bead pipeline draws
        // them instead of PBR): no content skip, only the encoder differs.
        let m: &Model = match app.models[slot].as_ref() {
            Some(m) => m,
            None => &empty,
        };
        let lo_min = app.layer_min.min(app.layer_idx);
        let prefix_key = (app.model_gen, lo_min, app.layer_idx);
        let mut prefix_dirty_from = app.prefix_dirty_from[slot];
        if app.prefix_keys[slot] != Some(prefix_key) {
            // Incremental combine (playback forward): prefix(lo..li) = plate +
            // layers[lo..li], so stepping old -> new with same lo appends only
            // the delta layers instead of rebuilding O(all prior) pushes.
            let appended = match app.prefix_keys[slot] {
                Some((g, old_min, old_idx))
                    if g == app.model_gen && old_min == lo_min && app.layer_idx > old_idx =>
                {
                    let n = m.layers.len();
                    if n == 0 {
                        None
                    } else {
                        let old_li = old_idx.min(n.saturating_sub(1));
                        let new_li = app.layer_idx.min(n - 1);
                        if new_li > old_li {
                            viz::append_layer_instances(
                                &mut app.prefixes[slot],
                                &m.layers[old_li..new_li],
                                &app.heat,
                            );
                            app.prefix_keys[slot] = Some(prefix_key);
                            prefix_dirty_from = 0;
                            Some(())
                        } else {
                            None
                        }
                    }
                }
                _ => None,
            };
            if appended.is_none() {
                app.prefixes[slot] = viz::prefix_instances_range(m, lo_min, app.layer_idx, &app.heat);
                app.prefix_keys[slot] = Some(prefix_key);
                prefix_dirty_from = 0;
            }
        }
        let content_key = (app.model_gen, lo_min, app.layer_idx, app.t_frac.to_bits());
        if app.content_keys[slot] != Some(content_key)
            || app.panels[slot].is_none()
            || prefix_dirty_from != usize::MAX
        {
            let suffix = if m.layers.is_empty() {
                Vec::new()
            } else {
                viz::suffix_instances(m, app.layer_idx, app.t_frac, &app.heat)
            };
            let prefix_len = app.prefixes[slot].len();
            let prefix_rebuilt = prefix_dirty_from != usize::MAX;
            let mut p = match app.panels[slot].take() {
                Some(mut p)
                    if !prefix_rebuilt && p.instances.len() == prefix_len + suffix.len() =>
                {
                    viz::advance_playback(&mut p, app.prefixes[slot].lod.len(), prefix_len, &suffix);
                    p
                }
                _ => viz::assemble_panel(
                    &app.prefixes[slot],
                    &suffix,
                    vp,
                    tint,
                    app.bg_f,
                    &app.gpu.camera,
                    &app.heat,
                ),
            };
            viz::refresh_camera(&mut p, vp, &app.gpu.camera);
            p.bg = viz::panel_bg(tint, app.bg_f);
            // CLAIM-1154: stamp live display state (uniform-only toggle —
            // no instance rebuild; `make_globals` re-uploads below).
            p.feature_mask = app.feature_mask;
            p.render_flags = app.render_flags;
            let dirty_start = if prefix_rebuilt { prefix_dirty_from } else { prefix_len };
            app.inst_dirty_from[slot] = app.inst_dirty_from[slot].min(dirty_start);
            app.prefix_dirty_from[slot] = usize::MAX;
            app.panels[slot] = Some(p);
            app.content_keys[slot] = Some(content_key);
        } else {
            // Camera/bg/viewport-only frame: true O(1) in-place refresh —
            // zero Vec<ToolpathSegmentInstance> clones!
            let Some(p) = app.panels[slot].as_mut() else {
                continue;
            };
            viz::refresh_camera(p, vp, &app.gpu.camera);
            p.bg = viz::panel_bg(tint, app.bg_f);
            // CLAIM-1154: stamp live display state (uniform-only toggle —
            // no instance rebuild; `make_globals` re-uploads below).
            p.feature_mask = app.feature_mask;
            p.render_flags = app.render_flags;
        }
        let Some(p) = app.panels[slot].as_ref() else {
            continue;
        };
        let vp_rz = app.gpu.camera.v2_matrices(vp.2 / vp.3.max(1.0)).view_proj;
        let bed_z = if shared_stage_active(app) {
            viz::model_bed_z(app.models[slot].as_ref())
        } else {
            0.0
        };
        let mut globals = viz::make_v2_globals_with_bed(p, vp_rz, bed_z);
        if realistic_active(app) {
            globals.color_mode[3] = app.gpu.defects.shift_u16() as u32;
        }
        let (Some(gbuf), Some(gbg)) = (
            app.globals_bufs[slot].as_ref(),
            app.globals_bgs[slot].as_ref(),
        ) else {
            continue;
        };
        app.gpu.queue.write_buffer(
            gbuf,
            0,
            bytemuck::cast_slice(&[globals]),
        );
        panels.push(p.draw_spec());
        gbs.push(gbg.clone());
    }
    (panels, gbs)
}

/// Keep Tier 2A Fast Photo DoF and Tier 2B Studio PT lens focus synchronized
/// with the exact camera center-ray intersection against visible model layers.
fn sync_pt_and_focus(app: &mut App, tw: u32, th: u32, t_q: u32, printed_mask: u32) {
    let lo_min = app.layer_min.min(app.layer_idx);
    let sig = (
        app.model_gen,
        lo_min,
        app.layer_idx,
        t_q,
        printed_mask,
        tw,
        th,
        app.gpu.defects.cache_key(),
    );
    if app.gpu.pt.sync(&app.gpu.camera, sig) {
        let primary = app.models[0].as_ref().or(app.models[1].as_ref());
        app.gpu.pt.auto_focus_mm = viz::compute_auto_focus_mm_range(
            primary,
            &app.gpu.camera,
            lo_min,
            app.layer_idx,
            printed_mask,
        );
    }
}

fn notify_gpu_done(seq: u32) {
    let cb = GPU_DONE_CB.with(|c| c.borrow().clone());
    if let Some(f) = cb {
        let _ = f.call1(&JsValue::NULL, &JsValue::from(seq));
    }
}

fn track_gpu_submit(
    app: &mut App,
    start_ms: f64,
    submit_ms: f64,
    bucket: u8,
    pass_mask: u8,
    is_gesture: bool,
) {
    app.gpu.kick_gpu_timer_readback();
    let seq = app
        .pacer
        .record_submit(start_ms, submit_ms, app.target_hz, bucket, pass_mask, is_gesture);
    app.gpu.queue.on_submitted_work_done(move || {
        notify_gpu_done(seq);
    });
}

fn render(app: &mut App) -> Result<(), JsValue> {
    let start_ms = perf_now_ms();
    let frame = match app.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(tex)
        | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
            return Ok(())
        }
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            app.surface.configure(&app.gpu.device, &app.config);
            // Retry once in the same frame so foreground resume (`rePresentForeground`)
            // immediately repaints instead of leaving a freshly-cleared black canvas.
            match app.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(tex)
                | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
                _ => return Ok(()),
            }
        }
        wgpu::CurrentSurfaceTexture::Validation => return Err(err("surface validation")),
    };
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let (panels, gbs) = build_panels(app);
    if panels.is_empty() {
        return Ok(());
    }
    let mut enc = app
        .gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("enc") });
    let heat_key = (
        app.heat.mode,
        app.heat.amb_c.to_bits(),
        app.heat.noz_c.to_bits(),
    );
    let mut bufs: Vec<Option<wgpu::Buffer>> = Vec::with_capacity(panels.len());
    let mut swept_bufs: Vec<Vec<viz::SweptDraw>> = Vec::with_capacity(panels.len());
    let mut shadow_specs: Vec<viz::PanelShadowSpec> = Vec::with_capacity(panels.len());
    let realistic = realistic_active(app);
    let light_dir = tessera_render::v2::active_key_light_dir(realistic || shared_stage_active(app));
    let t_q = (app.t_frac.clamp(0.0, 1.0) * 100_000.0) as u32;
    if shared_stage_active(app) {
        let primary = app.models[0].as_ref().or(app.models[1].as_ref());
        let bed_z = viz::model_bed_z(primary);
        let (center, rad) = viz::model_scene_center_radius(primary, bed_z);
        app.gpu.set_realistic_scene(center, rad, bed_z, tessera_render::v2::REALISTIC_DEFAULT_FSTOP);
    }
    if realistic {
        let printed_mask = app.feature_mask & tessera_render::v2::PRINTED_ROLE_MASK;
        sync_pt_and_focus(app, app.config.width, app.config.height, t_q, printed_mask);
        if app.playing {
            app.gpu.pt.reset();
        }
    }
    let mut prior_draws: Vec<viz::SweptDraw> = Vec::new();
    let mut all_hot = Vec::new();
    let mut all_cold = Vec::new();
    let mut all_indices = Vec::new();
    for slot in 0..2 {
        if slot_viewport(app, slot).is_none() {
            continue;
        }
        let Some(p) = app.panels[slot].as_ref() else {
            continue;
        };
        if swept_bufs.len() >= panels.len() {
            break;
        }
        shadow_specs.push(viz::PanelShadowSpec::from_model_dir_range(
            slot as u8,
            app.models[slot].as_ref(),
            app.model_gen,
            app.layer_min.min(app.layer_idx),
            app.layer_idx,
            t_q,
            light_dir,
        ));
        if (p.render_flags & Panel::RENDER_LINES) != 0 {
            let pb = sync_inst_buf(
                &app.gpu,
                &mut app.inst_bufs[slot],
                &mut app.inst_caps[slot],
                &mut app.inst_dirty_from[slot],
                &p.instances,
            );
            bufs.push(pb);
            swept_bufs.push(Vec::new());
            continue;
        }
        let mut draws = Vec::with_capacity(2);
        // 1) Resident per-model swept buffer for frozen prior layers (0..li):
        //    built ONCE per (model_gen, heat) so layer scrubbing is O(1) draw!
        let top_down = app.gpu.camera.pitch_rad > 0.05;
        prior_draws.clear();
        let mut prior_drawn = false;
        if let Some(m) = app.models[slot].as_ref() {
            if !m.layers.is_empty() {
                let needs_build = match &app.model_swept[slot] {
                    Some(c) => {
                        c.model_gen != app.model_gen
                            || c.layer_count != m.layers.len()
                            || c.heat_key != heat_key
                    }
                    None => true,
                };
                if needs_build {
                    all_hot.clear();
                    all_cold.clear();
                    all_indices.clear();
                    let mut layer_idx_end = app.model_swept[slot]
                        .take()
                        .map(|c| {
                            let mut v = c.layer_idx_end;
                            v.clear();
                            v
                        })
                        .unwrap_or_else(|| Vec::with_capacity(m.layers.len()));
                    sweep_layers_into(
                        &m.layers,
                        &app.heat,
                        &mut all_hot,
                        &mut all_cold,
                        &mut all_indices,
                        &mut layer_idx_end,
                    );
                    app.model_swept[slot] = if !all_indices.is_empty() {
                        Some(build_model_swept_cache(
                            &app.gpu,
                            app.model_gen,
                            m.layers.len(),
                            heat_key,
                            &all_hot,
                            &all_cold,
                            &all_indices,
                            layer_idx_end,
                        ))
                    } else {
                        None
                    };
                }
                if let Some(cache) = &app.model_swept[slot] {
                    let li = app.layer_idx.min(m.layers.len().saturating_sub(1));
                    let lo = app.layer_min.min(li);
                    let prior_start = if lo > 0 {
                        cache.layer_idx_end.get(lo - 1).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    let prior_end = if li > 0 {
                        cache.layer_idx_end.get(li - 1).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    if prior_end > prior_start {
                        let span = li.saturating_sub(lo);
                        if top_down && span >= 8 {
                            // Draw up to 16 coarse slabs top-down so upper layers Early-Z reject lower ones.
                            const MAX_SLABS: usize = 16;
                            let step = span.div_ceil(MAX_SLABS).max(1);
                            let mut top = li;
                            while top > lo {
                                let bot = top.saturating_sub(step).max(lo);
                                let start = if bot > 0 { cache.layer_idx_end[bot - 1] } else { 0 };
                                let end = cache.layer_idx_end[top - 1];
                                if end > start {
                                    prior_draws.push(viz::SweptDraw {
                                        vb_hot: cache.vb_hot.clone(),
                                        vb_cold: cache.vb_cold.clone(),
                                        ib: cache.ib.clone(),
                                        start,
                                        end,
                                    });
                                }
                                top = bot;
                            }
                        } else {
                            prior_draws.push(viz::SweptDraw {
                                vb_hot: cache.vb_hot.clone(),
                                vb_cold: cache.vb_cold.clone(),
                                ib: cache.ib.clone(),
                                start: prior_start,
                                end: prior_end,
                            });
                        }
                    }
                    prior_drawn = true;
                }
            }
        }
        // 2) Active layer + nozzle/reticle suffix (only ~1 layer of segments!):
        //    Keyed by (model_gen, layer_idx, quantized t_frac, flags, heat_key) —
        //    never by raw Vec ptr/len, because intra-segment playback mutates the
        //    active bead endpoint and nozzle position in-place without changing len.
        //    Reuses pre-allocated COPY_DST GPU buffers to avoid per-frame allocs.
        let start = if prior_drawn {
            app.prefixes[slot].len().min(p.instances.len())
        } else {
            0
        };
        let suffix = &p.instances[start..];
        // `sweep_segments_to_mesh` does not read `render_flags` (smooth is
        // uniform-only in `swept_v2.wgsl`), so toggling Smooth keeps the cache.
        let suffix_key = (app.model_gen, app.layer_idx, t_q, heat_key);
        let hit_cnt = match &app.swept_cache[slot] {
            Some(c) if c.key == suffix_key => Some(c.idx_cnt),
            _ => None,
        };
        let mut suffix_draw: Option<viz::SweptDraw> = None;
        if let Some(cnt) = hit_cnt {
            if cnt > 0 {
                if let Some(c) = app.swept_cache[slot].as_ref() {
                    suffix_draw = Some(viz::SweptDraw { vb_hot: c.vb_hot.clone(), vb_cold: c.vb_cold.clone(), ib: c.ib.clone(), start: 0, end: cnt });
                }
            }
        } else {
            let (sv_hot, sv_cold, si) = tessera_render::sweep::sweep_segments_to_mesh(suffix, 6);
            if si.is_empty() {
                if let Some(c) = app.swept_cache[slot].as_mut() {
                    c.key = suffix_key;
                    c.idx_cnt = 0;
                }
            } else {
                let hot_bytes: &[u8] = bytemuck::cast_slice(&sv_hot);
                let cold_bytes: &[u8] = bytemuck::cast_slice(&sv_cold);
                let ib_bytes: &[u8] = bytemuck::cast_slice(&si);
                let cnt = si.len() as u32;
                let reuse_ok = match &app.swept_cache[slot] {
                    Some(c) => {
                        c.vb_hot_cap_bytes >= hot_bytes.len()
                            && c.vb_cold_cap_bytes >= cold_bytes.len()
                            && c.ib_cap_bytes >= ib_bytes.len()
                    }
                    None => false,
                };
                if reuse_ok {
                    let Some(c) = app.swept_cache[slot].as_mut() else {
                        continue;
                    };
                    app.gpu.queue.write_buffer(&c.vb_hot, 0, hot_bytes);
                    app.gpu.queue.write_buffer(&c.vb_cold, 0, cold_bytes);
                    app.gpu.queue.write_buffer(&c.ib, 0, ib_bytes);
                    c.key = suffix_key;
                    c.idx_cnt = cnt;
                    suffix_draw = Some(viz::SweptDraw {
                        vb_hot: c.vb_hot.clone(),
                        vb_cold: c.vb_cold.clone(),
                        ib: c.ib.clone(),
                        start: 0,
                        end: cnt,
                    });
                } else {
                    // Allocate with 1.5x headroom (4-byte aligned for COPY_BUFFER_ALIGNMENT)
                    // so growing layers during Play rarely reallocate.
                    let vb_hot_cap = crate::align_copy_buffer_size(hot_bytes.len(), 2048);
                    let vb_cold_cap = crate::align_copy_buffer_size(cold_bytes.len(), 2048);
                    let ib_cap = crate::align_copy_buffer_size(ib_bytes.len(), 2048);
                    let vb_hot = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("swept-suffix-vb-hot"),
                        size: vb_hot_cap as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    let vb_cold = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("swept-suffix-vb-cold"),
                        size: vb_cold_cap as u64,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    let ib = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("swept-suffix-ib"),
                        size: ib_cap as u64,
                        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    app.gpu.queue.write_buffer(&vb_hot, 0, hot_bytes);
                    app.gpu.queue.write_buffer(&vb_cold, 0, cold_bytes);
                    app.gpu.queue.write_buffer(&ib, 0, ib_bytes);
                    suffix_draw = Some(viz::SweptDraw {
                        vb_hot: vb_hot.clone(),
                        vb_cold: vb_cold.clone(),
                        ib: ib.clone(),
                        start: 0,
                        end: cnt,
                    });
                    app.swept_cache[slot] = Some(SuffixSweptCache {
                        key: suffix_key,
                        vb_hot,
                        vb_hot_cap_bytes: vb_hot_cap,
                        vb_cold,
                        vb_cold_cap_bytes: vb_cold_cap,
                        ib,
                        ib_cap_bytes: ib_cap,
                        idx_cnt: cnt,
                    });
                }
            }
        }
        if top_down {
            if let Some(sd) = suffix_draw {
                draws.push(sd);
            }
            draws.extend(prior_draws.drain(..));
        } else {
            draws.extend(prior_draws.drain(..));
            if let Some(sd) = suffix_draw {
                draws.push(sd);
            }
        }
        // 3) Render-mode-only 3D print oddities (stringing wisps, ooze blobs, Z-seam
        //    and wet-filament steam-pop zits). Zero work/memory when clean or in CAD.
        let def_geom_key = if realistic { app.gpu.defects.geom_key() } else { 0 };
        if def_geom_key != 0 {
            if let Some(m) = app.models[slot].as_ref().filter(|m| !m.layers.is_empty()) {
                let printed_mask = app.feature_mask & tessera_render::v2::PRINTED_ROLE_MASK;
                let bed_z = viz::model_bed_z(Some(m));
                let pkey = (app.model_gen, m.layers.len(), printed_mask, def_geom_key);
                if app.model_defects[slot].as_ref().is_none_or(|c| c.key != pkey) {
                    let (dv_hot, dv_cold, di, dend) = crate::defects::build_prefix_defects_swept(
                        m, printed_mask, bed_z, app.gpu.defects,
                    );
                    if !di.is_empty() {
                        let vb_hot = viz::upload_buffer_chunked(
                            &app.gpu.device, &app.gpu.queue, "defect-model-vb-hot",
                            wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&dv_hot),
                        );
                        let vb_cold = viz::upload_buffer_chunked(
                            &app.gpu.device, &app.gpu.queue, "defect-model-vb-cold",
                            wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&dv_cold),
                        );
                        let ib = viz::upload_buffer_chunked(
                            &app.gpu.device, &app.gpu.queue, "defect-model-ib",
                            wgpu::BufferUsages::INDEX, bytemuck::cast_slice(&di),
                        );
                        app.model_defects[slot] = Some(ModelDefectCache { key: pkey, vb_hot, vb_cold, ib, layer_idx_end: dend });
                    } else {
                        app.model_defects[slot] = None;
                    }
                }
                let li = app.layer_idx.min(m.layers.len() - 1);
                let lo = app.layer_min.min(li);
                if let Some(dc) = &app.model_defects[slot] {
                    let prior_start = if lo > 0 { dc.layer_idx_end.get(lo - 1).copied().unwrap_or(0) } else { 0 };
                    let prior_end = if li > 0 { dc.layer_idx_end.get(li - 1).copied().unwrap_or(0) } else { 0 };
                    if prior_end > prior_start {
                        draws.push(viz::SweptDraw {
                            vb_hot: dc.vb_hot.clone(),
                            vb_cold: dc.vb_cold.clone(),
                            ib: dc.ib.clone(),
                            start: prior_start,
                            end: prior_end,
                        });
                    }
                }
                let skey = (app.model_gen, li, t_q, printed_mask, def_geom_key);
                if let Some(sc) = app.suffix_defects[slot].as_ref().filter(|c| c.key == skey) {
                    if sc.idx_cnt > 0 {
                        draws.push(viz::SweptDraw {
                            vb_hot: sc.vb_hot.clone(),
                            vb_cold: sc.vb_cold.clone(),
                            ib: sc.ib.clone(),
                            start: 0,
                            end: sc.idx_cnt,
                        });
                    }
                } else {
                    let (sv_hot, sv_cold, si) = crate::defects::build_suffix_defects_swept(
                        m, li, app.t_frac, printed_mask, bed_z, app.gpu.defects,
                    );
                    if si.is_empty() {
                        if let Some(sc) = app.suffix_defects[slot].as_mut() {
                            sc.key = skey;
                            sc.idx_cnt = 0;
                        }
                    } else {
                        let hot_b: &[u8] = bytemuck::cast_slice(&sv_hot);
                        let cold_b: &[u8] = bytemuck::cast_slice(&sv_cold);
                        let ib_b: &[u8] = bytemuck::cast_slice(&si);
                        let cnt = si.len() as u32;
                        let reuse = app.suffix_defects[slot]
                            .as_ref()
                            .is_some_and(|c| {
                                c.vb_hot_cap_bytes >= hot_b.len()
                                    && c.vb_cold_cap_bytes >= cold_b.len()
                                    && c.ib_cap_bytes >= ib_b.len()
                            });
                        if reuse {
                            let Some(sc) = app.suffix_defects[slot].as_mut() else {
                                continue;
                            };
                            app.gpu.queue.write_buffer(&sc.vb_hot, 0, hot_b);
                            app.gpu.queue.write_buffer(&sc.vb_cold, 0, cold_b);
                            app.gpu.queue.write_buffer(&sc.ib, 0, ib_b);
                            sc.key = skey;
                            sc.idx_cnt = cnt;
                            draws.push(viz::SweptDraw {
                                vb_hot: sc.vb_hot.clone(),
                                vb_cold: sc.vb_cold.clone(),
                                ib: sc.ib.clone(),
                                start: 0,
                                end: cnt,
                            });
                        } else {
                            let vhc = crate::align_copy_buffer_size(hot_b.len(), 1024);
                            let vcc = crate::align_copy_buffer_size(cold_b.len(), 1024);
                            let ic = crate::align_copy_buffer_size(ib_b.len(), 1024);
                            let vb_hot = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("defect-suffix-vb-hot"),
                                size: vhc as u64,
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            });
                            let vb_cold = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("defect-suffix-vb-cold"),
                                size: vcc as u64,
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            });
                            let ib = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("defect-suffix-ib"),
                                size: ic as u64,
                                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                                mapped_at_creation: false,
                            });
                            app.gpu.queue.write_buffer(&vb_hot, 0, hot_b);
                            app.gpu.queue.write_buffer(&vb_cold, 0, cold_b);
                            app.gpu.queue.write_buffer(&ib, 0, ib_b);
                            draws.push(viz::SweptDraw {
                                vb_hot: vb_hot.clone(),
                                vb_cold: vb_cold.clone(),
                                ib: ib.clone(),
                                start: 0,
                                end: cnt,
                            });
                            app.suffix_defects[slot] = Some(SuffixDefectCache {
                                key: skey, vb_hot, vb_cold, ib, vb_hot_cap_bytes: vhc, vb_cold_cap_bytes: vcc, ib_cap_bytes: ic, idx_cnt: cnt,
                            });
                        }
                    }
                }
            }
        } else if app.model_defects[slot].is_some() || app.suffix_defects[slot].is_some() {
            app.model_defects[slot] = None;
            app.suffix_defects[slot] = None;
        }
        let pb = if draws.is_empty() {
            sync_inst_buf(
                &app.gpu,
                &mut app.inst_bufs[slot],
                &mut app.inst_caps[slot],
                &mut app.inst_dirty_from[slot],
                &p.instances,
            )
        } else {
            None
        };
        bufs.push(pb);
        swept_bufs.push(draws);
    }
    let aa = app.aa.as_ref().map(|t| (&t.color, &t.depth));
    let target_size = (app.config.width, app.config.height);
    viz::encode_v2_frame(
        &mut app.gpu,
        &mut enc,
        &view,
        target_size,
        app.depth.as_ref(),
        aa,
        &panels,
        &bufs,
        &swept_bufs,
        &shadow_specs,
        &gbs,
        app.clear_override,
    );
    app.gpu.queue.submit(Some(enc.finish()));
    let submit_ms = perf_now_ms();
    let lines = (app.render_flags & Panel::RENDER_LINES) != 0;
    let editor = !realistic && (app.render_flags & Panel::RENDER_EDITOR) != 0;
    let bucket = crate::pacing::bucket_for(
        realistic,
        editor,
        lines,
        app.gpu.perf_tier,
        !app.gpu.defects.is_clean(),
        app.gpu.last_shadow_rebuilt,
    );
    let is_gesture = core::mem::take(&mut app.next_render_is_gesture);
    track_gpu_submit(app, start_ms, submit_ms, bucket, app.gpu.last_pass_mask, is_gesture);
    app.gpu.queue.present(frame);
    Ok(())
}

fn hud(app: &App) -> String {
    let m = app.models.iter().flatten().next();
    match m {
        Some(m) if !m.layers.is_empty() => {
            let li = app.layer_idx.min(m.layers.len() - 1);
            let line = viz::current_line(m, li, app.t_frac);
            let pt_tag = if realistic_active(app) && app.gpu.pt.completed_spp > 0 {
                format!(" · PT {}/{}", app.gpu.pt.completed_spp, app.gpu.pt.max_spp)
            } else {
                String::new()
            };
            format!(
                "layer {}/{} · t={:.0}% · {} · {}{pt_tag}",
                li + 1,
                m.layers.len(),
                app.t_frac * 100.0,
                line.chars().take(120).collect::<String>(),
                // CLAIM-1124: negotiated MSAA level rides the HUD into
                // telemetry, so every frame states its own density.
                viz::msaa_tag(app.gpu.samples)
            )
        }
        _ => "no model loaded".to_string(),
    }
}

#[wasm_bindgen]
pub async fn viz_init_gpu(canvas_id: String, width: u32, height: u32) -> Result<String, JsValue> {
    std::panic::set_hook(Box::new(|info| {
        report_gpu_error(&format!("wasm panic: {info}"));
    }));
    let canvas = canvas_by_id(&canvas_id)?;
    let win = web_sys::window().ok_or_else(|| err("no window"))?;
    // Fail loud and early when the page cannot offer WebGPU at all (e.g. a
    // LAN IP instead of localhost: non-secure contexts have no navigator.gpu
    // and request_adapter would only answer NotFound). The page surfaces this
    // string in the status bar and HUD instead of a black canvas (CLAIM-988).
    let nav = win.navigator();
    let has_gpu =
        js_sys::Reflect::has(&nav, &JsValue::from_str("gpu")).unwrap_or(false);
    if !has_gpu {
        return Err(err(crate::webgpu_unavailable_help(page_is_secure(&win))));
    }
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::BROWSER_WEBGPU;
    let instance = wgpu::Instance::new(desc);
    // Request the WebGPU adapter BEFORE binding the canvas surface: on
    // BROWSER_WEBGPU, create_surface calls canvas.getContext('webgpu'), which
    // permanently locks the canvas context type even if request_adapter fails.
    // CLAIM-1003: hardware first, software fallback second (mirrors the
    // headless `main.rs` adapter_opts pattern). `force_fallback_adapter: true`
    // alone means "fallback ONLY": on a real phone GPU this forces the
    // SwiftShader software rasterizer — multi-second frames that the OS
    // kills mid-rotate as an ANR. Try the hardware adapter first, retry
    // with the fallback only when nothing else answers.
    let opts = |fallback: bool| wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: fallback,
        apply_limit_buckets: false,
    };
    let adapter = match instance.request_adapter(&opts(false)).await {
        Ok(a) => a,
        Err(_) => instance.request_adapter(&opts(true)).await.map_err(|e| {
            err(format!(
                "adapter: {e:?}; {}",
                crate::webgpu_unavailable_help(true)
            ))
        })?,
    };
    let surface = instance
        .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
        .map_err(|e| err(format!("surface: {e:?}")))?;
    let want_ts = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let make_dev_desc = |features| wgpu::DeviceDescriptor {
        label: Some("layer-viz"),
        required_features: features,
        required_limits: adapter.limits(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
        experimental_features: Default::default(),
    };
    let (device, queue) = if want_ts {
        match adapter
            .request_device(&make_dev_desc(wgpu::Features::TIMESTAMP_QUERY))
            .await
        {
            Ok(pair) => pair,
            Err(_) => adapter
                .request_device(&make_dev_desc(wgpu::Features::empty()))
                .await
                .map_err(|e| err(format!("device: {e:?}")))?,
        }
    } else {
        adapter
            .request_device(&make_dev_desc(wgpu::Features::empty()))
            .await
            .map_err(|e| err(format!("device: {e:?}")))?
    };
    device.on_uncaptured_error(Arc::new(|e| {
        report_gpu_error(&format!("wgpu uncaptured error: {e}"));
    }));
    device.set_device_lost_callback(|reason, msg| {
        report_gpu_error(&format!("wgpu device lost ({reason:?}): {msg}"));
        if let Some(win) = web_sys::window() {
            if let Ok(ev) = web_sys::Event::new("vectra-gpu-lost") {
                let _ = win.dispatch_event(&ev);
            }
        }
    });
    let max_tex_dim = device.limits().max_texture_dimension_2d.max(1);
    let caps = surface.get_capabilities(&adapter);
    // CLAIM-1006: prefer a NON-sRGB surface format. The shader owns the full
    // chain (linear math -> ACES -> explicit sRGB encode in-shader), so HW
    // sRGB encode on store would double-encode and wash everything out.
    // Headless already renders to Rgba8Unorm, keeping web/PPM byte-agreeing.
    let format = caps
        .formats
        .iter()
        .find(|f| !f.is_srgb())
        .copied()
        .unwrap_or(caps.formats[0]);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: width.clamp(1, max_tex_dim),
        height: height.clamp(1, max_tex_dim),
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 1,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        color_space: wgpu::SurfaceColorSpace::default(),
    };
    surface.configure(&device, &config);
    // CLAIM-1006: 4x MSAA when the surface format supports it; 1x otherwise
    // (WebGPU forbids sample_count=2). Only allocate 1x depth when aa is None.
    let samples = viz::pick_samples(&adapter, format);
    let hdr_samples = viz::pick_hdr_samples(&adapter);
    let aa = viz::create_aa_targets_with_depth(
        &device,
        format,
        tessera_render::v2::V2_DEPTH_FORMAT,
        config.width,
        config.height,
        samples,
    );
    let depth = if aa.is_none() {
        Some(create_depth_view(&device, config.width, config.height))
    } else {
        None
    };
    let gpu = viz::init_with_hdr_samples(device, queue, format, samples, hdr_samples);
    let has_ts = gpu.has_gpu_timestamps();
    APP.with(|c| {
        *c.borrow_mut() = Some(App {
            gpu,
            surface,
            config,
            depth,
            aa,
            max_tex_dim,
            models: [None, None],
            layer_min: 0,
            layer_idx: 0,
            t_frac: 0.0,
            playing: false,
            speed: 1.0,
            layout_side: true,
            bg_f: 0.02,
            heat: viz::HeatSpec::role(),
            feature_mask: viz::Panel::FEATURE_MASK_ALL,
            render_flags: viz::Panel::RENDER_FLAGS_DEFAULT | viz::Panel::RENDER_EDITOR,
            model_gen: 0,
            prefix_keys: [None, None],
            prefixes: [viz::Prefix::default(), viz::Prefix::default()],
            prefix_dirty_from: [usize::MAX, usize::MAX],
            content_keys: [None, None],
            model_swept: [None, None],
            swept_cache: [None, None],
            model_defects: [None, None],
            suffix_defects: [None, None],
            panels: [None, None],
            inst_bufs: [None, None],
            inst_caps: [0, 0],
            inst_dirty_from: [0, 0],
            globals_bufs: [None, None],
            globals_bgs: [None, None],
            clear_override: None,
            slot_lru: Vec::with_capacity(SLOT_LRU_MAX),
            active_slot_key: [None, None],
            pacer: crate::pacing::FramePacer::default(),
            target_hz: 60.0,
            next_render_is_gesture: false,
            pt_bounds_cache: None,
        })
    });
    if has_ts {
        Ok(format!("{format:?} (ts)"))
    } else {
        Ok(format!("{format:?}"))
    }
}

/// Shared tail for the chunked (`viz_load_slot_poll`) and streaming
/// (`viz_load_stream_push`/`finish`) loaders: append freshly-parsed [`Layer`]
/// records onto `slot`, park the playhead at the end of the newest layer,
/// repaint the partial plate, and report
/// `{layers,total_dur,loaded,total,done,hud}`. `done` only changes the
/// reported flag — pending-state cleanup stays with the caller, which owns
/// its generation counter. The monotonic fast path is the old inline poll
/// code verbatim (incremental GPU prefix append while Z runs bottom-up).
fn append_parsed_layers(
    app: &mut App,
    slot: usize,
    recs: Vec<Layer>,
    loaded: u32,
    total: u32,
    done: bool,
) -> Result<String, JsValue> {
    append_parsed_layers_with_swept(app, slot, recs, loaded, total, done, None)
}

fn append_parsed_layers_with_swept(
    app: &mut App,
    slot: usize,
    recs: Vec<Layer>,
    loaded: u32,
    total: u32,
    done: bool,
    pre_swept: Option<((u8, u32, u32), Vec<tessera_render::sweep::SweptVertexHot>, Vec<tessera_render::sweep::SweptVertexCold>, Vec<u32>, Vec<u32>)>,
) -> Result<String, JsValue> {
    let prev_layer_idx = app.layer_idx;
    let new_layer_idx = loaded.saturating_sub(1) as usize;
    let (n, dur, monotonic) = {
        let model = app.models[slot].get_or_insert_with(Model::default);
        let mono = append_vir_layers(model, recs);
        (model.layers.len(), model.total_dur, mono)
    };
    app.layer_min = 0;
    app.layer_idx = new_layer_idx;
    app.t_frac = 1.0;
    if monotonic
        && app.prefix_keys[slot] == Some((app.model_gen, 0, prev_layer_idx))
        && new_layer_idx >= prev_layer_idx
    {
        if let Some(model) = app.models[slot].as_ref() {
            let end = new_layer_idx.min(model.layers.len().saturating_sub(1));
            let start = prev_layer_idx.min(end);
            viz::append_layer_instances(&mut app.prefixes[slot], &model.layers[start..end], &app.heat);
        }
        app.prefix_keys[slot] = Some((app.model_gen, 0, new_layer_idx));
        app.prefix_dirty_from[slot] = 0;
    } else {
        app.model_gen = app.model_gen.wrapping_add(1);
        app.prefix_keys[slot] = None;
        app.prefix_dirty_from[slot] = 0;
    }
    // Defer ModelSweptCache GPU upload + final render until `done == true`
    // so chunked/streaming loads never do O(N^2) re-sweeps per chunk.
    // When chunked poll pre-swept every layer incrementally, upload those
    // buffers directly here so `render(app)` skips the monolithic CPU sweep.
    if done {
        if let Some((heat_key, all_hot, all_cold, all_indices, layer_idx_end)) = pre_swept {
            if !all_indices.is_empty() && layer_idx_end.len() == n {
                app.model_swept[slot] = Some(build_model_swept_cache(
                    &app.gpu,
                    app.model_gen,
                    n,
                    heat_key,
                    &all_hot,
                    &all_cold,
                    &all_indices,
                    layer_idx_end,
                ));
            }
        }
        render(app)?;
    }
    Ok(format!(
        "{{\"layers\":{n},\"total_dur\":{dur:.1},\"loaded\":{loaded},\"total\":{total},\"done\":{},\"hud\":\"{}\"}}",
        done as u8,
        hud(app)
    ))
}

#[wasm_bindgen]
pub fn viz_load_slot_begin(slot: u32, name: String, bytes: &[u8]) -> Result<String, JsValue> {
    // CLAIM-1128: chunked `.vir` load. Non-vir bytes (and tiny containers)
    // stay on the atomic path so gcode behavior is unchanged; vir bytes are
    // copied, the slot is cleared to the empty plate, and JS polls chunks.
    let is_vir = name.ends_with(".vir") || bytes.starts_with(b"VIRC");
    if !is_vir {
        return viz_load_slot(slot, name, bytes);
    }
    let total = vir_layer_count(bytes);
    if total == 0 {
        // Not a parseable container — run the atomic path so its real
        // error reaches JS instead of hanging on empty polls.
        return viz_load_slot(slot, name, bytes);
    }
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let slot = (slot as usize).min(app.models.len() - 1);
        app.models[slot] = Some(Model {
            name,
            ..Default::default()
        });
        app.model_swept[slot] = None;
        app.model_gen = app.model_gen.wrapping_add(1);
        app.prefix_keys[slot] = None;
        app.content_keys[slot] = None;
        app.prefix_dirty_from[slot] = 0;
        app.layer_min = 0;
        app.layer_idx = 0;
        app.t_frac = 0.0;
        render(app)?;
        let heat_key = (
            app.heat.mode,
            app.heat.amb_c.to_bits(),
            app.heat.noz_c.to_bits(),
        );
        let gen = NEXT_GEN.with(|g| {
            let gen = g.get();
            g.set(gen.wrapping_add(1));
            gen
        });
        PENDING_VIR.with(|p| {
            *p.borrow_mut() = Some(PendingVir {
                gen,
                slot,
                bytes: bytes.to_vec(),
                next: 0,
                total,
                prev_z_mm: 0.0,
                heat_key,
                swept_hot: Vec::new(),
                swept_cold: Vec::new(),
                swept_indices: Vec::new(),
                layer_idx_end: Vec::with_capacity(total as usize),
            })
        });
        // A superseded stream must not keep pushing into this slot.
        PENDING_STREAM.with(|p| *p.borrow_mut() = None);
        Ok(format!("{{\"layers\":0,\"total\":{total},\"done\":0,\"lid\":{gen},\"hud\":\"{}\"}}", hud(app)))
    })
}

#[wasm_bindgen]
pub fn viz_load_slot_poll(_slot: u32, chunk: u32, gen: u32) -> Result<String, JsValue> {
    // Parse one layer range, repaint the partial plate, yield back to JS.
    // Returns {done, loaded, total, layers, lid, hud} — or {stale:1} when a
    // newer `begin` superseded this loop (the old loop must stop silently).
    // Each poll parses at most `chunk` layers (clamped 1..64) so no single
    // call blocks the main thread for more than a few ms; JS schedules the
    // next poll with setTimeout(0) so DOM/3D stay alive between chunks.
    // Decode goes through the prefix path (same worker as streaming): no
    // full-container revalidation per poll, so polls stay O(chunk) instead
    // of O(file). Per-block CRC + per-packet verify still run on every
    // decoded block; the container footer CRC is checked once, on the
    // final poll, before anything reports done.
    let chunk = chunk.clamp(1, 64);
    let (gen_ok, next, total) = PENDING_VIR.with(|p| {
        p.borrow()
            .as_ref()
            .map(|pend| (gen == 0 || pend.gen == gen, pend.next, pend.total))
            .ok_or_else(|| err("no pending load"))
    })?;
    if !gen_ok {
        return Ok("{\"stale\":1}".to_string());
    }
    let end = (next + chunk).min(total);
    let (recs, prev_out) = PENDING_VIR.with(|p| -> Result<(Vec<Layer>, f32), JsValue> {
        let borrowed = p.borrow();
        let pend = borrowed.as_ref().ok_or_else(|| err("no pending load"))?;
        let prefix = open_prefix(&pend.bytes).map_err(|e| err(format!("vir prefix: {e:?}")))?;
        let mut recs = Vec::with_capacity((end - next) as usize);
        let mut prev = pend.prev_z_mm;
        for li in next..end {
            let (rec, np) = vir_prefix_layer_record(&prefix, li, prev).map_err(err)?;
            prev = np;
            recs.push(rec);
        }
        Ok((recs, prev))
    })?;
    let loaded = (next + recs.len() as u32).min(total);
    let done = loaded >= total;
    if done {
        // Sole full validation: rejects a corrupt tail instead of painting
        // it as a complete model.
        PENDING_VIR.with(|p| -> Result<(), JsValue> {
            let borrowed = p.borrow();
            let pend = borrowed.as_ref().ok_or_else(|| err("no pending load"))?;
            VirReader::open(&pend.bytes).map(|_| ()).map_err(|e| err(format!("vir finish: {e:?}")))
        })?;
    }
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        PENDING_VIR.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(pend) = p.as_mut() {
                if gen != 0 && pend.gen != gen {
                    return Ok("{\"stale\":1}".to_string());
                }
                let slot = pend.slot;
                pend.next = loaded;
                pend.prev_z_mm = prev_out;
                let cur_heat_key = (
                    app.heat.mode,
                    app.heat.amb_c.to_bits(),
                    app.heat.noz_c.to_bits(),
                );
                if pend.heat_key == cur_heat_key {
                    sweep_layers_into(
                        &recs,
                        &app.heat,
                        &mut pend.swept_hot,
                        &mut pend.swept_cold,
                        &mut pend.swept_indices,
                        &mut pend.layer_idx_end,
                    );
                } else {
                    // Heat mode changed mid-load; discard partial sweep so render() rebuilds cleanly.
                    pend.swept_hot.clear();
                    pend.swept_cold.clear();
                    pend.swept_indices.clear();
                    pend.layer_idx_end.clear();
                }
                let pre_swept = if done && pend.heat_key == cur_heat_key && !pend.swept_indices.is_empty() {
                    Some((
                        pend.heat_key,
                        core::mem::take(&mut pend.swept_hot),
                        core::mem::take(&mut pend.swept_cold),
                        core::mem::take(&mut pend.swept_indices),
                        core::mem::take(&mut pend.layer_idx_end),
                    ))
                } else {
                    None
                };
                let json = append_parsed_layers_with_swept(
                    app, slot, recs, loaded, total, done, pre_swept,
                )?;
                if done {
                    *p = None;
                }
                Ok(json)
            } else {
                Err(err("no pending load"))
            }
        })
    })
}

/// Begin a streaming `.vir` load: the slot clears to the empty plate
/// NOW (first paint is immediate), JS pumps network chunks through
/// [`viz_load_stream_push`] — layers paint bottom-up as their bytes land —
/// and seals with [`viz_load_stream_finish`] (footer CRC). Returns
/// `{layers:0,total:0,done:0,lid,hud}`; `total` stays 0 until the offset
/// table arrives. A newer `begin` (either loader) supersedes via `lid`.
#[wasm_bindgen]
pub fn viz_load_stream_begin(slot: u32, name: String) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let slot = (slot as usize).min(app.models.len() - 1);
        app.models[slot] = Some(Model {
            name,
            ..Default::default()
        });
        app.model_gen = app.model_gen.wrapping_add(1);
        app.prefix_keys[slot] = None;
        app.prefix_dirty_from[slot] = 0;
        app.layer_min = 0;
        app.layer_idx = 0;
        app.t_frac = 0.0;
        render(app)?;
        let gen = NEXT_GEN.with(|g| {
            let gen = g.get();
            g.set(gen.wrapping_add(1));
            gen
        });
        PENDING_STREAM.with(|p| {
            *p.borrow_mut() = Some(PendingStream {
                gen,
                slot,
                bytes: Vec::new(),
                next: 0,
                total: 0,
                prev_z_mm: 0.0,
            })
        });
        // A superseded chunked load must not keep appending into this slot.
        PENDING_VIR.with(|p| *p.borrow_mut() = None);
        Ok(format!("{{\"layers\":0,\"total\":0,\"done\":0,\"lid\":{gen},\"hud\":\"{}\"}}", hud(app)))
    })
}

/// Cap on layers parsed per push so one fat network chunk (1 MB ≈ 25 benchy
/// layers) never blocks the main thread; the next chunk — or `finish` —
/// resumes at `next` with the running elevation intact.
const STREAM_PUSH_MAX_LAYERS: u32 = 24;

/// Pump network bytes into the stream: append `chunk`, parse the newly
/// completed leading layers (at most [`STREAM_PUSH_MAX_LAYERS`]), repaint.
/// Returns the shared `{layers,total_dur,loaded,total,done:0,hud}` shape —
/// or `{stale:1}` when superseded. `Truncated` (header/table/first block
/// still in flight) is NOT an error: `loaded` simply holds until enough
/// bytes land. Any other parse error aborts the stream so a corrupt prefix
/// can never paint half a plate as final.
#[wasm_bindgen]
pub fn viz_load_stream_push(chunk: &[u8], gen: u32) -> Result<String, JsValue> {
    PENDING_STREAM.with(|p| -> Result<String, JsValue> {
        let mut pend = p.borrow_mut();
        let pend = pend.as_mut().ok_or_else(|| err("no pending stream"))?;
        if gen != 0 && pend.gen != gen {
            return Ok("{\"stale\":1}".to_string());
        }
        pend.bytes.extend_from_slice(chunk);
        Ok("".to_string())
    })?;
    let parsed = PENDING_STREAM.with(|p| {
        let borrowed = p.borrow();
        let pend = borrowed.as_ref().ok_or_else(|| err("no pending stream"))?;
        if gen != 0 && pend.gen != gen {
            return Ok(None);
        }
        let prefix = match open_prefix(&pend.bytes) {
            Ok(px) => px,
            Err(tessera_export::vir_container::VirError::Truncated) => {
                return Ok(Some((pend.next, pend.total, pend.prev_z_mm, Vec::new())))
            }
            Err(e) => return Err(err(format!("stream prefix: {e:?}"))),
        };
        let total = prefix.layer_count();
        let avail = prefix.available_layers().min(pend.next + STREAM_PUSH_MAX_LAYERS);
        let mut recs = Vec::new();
        let mut prev = pend.prev_z_mm;
        for li in pend.next..avail {
            let (rec, next_prev) = vir_prefix_layer_record(&prefix, li, prev).map_err(err)?;
            recs.push(rec);
            prev = next_prev;
        }
        Ok(Some((avail, total, prev, recs)))
    })?;
    let Some((avail, total, prev_z, recs)) = parsed else {
        return Ok("{\"stale\":1}".to_string());
    };
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        PENDING_STREAM.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(pend) = p.as_mut() {
                if gen != 0 && pend.gen != gen {
                    return Ok("{\"stale\":1}".to_string());
                }
                let slot = pend.slot;
                pend.next = avail;
                pend.total = total;
                pend.prev_z_mm = prev_z;
                append_parsed_layers(app, slot, recs, avail, total, false)
            } else {
                Err(err("no pending stream"))
            }
        })
    })
}

/// Seal the stream: full-container validation (footer magic + CRC) via
/// [`VirReader::open`] — the ONLY footer check, since prefixes can't have
/// one — then drain any layers the pushes didn't reach (same range path the
/// chunked loader uses; the seam elevation is exact because the range path
/// re-seeds `prev_z` from entry `next - 1`). Clears the pending state.
/// Returns `{layers,total_dur,loaded,total,done:1,hud}` — or `{stale:1}`.
#[wasm_bindgen]
pub fn viz_load_stream_finish(gen: u32) -> Result<String, JsValue> {
    let drained = PENDING_STREAM.with(|p| -> Result<Option<(u32, Vec<Layer>)>, JsValue> {
        let borrowed = p.borrow();
        let pend = borrowed.as_ref().ok_or_else(|| err("no pending stream"))?;
        if gen != 0 && pend.gen != gen {
            return Ok(None);
        }
        let reader = VirReader::open(&pend.bytes).map_err(|e| err(format!("stream finish: {e:?}")))?;
        let total = reader.layer_count();
        let recs = if pend.next < total {
            vir_layer_records(&pend.bytes, pend.next, total - pend.next).map_err(err)?
        } else {
            Vec::new()
        };
        Ok(Some((total, recs)))
    })?;
    let Some((total, recs)) = drained else {
        return Ok("{\"stale\":1}".to_string());
    };
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        PENDING_STREAM.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(pend) = p.as_mut() {
                if gen != 0 && pend.gen != gen {
                    return Ok("{\"stale\":1}".to_string());
                }
                let slot = pend.slot;
                *p = None;
                append_parsed_layers(app, slot, recs, total, total, true)
            } else {
                Err(err("no pending stream"))
            }
        })
    })
}

#[wasm_bindgen]
pub fn viz_load_slot_abort() -> Result<String, JsValue> {
    PENDING_VIR.with(|p| *p.borrow_mut() = None);
    PENDING_STREAM.with(|p| *p.borrow_mut() = None);
    Ok("aborted".to_string())
}

#[wasm_bindgen]
pub fn viz_load_slot(slot: u32, name: String, bytes: &[u8]) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let m = load_file(&name, bytes).map_err(err)?;
        let n = m.layers.len();
        let dur = m.total_dur;
        // SECURITY (RND-04): slot comes from JS — clamp instead of OOB panic.
        let slot = (slot as usize).min(app.models.len() - 1);
        park_active_slot(app, slot);
        app.models[slot] = Some(m);
        app.model_swept[slot] = None;
        // New bytes in the slot: never reuse the other file's instances.
        app.model_gen = app.model_gen.wrapping_add(1);
        app.prefix_keys[slot] = None;
        app.content_keys[slot] = None;
        app.layer_min = 0;
        app.layer_idx = 0;
        app.t_frac = 0.0;
        render(app)?;
        Ok(format!(
            "{{\"layers\":{n},\"total_dur\":{dur:.1},\"hud\":\"{}\"}}",
            hud(app)
        ))
    })
}

/// Tag the currently loaded model in `slot` with a build-versioned cache key
/// so switching away from it parks its parsed `Model` + pre-swept GPU buffers
/// in the WASM LRU for instant (<5 ms) return without re-parsing or re-sweeping.
#[wasm_bindgen]
pub fn viz_cache_tag_slot(slot: u32, key: String) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let slot = (slot as usize).min(app.models.len() - 1);
        if app.models[slot].is_some() && !key.is_empty() {
            app.active_slot_key[slot] = Some(key);
        }
        Ok(())
    })
}

/// Activate a previously parked model + pre-swept GPU buffer cache by key.
/// Preserves current layer index (clamped), intra-layer t_frac, and camera pose.
/// Returns `{"hit":true,"layers":N,"hud":"..."}` on hit or `{"hit":false}` on miss.
#[wasm_bindgen]
pub fn viz_cache_activate(slot: u32, key: String) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let slot = (slot as usize).min(app.models.len() - 1);
        if app.active_slot_key[slot].as_deref() == Some(key.as_str()) {
            if let Some(m) = app.models[slot].as_ref() {
                let n = m.layers.len();
                render(app)?;
                return Ok(format!(
                    "{{\"hit\":true,\"layers\":{n},\"hud\":\"{}\"}}",
                    hud(app)
                ));
            }
        }
        let Some(pos) = app.slot_lru.iter().position(|e| e.key == key) else {
            return Ok("{\"hit\":false}".to_string());
        };
        let cached = app.slot_lru.remove(pos);
        park_active_slot(app, slot);
        let n = cached.model.layers.len();
        app.models[slot] = Some(cached.model);
        app.model_swept[slot] = cached.model_swept;
        app.model_gen = cached.model_gen;
        app.active_slot_key[slot] = Some(cached.key);
        app.prefix_keys[slot] = None;
        app.content_keys[slot] = None;
        if n > 0 && app.layer_idx >= n {
            app.layer_idx = n - 1;
        }
        app.layer_min = app.layer_min.min(app.layer_idx);
        render(app)?;
        Ok(format!(
            "{{\"hit\":true,\"layers\":{n},\"hud\":\"{}\"}}",
            hud(app)
        ))
    })
}

/// Phone-probe clear override (`?clear=`): replaces the frame clear color
/// (both pipelines) so a present fault reads differently from a content
/// fault. Defaults stay untouched when never called. Re-renders immediately.
#[wasm_bindgen]
pub fn viz_debug_clear(r: f32, g: f32, b: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b_ = c.borrow_mut();
        let app = b_.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.clear_override = Some([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_renderer_v2(_on: bool) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        Ok(hud(app))
    })
}

/// Jump to layer `i` and intra-layer fraction `f` (`0..=1`, non-finite -> `0`)
/// in a single render + shadow-map update (avoids the double rebuild when a
/// layer slider or load updates both at once).
/// Set the visible layer range `[min_i, max_i]` and intra-layer fraction `f`
/// (`0..=1`, non-finite -> `0`) in a single render + shadow-map update.
#[wasm_bindgen]
pub fn viz_set_layer_range(min_i: u32, max_i: u32, f: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let max_u = max_i as usize;
        app.layer_min = (min_i as usize).min(max_u);
        app.layer_idx = max_u;
        app.t_frac = if f.is_finite() { f.clamp(0.0, 1.0) } else { 0.0 };
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_layer_frac(i: u32, f: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.layer_idx = i as usize;
        app.layer_min = app.layer_min.min(app.layer_idx);
        app.t_frac = if f.is_finite() { f.clamp(0.0, 1.0) } else { 0.0 };
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_layer(i: u32) -> Result<String, JsValue> {
    viz_set_layer_frac(i, 0.0)
}

#[wasm_bindgen]
pub fn viz_set_time_frac(f: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.t_frac = f.clamp(0.0, 1.0);
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_bg(f: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.bg_f = f.clamp(0.0, 1.0);
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_color_mode(mode: u32, amb_c: f32, noz_c: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.heat = viz::HeatSpec::wire(mode, amb_c, noz_c);
        app.gpu.defects.nozzle_temp_c = if noz_c.is_finite() { noz_c.clamp(150.0, 320.0) } else { 215.0 };
        // Heat is baked per instance, so the cached prefix/suffix/panel
        // (keyed without heat) are all stale: force full rebuild +
        // full GPU re-upload on the next frame of each live slot.
        app.prefix_keys = [None, None];
        app.prefix_dirty_from = [0, 0];
        app.content_keys = [None, None];
        render(app)?;
        Ok(hud(app))
    })
}

/// Feature-visibility bitmask (CLAIM-1154): bit N = `line_type` N drawn.
/// Uniform-only — the cached panel is stamped + re-rendered, no instance
/// rebuild (see the render-loop stamp). Never throws; out-of-range bits
/// simply match nothing / everything per `line_visible`.
#[wasm_bindgen]
pub fn viz_set_feature_mask(mask: u32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.feature_mask = mask;
        render(app)?;
        Ok(hud(app))
    })
}

/// Configure Render-mode-only print oddity simulation (0..=1 each; `retraction`
/// = 1.0 is properly tuned, 0.0 is disabled). Repaints only when Render is active.
#[wasm_bindgen]
pub fn viz_set_defects(
    stringing: f32,
    retraction: f32,
    moisture: f32,
    seam_zits: f32,
    ringing: f32,
    under_extrusion: f32,
) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let next = tessera_render::v2::DefectParams {
            stringing,
            retraction,
            moisture,
            seam_zits,
            ringing,
            under_extrusion,
            nozzle_temp_c: app.heat.noz_c,
        }
        .clamped();
        if app.gpu.defects.cache_key() != next.cache_key() {
            app.gpu.defects = next;
            if realistic_active(app) {
                render(app)?;
            }
        }
        Ok(hud(app))
    })
}

/// Set dynamic GPU performance tier (`0` = full, `1` = fast GTAO/PCF/DoF,
/// `2` = skip G-Buffer/GTAO, `3` = 0.68x internal scale + 1x MSAA). Does not
/// trigger an immediate render; takes effect on the next `viz_render_now` / `viz_tick`.
#[wasm_bindgen]
pub fn viz_set_perf_tier(tier: u8) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.perf_tier = tier.min(3);
        Ok(())
    })
}

/// Register the JS callback fired (with submission `seq: u32`) whenever
/// `queue.on_submitted_work_done` signals a completed GPU submission.
#[wasm_bindgen]
pub fn viz_set_gpu_done_cb(cb: Option<js_sys::Function>) {
    GPU_DONE_CB.with(|c| *c.borrow_mut() = cb);
}

/// Re-anchor the pacer's vsync phase from a `requestAnimationFrame(ts)` tick.
#[wasm_bindgen]
pub fn viz_anchor_vsync(raf_ts_ms: f64, now_ms: f64, hz: f64) {
    APP.with(|c| {
        if let Some(app) = c.borrow_mut().as_mut() {
            if hz.is_finite() && hz > 0.0 {
                app.target_hz = hz.clamp(30.0, 240.0);
            }
            app.pacer.anchor_vsync(raf_ts_ms, now_ms, app.target_hz);
        }
    });
}

/// Plan the delay (ms) before launching the next gesture-driven frame:
/// `-2` = GPU busy (wait for `on_submitted_work_done`), `-1` = wait for `rAF`,
/// `0` = render immediately now, `> 0` = `setTimeout` delay before next `rAF`.
#[wasm_bindgen]
pub fn viz_plan_gesture(now_ms: f64, hz: f64, from_raf: bool, has_raw_pointer: bool) -> f64 {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(app) = b.as_mut() else {
            return crate::pacing::WAIT_RAF;
        };
        if hz.is_finite() && hz > 0.0 {
            app.target_hz = hz.clamp(30.0, 240.0);
        }
        let realistic = realistic_active(app);
        let lines = (app.render_flags & Panel::RENDER_LINES) != 0;
        let editor = !realistic && (app.render_flags & Panel::RENDER_EDITOR) != 0;
        let bucket = crate::pacing::bucket_for(
            realistic,
            editor,
            lines,
            app.gpu.perf_tier,
            !app.gpu.defects.is_clean(),
            false,
        );
        app.pacer
            .plan_gesture_delay(now_ms, app.target_hz, bucket, from_raf, has_raw_pointer)
    })
}

/// Tag the immediately following `viz_render_now` as a gesture-paced submission.
#[wasm_bindgen]
pub fn viz_mark_next_gesture() {
    APP.with(|c| {
        if let Some(app) = c.borrow_mut().as_mut() {
            app.next_render_is_gesture = true;
        }
    });
}

/// True while a GPU submission is still in flight (auto-clears after 120 ms).
#[wasm_bindgen]
pub fn viz_gpu_busy(now_ms: f64) -> bool {
    APP.with(|c| {
        c.borrow_mut()
            .as_mut()
            .is_some_and(|app| app.pacer.is_gpu_busy(now_ms))
    })
}

/// Record GPU completion for `seq` and return compact timing + flush JSON.
#[wasm_bindgen]
pub fn viz_on_gpu_done(seq: u32, done_ms: f64, hz: f64) -> String {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(app) = b.as_mut() else {
            return "{\"matched\":0}".to_string();
        };
        if hz.is_finite() && hz > 0.0 {
            app.target_hz = hz.clamp(30.0, 240.0);
        }
        let rep = app.pacer.on_gpu_done(seq, done_ms, app.target_hz);
        let passes = app.gpu.pass_timings();
        let hz_u = if hz.is_finite() && hz >= 30.0 { hz.round() as u32 } else { 0 };
        let hud_str = app
            .pacer
            .format_hud(hz_u, app.gpu.perf_tier, realistic_active(app), &passes);
        format!(
            "{{\"matched\":{},\"bucket\":{},\"cpu\":{:.2},\"gpu\":{:.2},\"total\":{:.2},\"flush\":{},\"late\":{},\"hud\":\"{}\"}}",
            u8::from(rep.matched),
            rep.bucket,
            rep.cpu_ms,
            rep.gpu_ms,
            rep.total_ms,
            u8::from(rep.flush_dirty),
            u8::from(rep.late),
            hud_str,
        )
    })
}

/// Format the compact `#hud-perf` telemetry string (Hz, tier, GPU/CPU, lead, passes).
#[wasm_bindgen]
pub fn viz_perf_hud(hz: u32) -> String {
    APP.with(|c| {
        let b = c.borrow();
        let Some(app) = b.as_ref() else {
            return String::new();
        };
        let passes = app.gpu.pass_timings();
        app.pacer
            .format_hud(hz, app.gpu.perf_tier, realistic_active(app), &passes)
    })
}

/// Clear transient in-flight GPU pacing state (foreground restore / GPU lost).
#[wasm_bindgen]
pub fn viz_reset_pacer() {
    APP.with(|c| {
        if let Some(app) = c.borrow_mut().as_mut() {
            app.pacer.reset_transient();
            app.next_render_is_gesture = false;
        }
    });
}

/// Render-effect flags (CLAIM-1154): SMOOTH/DROOP/WAVE/LINES bits (see
/// `Panel::RENDER_*`). Uniform-only like the feature mask.
#[wasm_bindgen]
pub fn viz_set_render_flags(flags: u32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.render_flags = flags;
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_layout_side(side: bool) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.layout_side = side;
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_playing(p: bool) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        // Scrub/step/load park the playhead at the END of the shown layer
        // (`t_frac = 1.0`), so the first `viz_tick` would roll over and
        // playback would visibly start at the NEXT layer instead of the
        // current position. Rewind to the start of the current layer so
        // play begins where the user is looking. Mid-layer scrub states
        // (`t_frac < 1.0`) continue untouched.
        if p && app.t_frac >= 1.0 {
            app.t_frac = 0.0;
        }
        app.playing = p;
        Ok(())
    })
}

#[wasm_bindgen]
pub fn viz_set_speed(s: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.speed = s.max(0.1);
        Ok(())
    })
}

#[wasm_bindgen]
pub fn viz_resize(width: u32, height: u32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let (w, h) = (
            width.clamp(1, app.max_tex_dim),
            height.clamp(1, app.max_tex_dim),
        );
        // CLAIM-1003: ResizeObserver fires on every transient box change
        // during rotate (thousands of RO-loop callbacks observed in
        // client.log). Reconfiguring the surface + reallocating depth +
        // rebuilding every panel on identical dims stalls the tab into a
        // freeze. Same-size resize is a no-op (HUD still returned).
        if app.config.width == w && app.config.height == h {
            return Ok(hud(app));
        }
        app.config.width = w;
        app.config.height = h;
        app.surface.configure(&app.gpu.device, &app.config);
        app.aa = viz::create_aa_targets_with_depth(
            &app.gpu.device,
            app.config.format,
            tessera_render::v2::V2_DEPTH_FORMAT,
            w,
            h,
            app.gpu.samples,
        );
        app.depth = if app.aa.is_none() {
            Some(create_depth_view(&app.gpu.device, w, h))
        } else {
            None
        };
        render(app)?;
        Ok(hud(app))
    })
}

/// Called by the shim's rAF loop each frame with dt in seconds.
#[wasm_bindgen]
pub fn viz_tick(dt: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        if app.playing {
            if let Some(m) = app.models.iter().flatten().next() {
                if !m.layers.is_empty() {
                    let li = app.layer_idx.min(m.layers.len() - 1);
                    let ld = m.layers[li].dur().max(0.001);
                    app.t_frac += dt * app.speed / ld;
                    if app.t_frac >= 1.0 {
                        app.t_frac = 0.0;
                        app.layer_idx = if li + 1 == m.layers.len() {
                            app.layer_min.min(m.layers.len() - 1)
                        } else {
                            li + 1
                        };
                    }
                }
            }
        }
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_hud_text() -> String {
    APP.with(|c| {
        c.borrow()
            .as_ref()
            .map(hud)
            .unwrap_or_else(|| "no gpu".into())
    })
}

/// Set vertical camera lens FOV in degrees (`15..=75`), then repaint.
#[wasm_bindgen]
pub fn viz_set_fov(fov_deg: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera_set_fov(fov_deg);
        render(app)?;
        Ok(hud(app))
    })
}

/// Advance the Tier 2B progressive path tracer by one watchdog-safe tile when
/// Realistic Mode is active and settled (1 panel, not playing). Presents the
/// swapchain only when a full sample sweep completes; returns JSON
/// `{"active":0|1,"spp":N,"max_spp":M,"presented":0|1,"hud":"..."}`.
#[wasm_bindgen]
pub fn viz_pt_step() -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let max_spp = app.gpu.pt.max_spp;
        if !realistic_active(app) || app.gpu.perf_tier > 0 || app.playing || app.models[1].is_some() || app.models[0].is_none() {
            return Ok(format!(
                "{{\"active\":0,\"spp\":{},\"max_spp\":{max_spp},\"presented\":0,\"hud\":\"{}\"}}",
                app.gpu.pt.completed_spp,
                hud(app)
            ));
        }
        let (tw, th) = (app.config.width.max(1), app.config.height.max(1));
        let t_q = (app.t_frac.clamp(0.0, 1.0) * 100_000.0) as u32;
        let printed_mask = app.feature_mask & tessera_render::v2::PRINTED_ROLE_MASK;
        let (bed_z, center, rad, shadow_he) = match app.pt_bounds_cache {
            Some((gen, bz, c, r, she)) if gen == app.model_gen => (bz, c, r, she),
            _ => {
                let primary = app.models[0].as_ref();
                let bz = viz::model_bed_z(primary);
                let (c, r) = viz::model_scene_center_radius(primary, bz);
                let (_, she) = viz::model_shadow_bounds_dir(
                    primary,
                    tessera_render::v2::REALISTIC_KEY_LIGHT_DIR,
                );
                app.pt_bounds_cache = Some((app.model_gen, bz, c, r, she));
                (bz, c, r, she)
            }
        };
        if app.gpu.pt.tile_idx == 0 {
            app.gpu.set_realistic_scene(center, rad, bed_z, tessera_render::v2::REALISTIC_DEFAULT_FSTOP);
        }
        let lo_min = app.layer_min.min(app.layer_idx);
        sync_pt_and_focus(app, tw, th, t_q, printed_mask);
        if app.gpu.pt.completed_spp >= max_spp {
            return Ok(format!(
                "{{\"active\":0,\"spp\":{},\"max_spp\":{max_spp},\"presented\":0,\"hud\":\"{}\"}}",
                app.gpu.pt.completed_spp,
                hud(app)
            ));
        }
        let start_ms = perf_now_ms();
        if app.pacer.is_gpu_busy(start_ms) {
            return Ok(format!(
                "{{\"active\":1,\"spp\":{},\"max_spp\":{max_spp},\"presented\":0,\"hud\":\"\"}}",
                app.gpu.pt.completed_spp,
            ));
        }
        let defect_geom_key = app.gpu.defects.geom_key();
        let _tris = viz::ensure_pt_mesh_range(
            &mut app.gpu,
            (app.model_gen, lo_min, app.layer_idx, t_q, printed_mask, defect_geom_key),
            app.models[0].as_ref(),
            lo_min,
            app.layer_idx,
            app.t_frac,
            4,
        );
        let mut enc = app.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pt-step-enc"),
        });
        // Adapt GPU tile size at the start of each sample from live GPU timing:
        // larger single-dispatch tiles on fast GPUs cut JS<->WebGPU round-trips by 3-4x,
        // while slower mobile GPUs stay on safe 192-256px tiles to keep UI responsive.
        if app.gpu.pt.tile_idx == 0 {
            let last_ms = app.pacer.pt_tile_gpu_ms();
            app.gpu.pt.active_tile_size = if last_ms > 0.0 && last_ms < 2.2 {
                1024
            } else if last_ms > 0.0 && last_ms < 4.5 {
                512
            } else if last_ms > 0.0 && last_ms < 9.5 {
                384
            } else if last_ms > 18.0 {
                192
            } else {
                tessera_render::v2::REALISTIC_TILE_SIZE
            };
        }
        let tile_size = app.gpu.pt.active_tile_size;
        let finished_sample = viz::encode_pt_step(
            &mut app.gpu,
            &mut enc,
            tw,
            th,
            tile_size,
            shadow_he,
        );
        let mut presented = 0u8;
        if finished_sample {
            if let wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) = app.surface.get_current_texture()
            {
                let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
                let pd = PanelDraw {
                    viewport: (0.0, 0.0, tw as f32, th as f32),
                    instance_count: 1,
                    lod_count: 0,
                    render_flags: app.render_flags,
                    feature_mask: app.feature_mask,
                };
                viz::encode_realistic_post(&mut app.gpu, &mut enc, &view, tw, th, &[pd], true);
                app.gpu.queue.submit(Some(enc.finish()));
                track_gpu_submit(
                    app,
                    start_ms,
                    perf_now_ms(),
                    crate::pacing::BUCKET_PT_TILE,
                    crate::pacing::PASS_PT,
                    false,
                );
                app.gpu.queue.present(frame);
                presented = 1;
            } else {
                app.gpu.queue.submit(Some(enc.finish()));
                track_gpu_submit(
                    app,
                    start_ms,
                    perf_now_ms(),
                    crate::pacing::BUCKET_PT_TILE,
                    crate::pacing::PASS_PT,
                    false,
                );
            }
        } else {
            app.gpu.queue.submit(Some(enc.finish()));
            track_gpu_submit(
                app,
                start_ms,
                perf_now_ms(),
                crate::pacing::BUCKET_PT_TILE,
                crate::pacing::PASS_PT,
                false,
            );
        }
        let spp = app.gpu.pt.completed_spp;
        let active = u8::from(spp < max_spp);
        Ok(format!(
            "{{\"active\":{active},\"spp\":{spp},\"max_spp\":{max_spp},\"presented\":{presented},\"hud\":\"{}\"}}",
            hud(app)
        ))
    })
}

/// Orbit the camera by a pixel drag delta. Thin wrapper over
/// `VizGpu::camera_drag` (see `viz.rs`); the caller presents via `viz_render_now`.
#[wasm_bindgen]
pub fn viz_camera_drag(dx: f32, dy: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera_drag(dx, dy);
        Ok(())
    })
}

/// Zoom the camera (`delta > 0` zooms in). Thin wrapper over
/// `VizGpu::camera_zoom`; the caller presents via `viz_render_now`.
#[wasm_bindgen]
pub fn viz_camera_zoom(delta: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera_zoom(delta);
        Ok(())
    })
}

/// Screen-space pan. Thin wrapper over `VizGpu::camera_pan`;
/// the caller presents via `viz_render_now`.
#[wasm_bindgen]
pub fn viz_camera_pan(dx_px: f32, dy_px: f32, vh_px: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera_pan(dx_px, dy_px, vh_px);
        Ok(())
    })
}

/// Two-finger anchor pan, gesture side (see `OrbitCamera::pinch_begin`):
/// call on second-finger touchdown — and every 1<->2 finger-count
/// re-baseline — with the midpoint in NDC (y-up) + viewport aspect.
/// Never throws; a missed ray simply clears the anchor.
#[wasm_bindgen]
pub fn viz_camera_pinch_begin(nx: f32, ny: f32, aspect: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera.pinch_begin(nx, ny, aspect);
        Ok(())
    })
}

/// Glue step of the anchored two-finger gesture: re-seat the target so the
/// `viz_camera_pinch_begin` anchor stays under the current midpoint.
/// Call AFTER `viz_camera_zoom_by_ratio` each move so simultaneous zoom
/// and pan compose instead of fighting. The caller presents via
/// `viz_render_now`. Never throws.
#[wasm_bindgen]
pub fn viz_camera_pinch_move(nx: f32, ny: f32, aspect: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera.pinch_move(nx, ny, aspect);
        Ok(())
    })
}

/// Pinch zoom by a multiplicative distance ratio (`ratio < 1` zooms in).
/// Thin wrapper over `VizGpu::camera_zoom_by_ratio`; the two-finger gesture
/// in `viewer_native.js` passes `pow(lastSpread/spread, ZOOM_SPEED)` so a
/// finger spread converges on the midpoint exactly like the legacy
/// `THREE.TOUCH.DOLLY_PAN` path. The caller presents via `viz_render_now`.
#[wasm_bindgen]
pub fn viz_camera_zoom_by_ratio(ratio: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera.zoom_by_ratio(ratio);
        Ok(())
    })
}

/// Fit the orbit camera to the build plate, then render. The plate is the
/// stable frame (CLAIM-1132): boot (empty), chunked polls (partial model)
/// and done (full boat) all fit this identical volume, so the first paint
/// is already centered and later loads never jump. Off-bed models expand
/// the volume exactly like the plate chrome. Never throws.
#[wasm_bindgen]
pub fn viz_camera_fit() -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        let boxes: Vec<([f32; 2], [f32; 2])> =
            app.models.iter().flatten().map(|m| (m.bbox_min, m.bbox_max)).collect();
        let (min, max) = viz::plate_fit_bbox(&boxes);
        app.gpu.camera_fit_to_bbox(min, max);
        render(app)?;
        Ok(hud(app))
    })
}

/// Tap-to-pivot picking: rebuild `slot`'s panel on demand (same viewport +
/// tint the render path uses) and raycast the tap NDC against its beads.
/// Returns `"x,y,z"` (mm, 3dp) or `"null"` — never throws, so the shell
/// can call it straight from a tap handler and only retarget on a hit.
#[wasm_bindgen]
pub fn viz_pick(slot: u32, ndc_x: f32, ndc_y: f32) -> String {
    APP.with(|c| {
        let b = c.borrow();
        let app = match b.as_ref() {
            Some(a) => a,
            None => return "null".to_string(),
        };
        let m = match app.models.get(slot as usize).and_then(|o| o.as_ref()) {
            Some(m) => m,
            None => return "null".to_string(),
        };
        let vp = match slot_viewport(app, slot as usize) {
            Some(v) => v,
            None => return "null".to_string(),
        };
        let mut p = viz::panel_for(
            m,
            app.layer_idx,
            app.t_frac,
            vp,
            slot_tint(app, slot as usize),
            app.bg_f,
            &app.gpu.camera,
            &app.heat,
        );
        // CLAIM-1154: picking respects the visibility filter.
        p.feature_mask = app.feature_mask;
        p.render_flags = app.render_flags;
        match viz::pick(&p, ndc_x, ndc_y) {
            Some(pt) => format!("{:.3},{:.3},{:.3}", pt[0], pt[1], pt[2]),
            None => "null".to_string(),
        }
    })
}

/// Absolute view-direction preset in degrees (CLAIM-1154): sidebar camera
/// buttons call this, then `viz_camera_fit` (fit preserves yaw/pitch) and
/// `viz_render_now`. No render here — mirrors `viz_camera_drag`, so the
/// shell composes the present. Non-finite input is a no-op in `set_view`.
#[wasm_bindgen]
pub fn viz_camera_set_view(yaw_deg: f32, pitch_deg: f32) -> Result<(), JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.camera_set_view(yaw_deg, pitch_deg);
        Ok(())
    })
}

/// Retarget the orbit pivot (tap-to-pivot landing point), then render.
/// Non-finite input keeps the current target (HUD still returned).
#[wasm_bindgen]
pub fn viz_camera_set_target(x: f32, y: f32, z: f32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        if [x, y, z].iter().all(|v| v.is_finite()) {
            app.gpu.camera.target = [x, y, z];
        }
        render(app)?;
        Ok(hud(app))
    })
}

/// Single render + HUD text, so the self-written viewer can drive a camera
/// op and present immediately without waiting for the rAF `viz_tick`.
#[wasm_bindgen]
pub fn viz_render_now() -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        render(app)?;
        Ok(hud(app))
    })
}

/// Layer count of the first loaded model; 0 when no model (never throws).
#[wasm_bindgen]
pub fn viz_layer_count() -> u32 {
    APP.with(|c| {
        c.borrow()
            .as_ref()
            .and_then(|app| app.models.iter().flatten().next())
            .map(|m| m.layers.len() as u32)
            .unwrap_or(0)
    })
}


/// Enable or disable individual modular WGSL FDM print defects via bitmask.
#[wasm_bindgen]
pub fn viz_set_defect_flags(mask: u32) {
    APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(app) = guard.as_mut() else { return; };
        let mut d = *app.gpu.shader_defects();
        d.flags[0] = mask;
        app.gpu.set_shader_defects(d);
        let _ = render(app);
    });
}

/// Apply a named modular WGSL FDM print defect preset ("none", "wet_filament",
/// "warped_shift", "ringing_vfa", "stringing_overhang", "all_demo").
#[wasm_bindgen]
pub fn viz_set_defect_preset(name: &str) {
    APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(app) = guard.as_mut() else { return; };
        let (bmin, bmax) = if let Some(m) = app.models[0].as_ref() {
            let z_min = m.layers.first().map(|l| l.z).unwrap_or(0.0);
            let z_max = m.layers.last().map(|l| l.z).unwrap_or(40.0).max(z_min + 1.0);
            ([m.bbox_min[0], m.bbox_min[1], z_min], [m.bbox_max[0], m.bbox_max[1], z_max])
        } else {
            ([80.0, 80.0, 0.0], [140.0, 140.0, 48.0])
        };
        let d = tessera_render::defects::DefectUniforms::preset(name, bmin, bmax);
        app.gpu.set_shader_defects(d);
        let _ = render(app);
    });
}

/// Blend between procedural slider parameters (0.0) and .vir/physics telemetry (1.0).
#[wasm_bindgen]
pub fn viz_set_defect_telemetry_mix(mix: f32) {
    APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(app) = guard.as_mut() else { return; };
        let mut d = *app.gpu.shader_defects();
        d.baseline[2] = mix.clamp(0.0, 1.0);
        app.gpu.set_shader_defects(d);
        let _ = render(app);
    });
}

/// Read the active modular WGSL FDM print defect bitmask.
#[wasm_bindgen]
pub fn viz_get_defect_flags() -> u32 {
    APP.with(|cell| {
        let guard = cell.borrow();
        guard
            .as_ref()
            .map(|app| app.gpu.shader_defects().flags[0])
            .unwrap_or(0)
    })
}

/// Off-thread Web Worker entrypoint: parses a `.vir` file and builds the
/// analytic bead SAH BVH completely off the UI thread without touching WebGPU
/// or `APP`. Returns `[nodes_u8, beads_u8, bead_count, layer_count, parse_ms, bvh_ms]`
/// where `nodes_u8` and `beads_u8` own standalone `ArrayBuffer`s suitable for
/// zero-copy `postMessage(..., [nodes.buffer, beads.buffer])` transfer.
#[wasm_bindgen]
pub fn viz_worker_build_vir_bvh(bytes: &[u8], printed_mask: u32) -> Result<js_sys::Array, JsValue> {
    let t0 = perf_now_ms();
    let model = crate::model::load_vir("worker.vir", bytes).map_err(|e| err(&e))?;
    let t1 = perf_now_ms();
    let layer_count = model.layers.len() as u32;
    let mask = printed_mask & tessera_render::v2::PRINTED_ROLE_MASK;
    let raw_beads = if model.layers.is_empty() {
        Vec::new()
    } else {
        viz::collect_model_pt_beads(&model, model.layers.len() - 1, 1.0, mask, 0.0, 0.0)
    };
    let (nodes, beads) = tessera_render::bvh::build_bead_bvh(&raw_beads, 4);
    let t2 = perf_now_ms();
    let bead_count = beads.len() as u32;
    let nodes_u8 = js_sys::Uint8Array::from(bytemuck::cast_slice::<_, u8>(&nodes));
    let beads_u8 = js_sys::Uint8Array::from(bytemuck::cast_slice::<_, u8>(&beads));
    let out = js_sys::Array::new_with_length(6);
    out.set(0, nodes_u8.into());
    out.set(1, beads_u8.into());
    out.set(2, JsValue::from(bead_count));
    out.set(3, JsValue::from(layer_count));
    out.set(4, JsValue::from(t1 - t0));
    out.set(5, JsValue::from(t2 - t1));
    Ok(out)
}

/// Main-thread companion to `viz_worker_build_vir_bvh`: uploads pre-built
/// `BvhNode` and `PtBead` byte buffers directly into WebGPU storage buffers
/// for the full currently-loaded model (`layer_idx = last`, `t_q = 1000`),
/// eliminating the synchronous main-thread BVH build stall when entering Photo mode.
#[wasm_bindgen]
pub fn viz_upload_prebuilt_pt_bvh(
    nodes_bytes: &[u8],
    beads_bytes: &[u8],
    bead_count: u32,
    printed_mask: u32,
) -> Result<u32, JsValue> {
    APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let app = guard.as_mut().ok_or_else(|| err("gpu not init"))?;
        let Some(m) = app.models[0].as_ref().filter(|m| !m.layers.is_empty()) else {
            return Err(err("no model loaded"));
        };
        if app.gpu.defects.has_geometry() || app.gpu.defects.layer_shift() > 1e-4 {
            return Ok(0);
        }
        let last_layer = m.layers.len() - 1;
        let mask = printed_mask & tessera_render::v2::PRINTED_ROLE_MASK;
        let key = (app.model_gen, 0, last_layer, 1000u32, mask, app.gpu.defects.geom_key());
        if app.gpu.pt_mesh.as_ref().is_some_and(|pm| pm.key == key) {
            return Ok(bead_count);
        }
        viz::upload_prebuilt_pt_bvh(&mut app.gpu, key, nodes_bytes, beads_bytes, bead_count)
            .map_err(|e| err(e))
    })
}

/// Immediately re-blit the converged PT accumulation buffer to the WebGPU
/// swapchain so Compare Lab can synchronously capture a non-black PT frame
/// even when progressive accumulation has already reached target SPP.
/// Reset progressive path-tracer accumulation so the next `viz_render_now()`
/// renders a fresh Tier 2A Fast Photo raster frame instead of blitting cached PT.
#[wasm_bindgen]
pub fn viz_pt_reset() {
    APP.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(app) = guard.as_mut() {
                app.gpu.pt.reset();
            }
        }
    });
}

#[wasm_bindgen]
pub fn viz_pt_present_now() -> Result<u32, JsValue> {
    APP.with(|cell| {
        let mut guard = cell.borrow_mut();
        let app = guard.as_mut().ok_or_else(|| err("gpu not init"))?;
        let spp = app.gpu.pt.completed_spp;
        if spp == 0 {
            return Ok(0);
        }
        let (tw, th) = (app.config.width.max(1), app.config.height.max(1));
        if let wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) = app.surface.get_current_texture()
        {
            let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
            let mut enc = app.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pt-present-now-enc"),
            });
            let pd = PanelDraw {
                viewport: (0.0, 0.0, tw as f32, th as f32),
                instance_count: 1,
                lod_count: 0,
                render_flags: app.render_flags,
                feature_mask: app.feature_mask,
            };
            viz::encode_realistic_post(&mut app.gpu, &mut enc, &view, tw, th, &[pd], true);
            app.gpu.queue.submit(Some(enc.finish()));
            app.gpu.queue.present(frame);
        }
        Ok(spp)
    })
}

/// Off-thread Web Worker entrypoint: slices a binary/ASCII STL or 3MF byte
/// buffer completely client-side using the exact same `vectra_cli` /
/// `tessera_slicer` streaming pipeline as the local server, emitting JSON
/// progress lines to `on_progress` and returning
/// `[vir_u8, layer_count, packet_count, duration_s, filament_m, triangle_count, slice_ms]`.
///
/// The returned `Uint8Array` owns a standalone `ArrayBuffer` suitable for
/// zero-copy `postMessage(..., [vir.buffer])` transfer from `slicer_worker.js`.
#[wasm_bindgen]
pub fn viz_worker_slice_stl(
    stl_bytes: &[u8],
    intent: &str,
    on_progress: Option<js_sys::Function>,
) -> Result<js_sys::Array, JsValue> {
    let t0 = perf_now_ms();
    let effective_intent = if intent.trim().is_empty() {
        "fast prototype, structural"
    } else {
        intent
    };
    let mut cb = |line: &str| {
        if let Some(ref f) = on_progress {
            let _ = f.call1(&JsValue::NULL, &JsValue::from_str(line));
        }
    };
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job_streaming(
        stl_bytes,
        effective_intent,
        Some(&mut cb),
    )
    .map_err(|e| err(e))?;
    let vir_bytes = report.indexed_vir_container();
    let t1 = perf_now_ms();
    let vir_u8 = js_sys::Uint8Array::from(vir_bytes.as_slice());
    let out = js_sys::Array::new_with_length(7);
    out.set(0, vir_u8.into());
    out.set(1, JsValue::from(report.layer_count));
    out.set(2, JsValue::from(report.spline_packets.len() as u32));
    out.set(3, JsValue::from(report.estimate.total_time_s));
    out.set(4, JsValue::from(report.estimate.filament_length_mm / 1000.0));
    out.set(5, JsValue::from(report.triangle_count as u32));
    out.set(6, JsValue::from(t1 - t0));
    Ok(out)
}
