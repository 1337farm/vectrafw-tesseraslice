//! Native headless smoke for vectra-layer-viz: renders one frame of one
//! layer (1-2 panels) offscreen and writes a PPM. Used to verify the GPU
//! path on this Pi 4B without a display.
//!
//! Usage: layer-viz-headless <file1.vir|file1.gcode> [file2] [--layer N]
//!        [--t 0.5] [--layout side|stack] [--bg 0.8] [--out out.ppm]

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use vectra_layer_viz::model::load_file;
use vectra_layer_viz::viz::{self, Panel};
use wgpu::util::DeviceExt;

fn dummy_raw_waker() -> RawWaker {
    fn no_op(_: *const ()) {}
    fn clone(_: *const ()) -> RawWaker {
        dummy_raw_waker()
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, no_op, no_op, no_op);
    RawWaker::new(std::ptr::null(), &VTABLE)
}

fn block_on<F: Future>(mut f: F) -> F::Output {
    let w = unsafe { Waker::from_raw(dummy_raw_waker()) };
    let mut cx = Context::from_waker(&w);
    let mut f = unsafe { Pin::new_unchecked(&mut f) };
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(o) => return o,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn arg(name: &str, default: &str) -> String {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| default.to_string())
}

const EXIT_IO: i32 = 1;
const EXIT_NO_GPU: i32 = 2;

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let positional: Vec<String> = {
        let mut v = Vec::new();
        let mut skip = false;
        for a in args.iter().skip(1) {
            if skip { skip = false; continue; }
            if a.starts_with("--") { skip = true; continue; }
            v.push(a.clone());
        }
        v
    };
    let f1 = positional.first().cloned().unwrap_or_else(|| "/home/fff/vectrafw-tesseraslice/target/benchy.vir".into());
    let f2 = positional.get(1).cloned();
    let layer_idx: usize = arg("--layer", "0").parse().unwrap_or(0);
    let t_frac: f32 = arg("--t", "0.5").parse().unwrap_or(0.5);
    let layout = arg("--layout", "side");
    let bg_f: f32 = arg("--bg", "0.6").parse::<f32>().unwrap_or(0.6).clamp(0.0, 1.0);
    let out = arg("--out", "/tmp/opencode/layer_viz.ppm");
    let w: u32 = arg("--w", "1280").parse().unwrap_or(1280);
    let h: u32 = arg("--h", "720").parse().unwrap_or(720);

    let data1 = match std::fs::read(&f1) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("layer-viz-headless: cannot read {f1}: {e}");
            return EXIT_IO;
        }
    };
    let m1 = match load_file(&f1, &data1) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("layer-viz-headless: cannot parse {f1}: {e:?}");
            return EXIT_IO;
        }
    };
    eprintln!("loaded {f1}: {} layers, total {:.1}s", m1.layers.len(), m1.total_dur);
    let m2 = match &f2 {
        Some(p) => {
            let data = match std::fs::read(p) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("layer-viz-headless: cannot read {p}: {e}");
                    return EXIT_IO;
                }
            };
            match load_file(p, &data) {
                Ok(m) => Some(m),
                Err(e) => {
                    eprintln!("layer-viz-headless: cannot parse {p}: {e:?}");
                    return EXIT_IO;
                }
            }
        }
        None => None,
    };

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter = match block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: true,
        apply_limit_buckets: false,
    })) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("layer-viz-headless: no GPU adapter available ({e})");
            eprintln!("hint: install a Vulkan ICD (e.g. mesa-vulkan-drivers) or a GL loader, or run on a host with a GPU");
            return EXIT_NO_GPU;
        }
    };
    let (device, queue) = match block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("viz"),
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
        experimental_features: Default::default(),
    })) {
        Ok(dq) => dq,
        Err(e) => {
            eprintln!("layer-viz-headless: device request failed: {e:?}");
            return EXIT_IO;
        }
    };

    let fmt = wgpu::TextureFormat::Rgba8Unorm;
    let g = viz::init(device, queue, fmt);

    let (tex, view) = {
        let t = g.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("out"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: fmt,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let v = t.create_view(&wgpu::TextureViewDescriptor::default());
        (t, v)
    };
    let depth = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth24Plus,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());

    let shared = m2.as_ref().map(|m| m.name == m1.name).unwrap_or(true);
    let panels: Vec<Panel> = match &m2 {
        Some(m2) => {
            let tint1 = if shared { [0.7, 0.3, 1.0] } else { [1.0, 0.25, 0.25] };
            let tint2 = if shared { [0.7, 0.3, 1.0] } else { [0.25, 0.45, 1.0] };
            if layout == "stack" {
                vec![
                    viz::panel_for(&m1, layer_idx, t_frac, (0.0, 0.0, w as f32, h as f32 / 2.0), tint1, bg_f, &g.camera),
                    viz::panel_for(m2, layer_idx, t_frac, (0.0, h as f32 / 2.0, w as f32, h as f32 / 2.0), tint2, bg_f, &g.camera),
                ]
            } else {
                vec![
                    viz::panel_for(&m1, layer_idx, t_frac, (0.0, 0.0, w as f32 / 2.0, h as f32), tint1, bg_f, &g.camera),
                    viz::panel_for(m2, layer_idx, t_frac, (w as f32 / 2.0, 0.0, w as f32 / 2.0, h as f32), tint2, bg_f, &g.camera),
                ]
            }
        }
        None => vec![viz::panel_for(&m1, layer_idx, t_frac, (0.0, 0.0, w as f32, h as f32), [0.7, 0.3, 1.0], bg_f, &g.camera)],
    };

    let mut panel_bufs = Vec::new();
    let mut globals_bgs = Vec::new();
    let mut bg_bgs = Vec::new();
    for p in &panels {
        panel_bufs.push(g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("panel-inst"),
            contents: bytemuck::cast_slice(&p.instances),
            usage: wgpu::BufferUsages::VERTEX,
        }));
        let ub = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::cast_slice(&[viz::make_globals(p)]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        globals_bgs.push(g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("g"),
            layout: &g.tube_bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: ub.as_entire_binding() }],
        }));
        let cb = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("bgc"),
            contents: bytemuck::cast_slice(&[p.bg]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        bg_bgs.push(g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bg"),
            layout: &g.bg_bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: cb.as_entire_binding() }],
        }));
    }

    let mut enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("enc") });
    viz::encode_frame(&g, &mut enc, &view, &depth_view, &panels, &panel_bufs, &globals_bgs, &bg_bgs);

    let bpp = 4u32;
    let unpadded = w * bpp;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (padded as u64) * h as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    g.queue.submit(Some(enc.finish()));
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
    if let Err(e) = g.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }) {
        eprintln!("layer-viz-headless: device poll failed: {e:?}");
        return EXIT_IO;
    }
    match rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            eprintln!("layer-viz-headless: buffer map failed: {e:?}");
            return EXIT_IO;
        }
        Err(_) => {
            eprintln!("layer-viz-headless: map callback dropped without a result");
            return EXIT_IO;
        }
    }
    let mapped = match slice.get_mapped_range() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("layer-viz-headless: get_mapped_range failed: {e:?}");
            return EXIT_IO;
        }
    };
    let mut ppm = Vec::new();
    ppm.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
    for y in 0..h {
        let row = (y * padded) as usize;
        for x in 0..w {
            let p = row + (x * bpp) as usize;
            ppm.extend_from_slice(&mapped[p..p + 3]);
        }
    }
    drop(mapped);
    buf.unmap();
    if let Err(e) = std::fs::write(&out, &ppm) {
        eprintln!("layer-viz-headless: cannot write {out}: {e}");
        return EXIT_IO;
    }
    eprintln!("wrote {out} ({} bytes, {} panels)", ppm.len(), panels.len());
    0
}
