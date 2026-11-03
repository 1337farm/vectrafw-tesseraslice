//! `vectra-preview` — native wgpu preview window for TesseraSlice `.vir` toolpaths.
//!
//! Rust-only, zero JS. This is the sanctioned replacement for the Three.js
//! browser viewer (`viewer/`, frozen): it loads a `.vir` container via
//! `tessera-export`, flattens packets to render instances, and draws them
//! through `tessera-render`'s instanced swept-tube pipeline (MSAA beauty +
//! fullscreen ACES resolve).
//!
//! ```sh
//! cargo run -p vectra-preview -- --vir viewer/benchy.vir
//! cargo run -p vectra-preview -- --vir viewer/benchy.vir --layer 41
//! cargo run -p vectra-preview -- --vir viewer/benchy.vir --check   # headless: stats only, no window
//! ```
//!
//! Controls: drag = orbit, wheel = zoom, Up/Down = single layer, A = all
//! layers, Esc/Q = quit.

mod camera;
mod vir_flat;

use std::sync::Arc;

use camera::OrbitCamera;
use tessera_render::{
    create_instance_buffer, create_render_pipeline, create_tonemap_pipeline, frustum_planes,
    unit_tube_octagon, Globals, RenderConfig, BUCKET_COLORS_DEFAULT,
};
use vir_flat::{flatten_vir, union_bbox, FlatLayer};
use wgpu::util::DeviceExt;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::{Window, WindowAttributes, WindowId},
};

const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

fn usage() -> &'static str {
    "usage: vectra-preview --vir <file.vir> [--layer N] [--width W] [--height H] [--frames N] [--check]"
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config::default();
    let mut it = std::env::args().skip(1).peekable();
    if it.peek().is_none() {
        return Err(usage().to_string());
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "--vir" => cfg.vir = it.next().ok_or("--vir needs a path")?,
            "--layer" => {
                cfg.layer = Some(it.next().ok_or("--layer needs N")?.parse::<u32>().map_err(|_| "--layer needs N")?)
            }
            "--width" => {
                cfg.width = it.next().ok_or("--width needs W")?.parse::<u32>().map_err(|_| "--width needs W")?
            }
            "--height" => {
                cfg.height = it.next().ok_or("--height needs H")?.parse::<u32>().map_err(|_| "--height needs H")?
            }
            "--frames" => {
                cfg.frames = Some(it.next().ok_or("--frames needs N")?.parse::<u64>().map_err(|_| "--frames needs N")?)
            }
            "--check" => cfg.check_only = true,
            "--help" | "-h" => return Err(usage().to_string()),
            other => return Err(format!("unknown arg {other}\n{usage}", usage = usage())),
        }
    }
    if cfg.vir.is_empty() {
        return Err(usage().to_string());
    }
    Ok(cfg)
}

#[derive(Debug)]
struct Config {
    vir: String,
    layer: Option<u32>,
    width: u32,
    height: u32,
    frames: Option<u64>,
    check_only: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { vir: String::new(), layer: None, width: 1280, height: 800, frames: None, check_only: false }
    }
}

/// Interleaved tube vertex matching `unit_tube_buffer_layout` (stride 28).
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct TubeVertex {
    pos: [f32; 3],
    normal: [f32; 3],
    profile: f32,
}

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    tonemap_pipeline: wgpu::RenderPipeline,
    tonemap_bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    tube_vb: wgpu::Buffer,
    tube_ib: wgpu::Buffer,
    tube_index_count: u32,
    msaa_view: wgpu::TextureView,
    resolve_view: wgpu::TextureView,
    #[allow(dead_code)]
    resolve_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    tonemap_bg: wgpu::BindGroup,
    render_config: RenderConfig,
}

/// Render-target set rebuilt on init and every resize.
struct Targets {
    msaa_view: wgpu::TextureView,
    resolve_texture: wgpu::Texture,
    resolve_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    tonemap_bg: wgpu::BindGroup,
}

/// Build the MSAA beauty target, HDR resolve target, depth target, and the
/// tonemap bind group sampling the resolve view.
fn build_targets(
    device: &wgpu::Device,
    tonemap_bgl: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
    msaa: u32,
) -> Targets {
    let make = |samples: u32,
                format: wgpu::TextureFormat,
                usage: wgpu::TextureUsages,
                label: &str| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    };
    let (_, msaa_view) =
        make(msaa, HDR_FORMAT, wgpu::TextureUsages::RENDER_ATTACHMENT, "beauty-msaa");
    let (resolve_texture, resolve_view) = make(
        1,
        HDR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        "beauty-resolve",
    );
    let (_, depth_view) = make(
        msaa,
        wgpu::TextureFormat::Depth24Plus,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
        "depth",
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("tonemap-sampler"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let tonemap_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tonemap-bg"),
        layout: tonemap_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&resolve_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    Targets { msaa_view, resolve_texture, resolve_view, depth_view, tonemap_bg }
}

impl GpuState {
    fn new(window: Arc<Window>, width: u32, height: u32) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .expect("no usable GPU adapter (need Vulkan/Metal/DX12 or lavapipe)");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("vectra-preview"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
            experimental_features: Default::default(),
        }))
        .expect("request device");
        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.iter().find(|f| f.is_srgb()).copied().unwrap_or(caps.formats[0]);
        let surface_config = wgpu::SurfaceConfiguration {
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
        surface.configure(&device, &surface_config);

        let render_config = RenderConfig::default();
        let (pipeline, globals_bgl) =
            create_render_pipeline(&device, HDR_FORMAT, &render_config);
        let (tonemap_pipeline, tonemap_bgl) = create_tonemap_pipeline(&device, format);

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals-bg"),
            layout: &globals_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });

        // Static unit tube mesh.
        let tube = unit_tube_octagon();
        let mut verts = Vec::with_capacity(tube.positions.len());
        for ((p, n), pr) in tube.positions.iter().zip(tube.normals.iter()).zip(tube.profiles.iter()) {
            verts.push(TubeVertex { pos: *p, normal: *n, profile: *pr });
        }
        let tube_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("unit-tube-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let tube_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("unit-tube-ib"),
            contents: bytemuck::cast_slice(&tube.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let targets = build_targets(&device, &tonemap_bgl, width.max(1), height.max(1), render_config.msaa_count());
        Self {
            window,
            surface,
            device,
            queue,
            config: surface_config,
            pipeline,
            tonemap_pipeline,
            tonemap_bgl,
            uniform_buf,
            globals_bg,
            tube_vb,
            tube_ib,
            tube_index_count: tube.indices.len() as u32,
            msaa_view: targets.msaa_view,
            resolve_view: targets.resolve_view,
            resolve_texture: targets.resolve_texture,
            depth_view: targets.depth_view,
            tonemap_bg: targets.tonemap_bg,
            render_config,
        }
    }

    fn rebuild_targets(&mut self) {
        let (w, h) = (self.config.width, self.config.height);
        let t = build_targets(&self.device, &self.tonemap_bgl, w, h, self.render_config.msaa_count());
        self.msaa_view = t.msaa_view;
        self.resolve_texture = t.resolve_texture;
        self.resolve_view = t.resolve_view;
        self.depth_view = t.depth_view;
        self.tonemap_bg = t.tonemap_bg;
    }
    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.rebuild_targets();
    }
}

struct App {
    cfg: Config,
    layers: Vec<FlatLayer>,
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    camera: OrbitCamera,
    /// Currently visible layer set: None = all layers.
    show_layer: Option<u32>,
    instance_buf: Option<wgpu::Buffer>,
    instance_ranges: [std::ops::Range<usize>; 4],
    instance_count: usize,
    dragging: bool,
    last_cursor: [f64; 2],
    frames_left: Option<u64>,
}

impl App {
    fn visible_bbox(&self) -> Option<([f32; 3], [f32; 3])> {
        match self.show_layer {
            Some(li) => {
                let l = self.layers.get(li as usize)?;
                if l.is_empty() {
                    return None;
                }
                Some((l.bbox_min, l.bbox_max))
            }
            None => union_bbox(&self.layers),
        }
    }

    /// (Re)build the GPU instance buffer for the visible layer set, skipping
    /// layers fully outside the view frustum.
    fn rebuild_instances(&mut self) {
        let gpu = match self.gpu.as_ref() {
            Some(g) => g,
            None => return,
        };
        let size = gpu.window.inner_size();
        let aspect = size.width.max(1) as f32 / size.height.max(1) as f32;
        let vp = self.camera.view_proj(aspect);
        let planes = frustum_planes(vp);
        let mut buckets: [Vec<tessera_render::ToolpathSegmentInstance>; 4] =
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let push_layer = |buckets: &mut [Vec<tessera_render::ToolpathSegmentInstance>; 4], l: &FlatLayer| {
            if l.is_empty() {
                return;
            }
            if !tessera_render::aabb_visible(&planes, l.bbox_min, l.bbox_max) {
                return;
            }
            for (b, range) in l.ranges.iter().enumerate() {
                buckets[b].extend_from_slice(&l.instances[range.clone()]);
            }
        };
        match self.show_layer {
            Some(li) => {
                if let Some(l) = self.layers.get(li as usize) {
                    push_layer(&mut buckets, l);
                }
            }
            None => {
                for l in &self.layers {
                    push_layer(&mut buckets, l);
                }
            }
        }
        let mut flat = Vec::new();
        let mut ranges = [0..0, 0..0, 0..0, 0..0];
        for (b, bucket) in buckets.into_iter().enumerate() {
            let start = flat.len();
            flat.extend(bucket);
            ranges[b] = start..flat.len();
        }
        self.instance_count = flat.len();
        self.instance_ranges = ranges;
        self.instance_buf = if flat.is_empty() {
            None
        } else {
            Some(create_instance_buffer(&gpu.device, &flat))
        };
    }

    fn upload_globals(&self) {
        let gpu = match self.gpu.as_ref() {
            Some(g) => g,
            None => return,
        };
        let size = gpu.window.inner_size();
        let aspect = size.width.max(1) as f32 / size.height.max(1) as f32;
        let g = Globals {
            view_proj: self.camera.view_proj(aspect),
            camera_pos: self.camera.eye(),
            _pad0: 0.0,
            // Pure-white tint: the old warm-grey [0.96,0.95,0.93] desaturated
            // every bucket 4-7% before lighting even ran (haze contributor).
            base_color: [1.0, 1.0, 1.0],
            // Was 0.35: wrapped the whole print in a translucent white veil.
            subsurface_strength: 0.12,
            bucket_color: BUCKET_COLORS_DEFAULT,
        };
        gpu.queue.write_buffer(&gpu.uniform_buf, 0, bytemuck::cast_slice(&[g]));
    }

    fn render(&mut self) {
        // Borrow split: gpu + instance data + camera are disjoint fields.
        let ranges = self.instance_ranges.clone();
        let (gpu, instance_buf) = match (self.gpu.as_mut(), self.instance_buf.as_ref()) {
            (Some(g), buf) => (g, buf),
            _ => return,
        };
        let tube_count = gpu.tube_index_count;
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex) | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                let s = gpu.window.inner_size();
                gpu.resize(s.width, s.height);
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => std::process::exit(1),
        };
        let frame_view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("preview-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("beauty"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gpu.msaa_view,
                    resolve_target: Some(&gpu.resolve_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.012, g: 0.013, b: 0.016, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gpu.depth_view,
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
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &gpu.globals_bg, &[]);
            pass.set_vertex_buffer(0, gpu.tube_vb.slice(..));
            if let Some(ib) = instance_buf {
                pass.set_vertex_buffer(1, ib.slice(..));
                pass.set_index_buffer(gpu.tube_ib.slice(..), wgpu::IndexFormat::Uint32);
                for range in ranges.iter() {
                    if range.is_empty() {
                        continue;
                    }
                    pass.draw_indexed(0..tube_count, 0, range.start as u32..range.end as u32);
                }
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tonemap"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.tonemap_pipeline);
            pass.set_bind_group(0, &gpu.tonemap_bg, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit(std::iter::once(encoder.finish()));
        gpu.queue.present(frame);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs: WindowAttributes = Window::default_attributes()
            .with_title(format!("vectra-preview — {}", self.cfg.vir))
            .with_inner_size(PhysicalSize::new(self.cfg.width, self.cfg.height));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let size = window.inner_size();
        let gpu = GpuState::new(window.clone(), size.width, size.height);
        self.window = Some(window);
        if let Some((lo, hi)) = self.visible_bbox() {
            self.camera.fit_to_bbox(lo, hi);
        }
        self.frames_left = self.cfg.frames;
        self.gpu = Some(gpu);
        self.rebuild_instances();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(size.width, size.height);
                }
                self.rebuild_instances();
            }
            WindowEvent::RedrawRequested => {
                self.upload_globals();
                self.render();
                if let Some(left) = self.frames_left.as_mut() {
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        event_loop.exit();
                        return;
                    }
                }
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.dragging {
                    let dx = (position.x - self.last_cursor[0]) as f32;
                    let dy = (position.y - self.last_cursor[1]) as f32;
                    self.camera.drag(dx, dy);
                }
                self.last_cursor = [position.x, position.y];
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                self.dragging = state == ElementState::Pressed;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y / 50.0) as f32,
                };
                self.camera.zoom(d);
            }
            WindowEvent::KeyboardInput { event: KeyEvent { physical_key, state: ElementState::Pressed, .. }, .. } => {
                match physical_key {
                    PhysicalKey::Code(KeyCode::Escape) | PhysicalKey::Code(KeyCode::KeyQ) => event_loop.exit(),
                    PhysicalKey::Code(KeyCode::ArrowUp) => self.set_layer(layer_up(self.show_layer, self.layers.len())),
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.set_layer(layer_down(self.show_layer, self.layers.len()))
                    }
                    PhysicalKey::Code(KeyCode::KeyA) => self.set_layer(None),
                    PhysicalKey::Code(KeyCode::KeyR) => {
                        if let Some((lo, hi)) = self.visible_bbox() {
                            self.camera.fit_to_bbox(lo, hi);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl App {
    fn set_layer(&mut self, layer: Option<u32>) {
        if let Some(li) = layer {
            if (li as usize) >= self.layers.len() {
                eprintln!("layer {li} out of range (0..{})", self.layers.len());
                return;
            }
            println!("showing layer {li} (z={:.3}mm)", self.layers[li as usize].z_mm);
        } else {
            println!("showing all {} layers", self.layers.len());
        }
        self.show_layer = layer;
        self.rebuild_instances();
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }
}

fn layer_up(current: Option<u32>, count: usize) -> Option<u32> {
    if count == 0 {
        return None;
    }
    let next = match current {
        Some(li) => (li as usize + 1).min(count - 1),
        None => 0,
    };
    Some(next as u32)
}

fn layer_down(current: Option<u32>, count: usize) -> Option<u32> {
    if count == 0 {
        return None;
    }
    let next = match current {
        Some(0) | None => 0,
        Some(li) => (li as usize).saturating_sub(1),
    };
    Some(next as u32)
}

fn main() {
    let cfg = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let bytes = std::fs::read(&cfg.vir).unwrap_or_else(|e| {
        eprintln!("read {}: {e}", cfg.vir);
        std::process::exit(1);
    });
    let layers = flatten_vir(&bytes).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let total_instances: usize = layers.iter().map(|l| l.instances.len()).sum();
    println!(
        "loaded {} layers, {} instances from {}",
        layers.len(),
        total_instances,
        cfg.vir
    );
    if let Some((lo, hi)) = union_bbox(&layers) {
        println!(
            "bbox x=[{:.1},{:.1}] y=[{:.1},{:.1}] z=[{:.2},{:.2}]",
            lo[0], hi[0], lo[1], hi[1], lo[2], hi[2]
        );
    }
    if cfg.check_only {
        return; // headless verification: parse + flatten only, no window
    }
    let show_layer = cfg.layer;
    if let Some(li) = show_layer {
        if (li as usize) >= layers.len() {
            eprintln!("layer {li} out of range (0..{})", layers.len());
            std::process::exit(1);
        }
    }
    let event_loop = EventLoop::new().expect("create event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        cfg,
        layers,
        window: None,
        gpu: None,
        camera: OrbitCamera::default(),
        show_layer,
        instance_buf: None,
        instance_ranges: [0..0, 0..0, 0..0, 0..0],
        instance_count: 0,
        dragging: false,
        last_cursor: [0.0, 0.0],
        frames_left: None,
    };
    event_loop.run_app(&mut app).expect("run app");
}

#[cfg(test)]
mod tests {
    use super::{layer_down, layer_up};

    #[test]
    fn layer_stepping_clamps_at_ends() {
        assert_eq!(layer_up(None, 0), None);
        assert_eq!(layer_up(None, 211), Some(0));
        assert_eq!(layer_up(Some(0), 211), Some(1));
        assert_eq!(layer_up(Some(210), 211), Some(210), "clamps at top");
        assert_eq!(layer_down(None, 211), Some(0));
        assert_eq!(layer_down(Some(0), 211), Some(0), "clamps at bottom");
        assert_eq!(layer_down(Some(5), 211), Some(4));
        assert_eq!(layer_down(Some(3), 0), None);
    }
}
