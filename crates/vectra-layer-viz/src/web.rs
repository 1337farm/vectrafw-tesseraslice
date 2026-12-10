//! wasm32 app shell: wgpu surface from `<canvas>`, file loading into 1-2
//! model slots, time-based playback state, per-frame panel render through
//! the shared `viz` module. All logic in Rust; the HTML is a boot shim.

use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::model::{assemble_vir_model, load_file, vir_layer_count, vir_layer_records, Layer, Model};
use crate::viz::{self, Panel, VizGpu};

struct App {
    gpu: VizGpu,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    // CLAIM-1006: MSAA color + depth views (`None` on adapters without
    // MULTISAMPLE_X4/X2 + RESOLVE). Re-created on every resize next to
    // `depth`; views keep their textures alive, no per-frame allocation.
    aa: Option<viz::AaTargets>,
    models: [Option<Model>; 2],
    layer_idx: usize,
    t_frac: f32,
    playing: bool,
    speed: f32,
    layout_side: bool,
    bg_f: f32,
    // CLAIM-1024 two-tier content cache (orbit/zoom + slider scrub fix).
    // `prefixes[slot]` (plate + fully-drawn prior layers) rebuilds only
    // when (model gen, layer) changes; the playhead suffix is one layer +
    // nozzle tubes. Content-same frames (orbit/zoom/pan) clone the cached
    // panel (one memcpy) + `refresh_camera` — no per-seg rebuild. Instance
    // buffers are capacity-tracked VERTEX|COPY_DST: rewritten in place when
    // they fit, reallocated only on growth. Never per-frame allocation on
    // the gesture path (the CLAIM-1003 software-GL ANR concern).
    // `content_keys[slot]` is the (gen, layer, t_frac) key the cached panel
    // + instance buffer were built from; `model_gen` bumps on every load so
    // replaced models never reuse a stale buffer.
    model_gen: usize,
    prefix_keys: [Option<(usize, usize)>; 2],
    prefixes: [Vec<tessera_render::ToolpathSegmentInstance>; 2],
    content_keys: [Option<(usize, usize, u32)>; 2],
    panels: [Option<Panel>; 2],
    inst_bufs: [Option<wgpu::Buffer>; 2],
    inst_caps: [usize; 2],
    globals_bufs: [Option<wgpu::Buffer>; 2],
    globals_bgs: [Option<wgpu::BindGroup>; 2],
    bgc_bufs: [Option<wgpu::Buffer>; 2],
    bg_bgs: [Option<wgpu::BindGroup>; 2],
}

thread_local! {
    static APP: RefCell<Option<App>> = RefCell::new(None);
    /// CLAIM-1128: chunked `.vir` load state. `bytes` is an owned copy of
    /// the fetched container (the JS-passed slice cannot outlive one
    /// wasm_bindgen call); `recs` accumulates per-range [`Layer`] records
    /// in file order. `slot` pins which panel the chunks belong to.
    static PENDING_VIR: RefCell<Option<PendingVir>> = RefCell::new(None);
    /// CLAIM-1128 audit: monotonic load id. Each `begin` bumps it; `poll`
    /// carries the id it was given and gets `stale:1` back when a newer
    /// load superseded it, so an older JS poll loop stops silently instead
    /// of stealing the new load's chunks (which used to surface as a bogus
    /// "Load failed: no pending load" on the file that actually won).
    static NEXT_GEN: std::cell::Cell<u32> = std::cell::Cell::new(1);
}

struct PendingVir {
    gen: u32,
    slot: usize,
    name: String,
    bytes: Vec<u8>,
    next: u32,
    total: u32,
    recs: Vec<Layer>,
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

fn build_panels(
    app: &mut App,
) -> (
    Vec<Panel>,
    Vec<wgpu::Buffer>,
    Vec<wgpu::BindGroup>,
    Vec<wgpu::BindGroup>,
) {
    // CLAIM-1024: content rebuilds only when (model gen, layer, playhead)
    // changes. Prefix (plate + prior layers) is cached per (gen, layer);
    // the suffix is one layer + nozzle. Camera/bg/viewport-only frames
    // clone the cached panel (one memcpy) and `refresh_camera` — the
    // per-seg `panel_for` rebuild that made every orbit/zoom/slider tick
    // O(whole stack) is gone. Uniform buffers + bind groups are created
    // once per slot and rewritten via `write_buffer` (COPY_DST) every
    // frame — no per-frame allocation on the gesture path. (wgpu handles
    // are Arc clones; returning them keeps `encode_frame`'s slice signature.)
    let mut panels = Vec::new();
    let mut bufs = Vec::new();
    let mut gbs = Vec::new();
    let mut bbs = Vec::new();
    // CLAIM-1132: the empty slot paints the bare plate (not nothing), so
    // boot's fitAndPresent shows a centered bed before any fetch resolves,
    // and `begin` clearing the slot never flashes black. `Model::default`
    // has an empty layer list, so prefix/suffix reduce to exactly the plate
    // chrome (pinned in viz tests). Hoisted: one zeroed struct per frame.
    let empty = crate::model::Model::default();
    for slot in 0..2 {
        let m: &Model = match app.models[slot].as_ref() {
            Some(m) => m,
            None => &empty,
        };
        let vp = match slot_viewport(app, slot) {
            Some(v) => v,
            None => continue,
        };
        let tint = slot_tint(app, slot);
        let prefix_key = (app.model_gen, app.layer_idx);
        let mut prefix_rebuilt = false;
        if app.prefix_keys[slot] != Some(prefix_key) {
            app.prefixes[slot] = viz::prefix_instances(m, app.layer_idx);
            app.prefix_keys[slot] = Some(prefix_key);
            prefix_rebuilt = true;
        }
        // CLAIM-1068: the instance buffer is a [prefix | suffix] pair. The
        // prefix (plate + every prior layer) is camera-invariant, so a
        // playback frame must rewrite ONLY the suffix region — the old
        // `content_key` included `t_frac`, which re-uploaded prefix+suffix
        // every frame (~1.16 MB/frame, ~70 MB/s at 60 fps on benchy depth).
        let content_key = (app.model_gen, app.layer_idx, app.t_frac.to_bits());
        if app.content_keys[slot] != Some(content_key) || app.panels[slot].is_none() {
            // CLAIM-1132: a layerless (empty/plate-only) model draws no
            // suffix — `suffix_instances` would `locate` in an empty layer
            // table. Plate-only prefix is exact (pinned in viz tests).
            let suffix = if m.layers.is_empty() {
                Vec::new()
            } else {
                viz::suffix_instances(m, app.layer_idx, app.t_frac)
            };
            // CLAIM-1068: reuse the cached panel's prefix (no memcpy of the
            // whole stack) — only the suffix head is replaced. A fresh
            // assemble is needed only when the prefix changed or no panel
            // exists yet.
            let prefix_len = app.prefixes[slot].len();
            let mut p = match app.panels[slot].take() {
                Some(mut p) if !prefix_rebuilt && p.instances.len() == prefix_len + suffix.len() => {
                    viz::advance_playback(&mut p, prefix_len, &suffix);
                    p
                }
                _ => viz::assemble_panel(
                    &app.prefixes[slot],
                    &suffix,
                    vp,
                    tint,
                    app.bg_f,
                    &app.gpu.camera,
                ),
            };
            // Playback frames reuse the cached prefix, so the camera/bg must
            // still be refreshed (assemble_panel does it on a full rebuild).
            viz::refresh_camera(&mut p, vp, &app.gpu.camera);
            p.bg = viz::panel_bg(tint, app.bg_f);
            // Capacity-tracked instance upload: rewrite in place when the
            // buffer fits, reallocate (doubling, 64-instance floor) only on
            // growth. The plate guarantees non-empty, so size-0 buffers
            // (illegal) never arise; the guard below is dead-code defense.
            let need = p.instances.len();
            let fits =
                app.inst_bufs[slot].is_some() && app.inst_caps[slot] >= need && need > 0;
            if !fits {
                let cap = need.max(64).next_power_of_two();
                let buf = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("panel-inst"),
                    size: (cap * std::mem::size_of::<tessera_render::ToolpathSegmentInstance>())
                        as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                app.gpu.queue.write_buffer(
                    &buf,
                    0,
                    bytemuck::cast_slice(&p.instances),
                );
                app.inst_bufs[slot] = Some(buf);
                app.inst_caps[slot] = cap;
            } else if prefix_rebuilt {
                // Prefix changed (new layer / new model): the whole buffer
                // is rewritten from the start.
                app.gpu.queue.write_buffer(
                    app.inst_bufs[slot].as_ref().expect("inst buf"),
                    0,
                    bytemuck::cast_slice(&p.instances),
                );
            } else {
                // Playback/scrub frame: only the suffix region changes, so
                // write it at its byte offset and leave the prefix resident.
                let stride = std::mem::size_of::<tessera_render::ToolpathSegmentInstance>();
                app.gpu.queue.write_buffer(
                    app.inst_bufs[slot].as_ref().expect("inst buf"),
                    (app.prefixes[slot].len() * stride) as u64,
                    bytemuck::cast_slice(&p.instances[app.prefixes[slot].len()..]),
                );
            }
            app.panels[slot] = Some(p);
            app.content_keys[slot] = Some(content_key);
        } else {
            // Camera/bg/viewport-only frame: O(1) refresh of the cloned
            // cached panel; the GPU instance buffer is untouched.
            let mut p = app.panels[slot].as_ref().expect("cached panel").clone();
            viz::refresh_camera(&mut p, vp, &app.gpu.camera);
            p.bg = viz::panel_bg(tint, app.bg_f);
            app.panels[slot] = Some(p);
        }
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
        if app.bg_bgs[slot].is_none() {
            let cb = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("bgc"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bb = app.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bg"),
                layout: &app.gpu.bg_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: cb.as_entire_binding(),
                }],
            });
            app.bgc_bufs[slot] = Some(cb);
            app.bg_bgs[slot] = Some(bb);
        }
        let p: &Panel = app.panels[slot].as_ref().expect("cached panel");
        app.gpu.queue.write_buffer(
            app.globals_bufs[slot].as_ref().expect("globals buf"),
            0,
            bytemuck::cast_slice(&[viz::make_globals(p)]),
        );
        app.gpu.queue.write_buffer(
            app.bgc_bufs[slot].as_ref().expect("bgc buf"),
            0,
            bytemuck::cast_slice(&[p.bg]),
        );
        panels.push(p.clone());
        bufs.push(app.inst_bufs[slot].as_ref().expect("inst buf").clone());
        gbs.push(app.globals_bgs[slot].as_ref().expect("globals bg").clone());
        bbs.push(app.bg_bgs[slot].as_ref().expect("bg bg").clone());
    }
    (panels, bufs, gbs, bbs)
}

fn render(app: &mut App) -> Result<(), JsValue> {
    let frame = match app.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(tex)
        | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
            return Ok(())
        }
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            app.surface.configure(&app.gpu.device, &app.config);
            return Ok(());
        }
        wgpu::CurrentSurfaceTexture::Validation => return Err(err("surface validation")),
    };
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let (panels, bufs, gbs, bbs) = build_panels(app);
    if panels.is_empty() {
        return Ok(());
    }
    let mut enc = app
        .gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("enc") });
    let aa = app.aa.as_ref().map(|t| (&t.color, &t.depth));
    if app.gpu.v2 {
        viz::encode_v2_frame(
            &app.gpu, &mut enc, &view, &app.depth, aa, &panels, &gbs,
        );
    } else {
        viz::encode_frame(
            &app.gpu, &mut enc, &view, &app.depth, aa, &panels, &bufs, &gbs, &bbs,
        );
    }
    app.gpu.queue.submit(Some(enc.finish()));
    app.gpu.queue.present(frame);
    Ok(())
}

fn hud(app: &App) -> String {
    let m = app.models.iter().flatten().next();
    match m {
        Some(m) if !m.layers.is_empty() => {
            let li = app.layer_idx.min(m.layers.len() - 1);
            let line = viz::current_line(m, li, app.t_frac);
            format!(
                "layer {}/{} · t={:.0}% · {} · {}",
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
        power_preference: wgpu::PowerPreference::LowPower,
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
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("layer-viz"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
            experimental_features: Default::default(),
        })
        .await
        .map_err(|e| err(format!("device: {e:?}")))?;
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
        width: width.max(1),
        height: height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        color_space: wgpu::SurfaceColorSpace::default(),
    };
    surface.configure(&device, &config);
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: config.width,
            height: config.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24Plus,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    // CLAIM-1006: 4x MSAA when the surface format supports it (single-sample
    // tubes were the aliasing source: thin beads + subpixel striations with
    // no coverage resolve). Falls back to 1x on software adapters.
    let samples = viz::pick_samples(&adapter, format);
    let aa = viz::create_aa_targets(&device, format, config.width, config.height, samples);
    let gpu = viz::init(device, queue, format, samples);
    APP.with(|c| {
        *c.borrow_mut() = Some(App {
            gpu,
            surface,
            config,
            depth: depth_view,
            aa,
            models: [None, None],
            layer_idx: 0,
            t_frac: 0.0,
            playing: false,
            speed: 1.0,
            layout_side: true,
            // CLAIM-1003: dark studio default. bg = 0.02 + tint*bg_f, so
            // 0.02 renders (10,10,13) against the legacy page 0x090c12
            // (9,12,18); the old 0.6 grey (158) washed the bed out and hid
            // the slate grid.
            bg_f: 0.02,
            model_gen: 0,
            prefix_keys: [None, None],
            prefixes: [Vec::new(), Vec::new()],
            content_keys: [None, None],
            panels: [None, None],
            inst_bufs: [None, None],
            inst_caps: [0, 0],
            globals_bufs: [None, None],
            globals_bgs: [None, None],
            bgc_bufs: [None, None],
            bg_bgs: [None, None],
        })
    });
    Ok(format!("{format:?}"))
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
        app.models[slot] = None;
        app.model_gen = app.model_gen.wrapping_add(1);
        app.layer_idx = 0;
        app.t_frac = 0.0;
        render(app)?;
        let gen = NEXT_GEN.with(|g| {
            let gen = g.get();
            g.set(gen.wrapping_add(1));
            gen
        });
        PENDING_VIR.with(|p| {
            *p.borrow_mut() = Some(PendingVir {
                gen,
                slot,
                name: name.clone(),
                bytes: bytes.to_vec(),
                next: 0,
                total,
                recs: Vec::with_capacity(total as usize),
            })
        });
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
    // Audit note: bytes are borrowed in a short scope and parsed AFTER the
    // borrow drops — the old code cloned the whole 8 MB container per poll.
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
    let recs = PENDING_VIR.with(|p| {
        let borrowed = p.borrow();
        let pend = borrowed.as_ref().ok_or_else(|| err("no pending load"))?;
        vir_layer_records(&pend.bytes, next, chunk).map_err(err)
    })?;
    let loaded = (next + recs.len() as u32).min(total);
    let done = loaded >= total;
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        PENDING_VIR.with(|p| {
            let mut p = p.borrow_mut();
            if let Some(pend) = p.as_mut() {
                if gen != 0 && pend.gen != gen {
                    return Ok("{\"stale\":1}".to_string());
                }
                let name = pend.name.clone();
                pend.recs.extend(recs);
                pend.next = loaded;
                // CLAIM-1132: ride the playhead on the top loaded layer so
                // each poll paints the growing stack (prefix draws every
                // layer below `layer_idx` fully, suffix finishes the top
                // one at t=1). The old code left layer_idx=0, so the whole
                // chunked load showed plate + layer 0 and the boat popped
                // in only at done. `done` syncs the HUD to max anyway.
                app.layer_idx = loaded.saturating_sub(1) as usize;
                app.t_frac = 1.0;
                let slot = pend.slot;
                let model = assemble_vir_model(&name, pend.recs.clone());
                let n = model.layers.len();
                let dur = model.total_dur;
                app.models[slot] = Some(model);
                app.model_gen = app.model_gen.wrapping_add(1);
                if done {
                    *p = None;
                }
                render(app)?;
                Ok(format!(
                    "{{\"layers\":{n},\"total_dur\":{dur:.1},\"loaded\":{loaded},\"total\":{total},\"done\":{},\"hud\":\"{}\"}}",
                    done as u8,
                    hud(app)
                ))
            } else {
                Err(err("no pending load"))
            }
        })
    })
}

#[wasm_bindgen]
pub fn viz_load_slot_abort() -> Result<String, JsValue> {
    PENDING_VIR.with(|p| *p.borrow_mut() = None);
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
        app.models[slot] = Some(m);
        // New bytes in the slot: never reuse the other file's instances.
        app.model_gen = app.model_gen.wrapping_add(1);
        app.layer_idx = 0;
        app.t_frac = 0.0;
        render(app)?;
        Ok(format!(
            "{{\"layers\":{n},\"total_dur\":{dur:.1},\"hud\":\"{}\"}}",
            hud(app)
        ))
    })
}

#[wasm_bindgen]
pub fn viz_set_renderer_v2(on: bool) -> Result<String, JsValue> {
    // V2 visibility probe (CLAIM-1115): plate-only frame. HUD is untouched
    // (JS parses layer counts out of it), the flag persists until cleared.
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.gpu.set_v2(on);
        render(app)?;
        Ok(hud(app))
    })
}

#[wasm_bindgen]
pub fn viz_set_layer(i: u32) -> Result<String, JsValue> {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let app = b.as_mut().ok_or_else(|| err("gpu not init"))?;
        app.layer_idx = i as usize;
        app.t_frac = 0.0;
        render(app)?;
        Ok(hud(app))
    })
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
        let (w, h) = (width.max(1), height.max(1));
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
        app.aa = viz::create_aa_targets(
            &app.gpu.device,
            app.config.format,
            w,
            h,
            app.gpu.samples,
        );
        app.depth = app
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("depth"),
                size: wgpu::Extent3d {
                    width: app.config.width,
                    height: app.config.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth24Plus,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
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
                        app.layer_idx = if li + 1 == m.layers.len() { 0 } else { li + 1 };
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
        let p = viz::panel_for(
            m,
            app.layer_idx,
            app.t_frac,
            vp,
            slot_tint(app, slot as usize),
            app.bg_f,
            &app.gpu.camera,
        );
        match viz::pick(&p, ndc_x, ndc_y) {
            Some(pt) => format!("{:.3},{:.3},{:.3}", pt[0], pt[1], pt[2]),
            None => "null".to_string(),
        }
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
