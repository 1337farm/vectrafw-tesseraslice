//! wasm32 app shell: wgpu surface from `<canvas>`, file loading into 1-2
//! model slots, time-based playback state, per-frame panel render through
//! the shared `viz` module. All logic in Rust; the HTML is a boot shim.

use std::cell::RefCell;
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::model::{append_vir_layers, load_file, vir_layer_count, vir_layer_records, Model};
use crate::viz::{self, Panel, PanelDraw, VizGpu};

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
    layer_idx: usize,
    t_frac: f32,
    playing: bool,
    speed: f32,
    layout_side: bool,
    bg_f: f32,
    model_gen: usize,
    prefix_keys: [Option<(usize, usize)>; 2],
    prefixes: [viz::Prefix; 2],
    /// Start index in `prefixes[slot]` that needs GPU upload on the next frame
    /// (0 = full upload, `usize::MAX` = resident prefix is already up to date).
    prefix_dirty_from: [usize; 2],
    content_keys: [Option<(usize, usize, u32)>; 2],
    panels: [Option<Panel>; 2],
    inst_bufs: [Option<wgpu::Buffer>; 2],
    inst_caps: [usize; 2],
    globals_bufs: [Option<wgpu::Buffer>; 2],
    globals_bgs: [Option<wgpu::BindGroup>; 2],
    bgc_bufs: [Option<wgpu::Buffer>; 2],
    bg_bgs: [Option<wgpu::BindGroup>; 2],
    /// Phone-probe clear override (`?clear=`): replaces the pipeline clear
    /// color in `render` so present vs content faults discriminate by eye.
    /// `None` (default) keeps each pipeline's own clear.
    clear_override: Option<[f32; 3]>,
}

thread_local! {
    static APP: RefCell<Option<App>> = RefCell::new(None);
    /// CLAIM-1128: chunked `.vir` load state. `bytes` is an owned copy of
    /// the fetched container; parsed layers are appended directly onto
    /// `app.models[slot]` so chunked loading stays O(N) instead of O(N^2).
    static PENDING_VIR: RefCell<Option<PendingVir>> = RefCell::new(None);
    static NEXT_GEN: std::cell::Cell<u32> = std::cell::Cell::new(1);
}

struct PendingVir {
    gen: u32,
    slot: usize,
    bytes: Vec<u8>,
    next: u32,
    total: u32,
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
            format: wgpu::TextureFormat::Depth24Plus,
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
}

fn build_panels(
    app: &mut App,
) -> (
    Vec<PanelDraw>,
    Vec<wgpu::Buffer>,
    Vec<wgpu::BindGroup>,
    Vec<wgpu::BindGroup>,
) {
    let mut panels = Vec::new();
    let mut bufs = Vec::new();
    let mut gbs = Vec::new();
    let mut bbs = Vec::new();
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
        let prefix_key = (app.model_gen, app.layer_idx);
        let mut prefix_dirty_from = app.prefix_dirty_from[slot];
        if app.prefix_keys[slot] != Some(prefix_key) {
            // Incremental combine (playback forward): prefix(li) = plate +
            // layers[..li], so stepping old -> new appends only the delta
            // layers instead of rebuilding O(all prior) pushes + a full GPU
            // re-upload. Same generation + forward step reuses the cached
            // stack; scrub-back / generation change still rebuilds.
            let appended = match app.prefix_keys[slot] {
                Some((g, old_idx)) if g == app.model_gen && app.layer_idx > old_idx => {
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
                            );
                            app.prefix_keys[slot] = Some(prefix_key);
                            // LOD split moves the lod/hero boundary, so the
                            // tail no longer tiles: full re-upload (the
                            // layer step already paid one before LOD).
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
                app.prefixes[slot] = viz::prefix_instances(m, app.layer_idx);
                app.prefix_keys[slot] = Some(prefix_key);
                prefix_dirty_from = 0;
            }
        }
        let content_key = (app.model_gen, app.layer_idx, app.t_frac.to_bits());
        if app.content_keys[slot] != Some(content_key)
            || app.panels[slot].is_none()
            || prefix_dirty_from != usize::MAX
        {
            let suffix = if m.layers.is_empty() {
                Vec::new()
            } else {
                viz::suffix_instances(m, app.layer_idx, app.t_frac)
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
                ),
            };
            viz::refresh_camera(&mut p, vp, &app.gpu.camera);
            p.bg = viz::panel_bg(tint, app.bg_f);
            let need = p.instances.len();
            let stride = std::mem::size_of::<tessera_render::ToolpathSegmentInstance>();
            let fits =
                app.inst_bufs[slot].is_some() && app.inst_caps[slot] >= need && need > 0;
            if !fits {
                let cap = need.max(64).next_power_of_two();
                let buf = app.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("panel-inst"),
                    size: (cap * stride) as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                app.gpu
                    .queue
                    .write_buffer(&buf, 0, bytemuck::cast_slice(&p.instances));
                app.inst_bufs[slot] = Some(buf);
                app.inst_caps[slot] = cap;
            } else if prefix_dirty_from == 0 {
                app.gpu.queue.write_buffer(
                    app.inst_bufs[slot].as_ref().expect("inst buf"),
                    0,
                    bytemuck::cast_slice(&p.instances),
                );
            } else if prefix_dirty_from < p.instances.len() {
                app.gpu.queue.write_buffer(
                    app.inst_bufs[slot].as_ref().expect("inst buf"),
                    (prefix_dirty_from * stride) as u64,
                    bytemuck::cast_slice(&p.instances[prefix_dirty_from..]),
                );
            } else {
                app.gpu.queue.write_buffer(
                    app.inst_bufs[slot].as_ref().expect("inst buf"),
                    (prefix_len * stride) as u64,
                    bytemuck::cast_slice(&p.instances[prefix_len..]),
                );
            }
            app.prefix_dirty_from[slot] = usize::MAX;
            app.panels[slot] = Some(p);
            app.content_keys[slot] = Some(content_key);
        } else {
            // Camera/bg/viewport-only frame: true O(1) in-place refresh —
            // zero Vec<ToolpathSegmentInstance> clones!
            let p = app.panels[slot].as_mut().expect("cached panel");
            viz::refresh_camera(p, vp, &app.gpu.camera);
            p.bg = viz::panel_bg(tint, app.bg_f);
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
        panels.push(p.draw_spec());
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
            &app.gpu, &mut enc, &view, app.depth.as_ref(), aa, &panels, &bufs, &gbs,
            app.clear_override,
        );
    } else {
        viz::encode_frame(
            &app.gpu, &mut enc, &view, app.depth.as_ref(), aa, &panels, &bufs, &gbs, &bbs,
            app.clear_override,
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
    device.on_uncaptured_error(Arc::new(|e| {
        report_gpu_error(&format!("wgpu uncaptured error: {e}"));
    }));
    device.set_device_lost_callback(|reason, msg| {
        report_gpu_error(&format!("wgpu device lost ({reason:?}): {msg}"));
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
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        color_space: wgpu::SurfaceColorSpace::default(),
    };
    surface.configure(&device, &config);
    // CLAIM-1006: 4x MSAA when the surface format supports it; 1x otherwise
    // (WebGPU forbids sample_count=2). Only allocate 1x depth when aa is None.
    let samples = viz::pick_samples(&adapter, format);
    let aa = viz::create_aa_targets(&device, format, config.width, config.height, samples);
    let depth = if aa.is_none() {
        Some(create_depth_view(&device, config.width, config.height))
    } else {
        None
    };
    let gpu = viz::init(device, queue, format, samples);
    APP.with(|c| {
        *c.borrow_mut() = Some(App {
            gpu,
            surface,
            config,
            depth,
            aa,
            max_tex_dim,
            models: [None, None],
            layer_idx: 0,
            t_frac: 0.0,
            playing: false,
            speed: 1.0,
            layout_side: true,
            bg_f: 0.02,
            model_gen: 0,
            prefix_keys: [None, None],
            prefixes: [viz::Prefix::default(), viz::Prefix::default()],
            prefix_dirty_from: [usize::MAX, usize::MAX],
            content_keys: [None, None],
            panels: [None, None],
            inst_bufs: [None, None],
            inst_caps: [0, 0],
            globals_bufs: [None, None],
            globals_bgs: [None, None],
            bgc_bufs: [None, None],
            bg_bgs: [None, None],
            clear_override: None,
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
        app.models[slot] = Some(Model {
            name,
            ..Default::default()
        });
        app.model_gen = app.model_gen.wrapping_add(1);
        app.prefix_keys[slot] = None;
        app.prefix_dirty_from[slot] = 0;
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
                bytes: bytes.to_vec(),
                next: 0,
                total,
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
                let slot = pend.slot;
                pend.next = loaded;
                let prev_layer_idx = app.layer_idx;
                let new_layer_idx = loaded.saturating_sub(1) as usize;
                let (n, dur, monotonic) = {
                    let model = app.models[slot].get_or_insert_with(Model::default);
                    let mono = append_vir_layers(model, recs);
                    (model.layers.len(), model.total_dur, mono)
                };
                app.layer_idx = new_layer_idx;
                app.t_frac = 1.0;
                if monotonic
                    && app.prefix_keys[slot] == Some((app.model_gen, prev_layer_idx))
                    && new_layer_idx >= prev_layer_idx
                {
                    if let Some(model) = app.models[slot].as_ref() {
                        let end = new_layer_idx.min(model.layers.len().saturating_sub(1));
                        let start = prev_layer_idx.min(end);
                        viz::append_layer_instances(
                            &mut app.prefixes[slot],
                            &model.layers[start..end],
                        );
                    }
                    app.prefix_keys[slot] = Some((app.model_gen, new_layer_idx));
                    app.prefix_dirty_from[slot] = 0;
                } else {
                    app.model_gen = app.model_gen.wrapping_add(1);
                    app.prefix_keys[slot] = None;
                    app.prefix_dirty_from[slot] = 0;
                }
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
        app.aa = viz::create_aa_targets(
            &app.gpu.device,
            app.config.format,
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
