//! Native headless smoke for vectra-layer-viz: renders one frame of one
//! layer (1-2 panels) offscreen and writes a PPM. Used to verify the GPU
//! path on this Pi 4B without a display.
//!
//! Usage: layer-viz-headless <file1.vir|file1.gcode> [file2] [--layer N]
//!        [--t 0.5] [--layout side|stack] [--bg 0.02] [--out out.ppm]
//!        [--w 1280] [--h 720] [--no-resume] [--v2] [--editor] [--realistic]
//!        [--keep-helpers] [--spp N] [--fov DEG] [--fstop F] [--sides 6]
//!        [--yaw DEG] [--pitch DEG] [--dist MM]
//!        [--heat 0..7] [--amb 25] [--noz 215]

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use vectra_layer_viz::model::load_file;
use vectra_layer_viz::viz::{self, Panel};
use wgpu::util::DeviceExt;

mod recovery;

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

/// Default render input when no positional file is given.
/// `target/benchy.vir` under the current working directory is the normal
/// repo-root invocation (what the legacy absolute path below resolved to on
/// the Pi); the `/home/fff/...` absolute path is kept as a fallback so
/// existing Pi scripts that run from elsewhere keep working. Never a bare
/// filename that only resolves on one host.
fn default_input() -> String {
    let cwd_default = "target/benchy.vir";
    if std::path::Path::new(cwd_default).is_file() {
        cwd_default.into()
    } else {
        "/home/fff/vectrafw-tesseraslice/target/benchy.vir".into()
    }
}

fn arg(name: &str, default: &str) -> String {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| default.to_string())
}

fn usage(program: &str) -> String {
    format!(
        "usage: {program} <file1.vir|file1.gcode> [file2] [--layer N] [--t 0.5] [--layout side|stack] [--bg 0.02] [--out out.ppm] [--w 1280] [--h 720] [--no-resume] [--v2] [--editor] [--realistic] [--hide-helpers|--keep-helpers] [--defects clean|mild|wet|noretract] [--spp N] [--fov DEG] [--fstop F] [--sides 6] [--yaw DEG] [--pitch DEG] [--dist MM] [--heat 0..7] [--amb 25] [--noz 215]\n\
         Renders one frame of one layer (1-2 panels) offscreen via wgpu and writes a PPM P6 image.\n\
         --heat selects the heatmap bake (0=role,1=velocity,2=thermal,3=fan,4=Z-layer,5=flow,6=healing,7=pressure); --amb/--noz tune thermal normalization.\n\
         exit codes: 0 = ok, 1 = usage/IO/lock/map error, 2 = no GPU adapter (environmental, not a bug; agent next-steps on stderr, contract in crates/vectra-layer-viz/RECOVERY.md)\n\
         resume: checkpoints in $LVH_STATE_DIR or ~/.local/state/layer-viz-headless\n\
         (--no-resume ignores them; corrupt state is quarantined aside, never deleted)"
    )
}

/// Size + mtime signature of an input file; `missing` when unreadable, so an
/// edited or deleted input changes the job fingerprint.
fn file_sig(p: &str) -> String {
    match std::fs::metadata(p) {
        Ok(m) => format!(
            "{p}:{}:{}",
            m.len(),
            m.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0)
        ),
        Err(_) => format!("{p}:missing"),
    }
}

const EXIT_IO: i32 = 1;
const EXIT_NO_GPU: i32 = 2;

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{}", usage(&args[0]));
        return 0;
    }
    // Valueless flag: must not consume the next token (the old parser skipped
    // the token after ANY `--x`, which would eat a positional after --no-resume).
    let no_resume = args.iter().any(|a| a == "--no-resume");
    let positional: Vec<String> = {
        let mut v = Vec::new();
        let mut skip = false;
        for a in args.iter().skip(1) {
            if skip {
                skip = false;
                continue;
            }
            if a == "--no-resume"
                || a == "--v2"
                || a == "--fit-all"
                || a == "--editor"
                || a == "--lines"
                || a == "--realistic"
                || a == "--keep-helpers"
                || a == "--hide-helpers"
                || a == "-h"
                || a == "--help"
            {
                continue;
            }
            if a.starts_with("--") {
                skip = true;
                continue;
            }
            v.push(a.clone());
        }
        v
    };
    let f1 = positional
        .first()
        .cloned()
        .unwrap_or_else(default_input);
    let f2 = positional.get(1).cloned();
    let layer_idx: usize = arg("--layer", "0").parse().unwrap_or(0);
    let t_frac: f32 = arg("--t", "0.5").parse().unwrap_or(0.5);
    let layout = arg("--layout", "side");
    let bg_f: f32 = arg("--bg", "0.02")
        .parse::<f32>()
        .unwrap_or(0.02)
        .clamp(0.0, 1.0);
    let out = arg("--out", "/tmp/opencode/layer_viz.ppm");
    let w: u32 = arg("--w", "1280").parse().unwrap_or(1280);
    let h: u32 = arg("--h", "720").parse().unwrap_or(720);
    // Heat bake selector (CLAIM-1137 pixel-proof): 0=role (default) .. 7.
    // Threaded into every panel_for call via HeatSpec::wire; part of the
    // checkpoint fingerprint so mode 0 and mode 2 never share a resume.
    let heat_mode: u32 = arg("--heat", "0").parse().unwrap_or(0);
    let shader_defect_preset: String = arg("--defect", "none");
    let amb_c: f32 = arg("--amb", "25.0").parse().unwrap_or(25.0);
    let noz_c: f32 = arg("--noz", "215.0").parse().unwrap_or(215.0);
    let heat = viz::HeatSpec::wire(heat_mode, amb_c, noz_c);
    // V2 visibility probe (CLAIM-1115): plate-only frame instead of tubes.
    let realistic = args.iter().any(|a| a == "--realistic");
    let hide_helpers = args.iter().any(|a| a == "--hide-helpers")
        && !args.iter().any(|a| a == "--keep-helpers");
    let v2 = args.iter().any(|a| a == "--v2") || realistic;
    let focus_model = !args.iter().any(|a| a == "--fit-all");
    let editor = !realistic && args.iter().any(|a| a == "--editor");
    let lines_only = args.iter().any(|a| a == "--lines");
    let opt_arg = |name: &str| -> Option<String> {
        args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
    };
    let pt_spp: u32 = opt_arg("--spp")
        .and_then(|s| s.parse().ok())
        .unwrap_or(if realistic { 16 } else { 0 });
    let fov_deg: Option<f32> = opt_arg("--fov").and_then(|s| s.parse().ok());
    let cli_feature_mask: Option<u32> = opt_arg("--feature-mask").and_then(|s| {
        if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            s.parse().ok()
        }
    });
    let f_stop: f32 = opt_arg("--fstop")
        .and_then(|s| s.parse().ok())
        .unwrap_or(tessera_render::v2::REALISTIC_DEFAULT_FSTOP);
    let yaw_deg: Option<f32> = opt_arg("--yaw").and_then(|s| s.parse().ok());
    let pitch_deg: Option<f32> = opt_arg("--pitch").and_then(|s| s.parse().ok());
    let dist_mm: Option<f32> = opt_arg("--dist").and_then(|s| s.parse().ok());
    let perf_tier: u8 = opt_arg("--perf-tier")
        .and_then(|s| s.parse::<u8>().ok())
        .map(|t| t.min(3))
        .unwrap_or(0);
    let defect_preset = opt_arg("--defects").unwrap_or_else(|| "clean".to_string());
    let dump_pt_dir: Option<String> = opt_arg("--dump-pt-frames");
    let mut defects = tessera_render::v2::DefectParams::from_preset(&defect_preset);
    if noz_c.is_finite() {
        defects.nozzle_temp_c = defects.nozzle_temp_c.max(noz_c.clamp(150.0, 320.0));
    }
    let sweep_sides: usize = opt_arg("--sides")
        .and_then(|s| s.parse::<usize>().ok())
        .map(|n| n.max(3))
        .unwrap_or(6);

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
    eprintln!(
        "loaded {f1}: {} layers, total {:.1}s",
        m1.layers.len(),
        m1.total_dur
    );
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

    // --- Persistent recovery (CLAIM-313): survive a Linux restart mid-render.
    // The checkpoint records the full render intent (input paths + sizes +
    // mtimes + layer/t/layout/bg/dims) plus stage. A `done` checkpoint with a
    // matching fingerprint and a valid output skips the GPU entirely; anything
    // else re-renders idempotently via the atomic output write. A state dir we
    // cannot use degrades to a plain run with a warning — persistence must
    // never fail a render.
    let intent = format!(
        "lvh1|{}|{}|L{layer_idx} t{:08x} {layout} bg{:08x} {w}x{h} v2:{v2} ed:{editor} rl:{realistic} hh:{hide_helpers} df:{defect_preset} pt:{perf_tier} spp:{pt_spp} fov:{:?} fs:{:08x} s{sweep_sides} y{:?} p{:?} d{:?} heat:{} amb{:08x} noz{:08x}",
        file_sig(&f1),
        f2.as_deref()
            .map(file_sig)
            .unwrap_or_else(|| "-".to_string()),
        t_frac.to_bits(),
        bg_f.to_bits(),
        fov_deg.map(f32::to_bits),
        f_stop.to_bits(),
        yaw_deg.map(f32::to_bits),
        pitch_deg.map(f32::to_bits),
        dist_mm.map(f32::to_bits),
        heat.mode,
        amb_c.to_bits(),
        noz_c.to_bits(),
    );
    let out_pb = std::path::PathBuf::from(&out);
    let expected: u64 = format!("P6\n{w} {h}\n255\n").len() as u64 + (w as u64) * (h as u64) * 3;
    let sdir = recovery::state_dir();
    let job = recovery::job_name_for_intent("viz", &out_pb, w, h, &intent);
    let usable = std::fs::create_dir_all(&sdir).is_ok();
    if !usable {
        eprintln!(
            "layer-viz-headless: state dir {} unusable; continuing without persistence",
            sdir.display()
        );
    }
    let _lock = if usable && !no_resume {
        match recovery::JobLock::acquire(&sdir, &job) {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("layer-viz-headless: {e}");
                return EXIT_IO;
            }
        }
    } else {
        None
    };
    let resume = if usable && !no_resume {
        match recovery::load_checkpoint(&sdir, &job) {
            Ok(Some(cp))
                if cp.status == recovery::Stage::Done
                    && cp.out == out_pb
                    && cp.fingerprint == intent
                    && recovery::output_valid(&cp.out, cp.expected_bytes) =>
            {
                eprintln!("wrote {out} ({expected} bytes, already complete; skipping GPU work)");
                return 0;
            }
            Ok(Some(cp)) => {
                eprintln!(
                    "layer-viz-headless: resuming interrupted job {job:?} (stage: {:?})",
                    cp.status
                );
            }
            Ok(None) => {}
            Err(recovery::Invalid::Corrupt(m)) => {
                eprintln!(
                    "layer-viz-headless: corrupt checkpoint quarantined aside ({m}); starting clean"
                );
            }
            Err(recovery::Invalid::JobMismatch(m)) => {
                eprintln!(
                    "layer-viz-headless: foreign checkpoint quarantined aside ({m}); starting clean"
                );
            }
        }
        let cp = recovery::Checkpoint {
            status: recovery::Stage::Rendering,
            out: out_pb.clone(),
            width: w,
            height: h,
            expected_bytes: expected,
            fingerprint: intent.clone(),
        };
        if let Err(e) = recovery::save_checkpoint(&sdir, &job, &cp) {
            eprintln!(
                "layer-viz-headless: cannot save checkpoint ({e}); continuing without persistence"
            );
        }
        Some((sdir, job))
    } else {
        None
    };

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    // Vulkan-only strands macOS (no Vulkan ICD there); Metal is the native
    // offscreen-capable backend on Apple hosts, and the render path below is
    // already offscreen readback (no surface), so this is display-safe. Pi
    // behavior is unchanged: Vulkan is still requested first and picked when
    // present. Deliberately NOT Backends::all(): GL on Pi could shadow Vulkan
    // and change behavior there.
    desc.backends = wgpu::Backends::VULKAN | wgpu::Backends::METAL;
    let instance = wgpu::Instance::new(desc);
    // Hardware first, software fallback second. `force_fallback_adapter: true`
    // alone means "fallback ONLY": on a Mac with a real Metal GPU but no
    // software adapter that request finds nothing (observed: "metal had no
    // fallback adapters" despite Metal 3 hardware present). Trying the
    // hardware adapter first uses the real GPU wherever one exists (macOS
    // Metal, Pi V3D Vulkan) and still degrades to lavapipe-style software
    // Vulkan on headless Linux where only a fallback ICD is installed.
    let adapter_opts = |fallback: bool| wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: fallback,
        apply_limit_buckets: false,
    };
    let adapter = match block_on(instance.request_adapter(&adapter_opts(false))) {
        Ok(a) => a,
        Err(_) => match block_on(instance.request_adapter(&adapter_opts(true))) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("layer-viz-headless: no GPU adapter available ({e})");
            eprintln!(
                "exit 2 = NO-GPU-ADAPTER: environmental, not a code defect; no output file was written and the checkpoint is left at stage `rendering`."
            );
            eprintln!(
                "agent next steps: (1) install a Vulkan ICD that works headless (e.g. `apt install mesa-vulkan-drivers` for lavapipe software Vulkan -- sufficient, force_fallback_adapter is already requested) and re-run; (2) or point VK_ICD_FILENAMES at an existing ICD; (3) or run on a GPU host -- the next run resumes the checkpoint automatically. Contract + live matrix: crates/vectra-layer-viz/RECOVERY.md"
            );
            return EXIT_NO_GPU;
        }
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
    // CLAIM-1006: same MSAA the web viewer picks (single-sample was the
    // aliasing source); headless keeps Rgba8Unorm so PPM bytes stay
    // comparable across runs.
    let samples = viz::pick_samples(&adapter, fmt);
    let hdr_samples = viz::pick_hdr_samples(&adapter);
    let mut g = viz::init_with_hdr_samples(device, queue, fmt, samples, hdr_samples);

    // Frame the model exactly like the viewer does (`viz_camera_fit` in
    // web.rs): the default orbit camera stares at the origin, but real
    // toolpaths live at bed coordinates, so without this fit the headless PPM
    // is clear-color only. Union over both models when comparing two files.
    {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        if focus_model {
            for m in std::iter::once(&m1).chain(m2.as_ref()) {
                for l in &m.layers {
                    for seg in &l.segs {
                        if seg.extrude && seg.role >= 1 && seg.role <= 12 && seg.role != 8 && seg.role != 9 {
                            min[0] = min[0].min(seg.a[0]).min(seg.b[0]);
                            min[1] = min[1].min(seg.a[1]).min(seg.b[1]);
                            max[0] = max[0].max(seg.a[0]).max(seg.b[0]);
                            max[1] = max[1].max(seg.a[1]).max(seg.b[1]);
                            min[2] = min[2].min(l.z);
                            max[2] = max[2].max(l.z);
                        }
                    }
                }
            }
        }
        if !(min[0] <= max[0] && min[1] <= max[1] && min[2] <= max[2]) {
            for m in std::iter::once(&m1).chain(m2.as_ref()) {
                if m.layers.is_empty() {
                    continue;
                }
                min[0] = min[0].min(m.bbox_min[0]);
                min[1] = min[1].min(m.bbox_min[1]);
                max[0] = max[0].max(m.bbox_max[0]);
                max[1] = max[1].max(m.bbox_max[1]);
                for l in &m.layers {
                    min[2] = min[2].min(l.z);
                    max[2] = max[2].max(l.z);
                }
            }
        }
        // Apply FOV *before* camera_fit_to_bbox so `dist_mm` is computed for the
        // actual lens FOV (e.g. 28° Realistic macro lens) and never clips the top
        // or bottom of the model.
        if let Some(fv) = fov_deg {
            g.camera_set_fov(fv);
        } else if realistic {
            g.camera_set_fov(tessera_render::v2::REALISTIC_DEFAULT_FOV_DEG);
        }
        if min[0] <= max[0] && min[1] <= max[1] && min[2] <= max[2] {
            g.camera_fit_to_bbox(min, max);
            // Add a small vertical breathing margin (~12%) so pitched 3/4 views
            // show the full height (keel to smokestack) plus surrounding PEI plate.
            g.camera.dist_mm = (g.camera.dist_mm * 0.95).clamp(5.0, 20000.0);
        }
        if let (Some(y), Some(p)) = (yaw_deg, pitch_deg) {
            g.camera_set_view(y, p);
        } else {
            if let Some(y) = yaw_deg.filter(|v| v.is_finite()) {
                g.camera.yaw_rad = y.to_radians();
            }
            if let Some(p) = pitch_deg.filter(|v| v.is_finite()) {
                g.camera.pitch_rad = p.to_radians().clamp(-1.55, 1.55);
            }
        }
        if let Some(d) = dist_mm.filter(|v| v.is_finite() && *v > 0.0) {
            g.camera.dist_mm = d.clamp(5.0, 20000.0);
        }
    }

    let (tex, view) = {
        let t = g.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("out"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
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
    let depth_fmt = if v2 {
        tessera_render::v2::V2_DEPTH_FORMAT
    } else {
        wgpu::TextureFormat::Depth24Plus
    };
    let depth = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: depth_fmt,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    // CLAIM-1006: multisampled color + depth when the adapter allows; the
    // resolve lands in `view`, so the readback below is the AA image.
    let aa = viz::create_aa_targets_with_depth(&g.device, fmt, depth_fmt, w, h, g.samples);

    let shared = m2.as_ref().map(|m| m.name == m1.name).unwrap_or(true);
    let mut panels: Vec<Panel> = match &m2 {
        Some(m2) => {
            let tint1 = if shared {
                [1.0, 1.0, 1.0]
            } else {
                [1.0, 0.25, 0.25]
            };
            let tint2 = if shared {
                [1.0, 1.0, 1.0]
            } else {
                [0.25, 0.45, 1.0]
            };
            if layout == "stack" {
                vec![
                    viz::panel_for(
                        &m1,
                        layer_idx,
                        t_frac,
                        (0.0, 0.0, w as f32, h as f32 / 2.0),
                        tint1,
                        bg_f,
                        &g.camera,
                        &heat,
                    ),
                    viz::panel_for(
                        m2,
                        layer_idx,
                        t_frac,
                        (0.0, h as f32 / 2.0, w as f32, h as f32 / 2.0),
                        tint2,
                        bg_f,
                        &g.camera,
                        &heat,
                    ),
                ]
            } else {
                vec![
                    viz::panel_for(
                        &m1,
                        layer_idx,
                        t_frac,
                        (0.0, 0.0, w as f32 / 2.0, h as f32),
                        tint1,
                        bg_f,
                        &g.camera,
                        &heat,
                    ),
                    viz::panel_for(
                        m2,
                        layer_idx,
                        t_frac,
                        (w as f32 / 2.0, 0.0, w as f32 / 2.0, h as f32),
                        tint2,
                        bg_f,
                        &g.camera,
                        &heat,
                    ),
                ]
            }
        }
        None => vec![viz::panel_for(
            &m1,
            layer_idx,
            t_frac,
            (0.0, 0.0, w as f32, h as f32),
            [1.0, 1.0, 1.0],
            bg_f,
            &g.camera,
            &heat,
        )],
    };

    if editor {
        for p in &mut panels {
            p.render_flags |= Panel::RENDER_EDITOR;
        }
    }
    if lines_only {
        for p in &mut panels {
            p.render_flags |= Panel::RENDER_LINES;
        }
    }
    if let Some(m) = cli_feature_mask {
        for p in &mut panels {
            p.feature_mask = m;
        }
    }
    if realistic {
        for p in &mut panels {
            p.render_flags |= Panel::RENDER_REALISTIC;
            if hide_helpers {
                p.feature_mask &= !tessera_render::v2::FINISHED_PART_HIDE_MASK;
            }
        }
    }
    let shared_stage = realistic || editor;
    let bed_z_0 = if shared_stage { viz::model_bed_z(Some(&m1)) } else { 0.0 };
    let bed_z_1 = if shared_stage { viz::model_bed_z(m2.as_ref()) } else { 0.0 };
    if shared_stage {
        let (center, rad) = viz::model_scene_center_radius(Some(&m1), bed_z_0);
        g.set_realistic_scene(center, rad, bed_z_0, f_stop);
    }

    let mut panel_bufs = Vec::new();
    let mut globals_bgs = Vec::new();
    let mut bg_bgs = Vec::new();
    for (pi, p) in panels.iter().enumerate() {
        panel_bufs.push(
            g.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("panel-inst"),
                    contents: bytemuck::cast_slice(&p.instances),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
        );
        let globals = if v2 {
            let vp_rz = g.camera.v2_matrices(p.viewport.2 / p.viewport.3.max(1.0)).view_proj;
            let mut ug = viz::make_v2_globals_with_bed(p, vp_rz, if pi == 0 { bed_z_0 } else { bed_z_1 });
            if realistic {
                ug.color_mode[3] = defects.shift_u16() as u32;
            }
            ug
        } else {
            viz::make_globals(p)
        };
        let ub = g
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("globals"),
                contents: bytemuck::cast_slice(&[globals]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        globals_bgs.push(g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("g"),
            layout: &g.tube_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ub.as_entire_binding(),
            }],
        }));
        let cb = g
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("bgc"),
                contents: bytemuck::cast_slice(&[p.bg]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        bg_bgs.push(g.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bg"),
            layout: &g.bg_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: cb.as_entire_binding(),
            }],
        }));
    }

    let panel_draws: Vec<viz::PanelDraw> = panels.iter().map(viz::Panel::draw_spec).collect();
    let mut enc = g
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("enc") });
    let aa_ref = aa.as_ref().map(|t| (&t.color, &t.depth));
    if v2 {
        g.set_v2(true);
        if shader_defect_preset != "none" {
            let z_min = m1.layers.first().map(|l| l.z).unwrap_or(0.0);
            let z_max = m1.layers.last().map(|l| l.z).unwrap_or(40.0).max(z_min + 1.0);
            let bmin = [m1.bbox_min[0], m1.bbox_min[1], z_min];
            let bmax = [m1.bbox_max[0], m1.bbox_max[1], z_max];
            let d = tessera_render::defects::DefectUniforms::preset(&shader_defect_preset, bmin, bmax);
            if (d.flags[0] & tessera_render::defects::defect_flags::STRINGING) != 0 {
                if let Some(p0) = panels.first() {
                    let strands = tessera_render::defects::build_stringing_instances_from_travels(
                        &p0.instances,
                        3.0,
                        0.75,
                    );
                    g.set_stringing_instances(&strands);
                }
            }
            g.set_shader_defects(d);
        }
        g.perf_tier = perf_tier;
        if realistic {
            g.defects = defects;
        }
        let t_q = (t_frac.clamp(0.0, 1.0) * 100_000.0) as u32;
        let light_dir = if realistic || editor {
            tessera_render::v2::REALISTIC_KEY_LIGHT_DIR
        } else {
            tessera_render::v2::KEY_LIGHT_DIR
        };
        let shadow_specs: Vec<viz::PanelShadowSpec> = match &m2 {
            Some(m2) => vec![
                viz::PanelShadowSpec::from_model_dir(0, Some(&m1), 1, layer_idx, t_q, light_dir),
                viz::PanelShadowSpec::from_model_dir(1, Some(m2), 2, layer_idx, t_q, light_dir),
            ],
            None => vec![viz::PanelShadowSpec::from_model_dir(0, Some(&m1), 1, layer_idx, t_q, light_dir)],
        };
        if realistic && pt_spp > 0 && panels.len() == 1 {
            let printed_mask = panels[0].feature_mask & tessera_render::v2::PRINTED_ROLE_MASK;
            let defect_geom_key = g.defects.geom_key();
            let t0 = std::time::Instant::now();
            let tris = viz::ensure_pt_mesh(
                &mut g,
                (1, layer_idx, t_q, printed_mask, defect_geom_key),
                Some(&m1),
                layer_idx,
                t_frac,
                sweep_sides,
            );
            let prim_kind = if g.pt_mesh.as_ref().is_some_and(|m| m.prim_mode == 1) { "analytic beads" } else { "printed tris" };
            eprintln!("built PT BVH: {tris} {prim_kind} in {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
            g.pt.max_spp = pt_spp;
            g.pt.reset();
            let shadow_he = shadow_specs[0].half_extent;
            let ts0 = std::time::Instant::now();
            let pt_rb = dump_pt_dir.as_ref().map(|dir| {
                let _ = std::fs::create_dir_all(dir);
                let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
                let padded = (w * 4).div_ceil(align) * align;
                let b = g.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("pt-frame-readback"),
                    size: (padded as u64) * h as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (dir.clone(), padded, b)
            });
            for s in 0..pt_spp {
                let mut pt_enc = g.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("pt-sample"),
                });
                viz::encode_pt_step(&mut g, &mut pt_enc, w, h, 0, shadow_he);
                if let Some((ref dir, padded, ref rb)) = pt_rb {
                    viz::encode_realistic_post(&mut g, &mut pt_enc, &view, w, h, &panel_draws, true);
                    pt_enc.copy_texture_to_buffer(
                        wgpu::TexelCopyTextureInfo {
                            texture: &tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyBufferInfo {
                            buffer: rb,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(padded),
                                rows_per_image: Some(h),
                            },
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                    g.queue.submit(Some(pt_enc.finish()));
                    let slice = rb.slice(..);
                    let (tx, rx) = std::sync::mpsc::channel();
                    slice.map_async(wgpu::MapMode::Read, move |r| {
                        let _ = tx.send(r);
                    });
                    let _ = g.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
                    if matches!(rx.recv(), Ok(Ok(()))) {
                        if let Ok(data) = slice.get_mapped_range() {
                            let mut ppm = Vec::with_capacity(32 + (w * h * 3) as usize);
                            ppm.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
                            for row in 0..h as usize {
                                let row_bytes = &data[row * padded as usize..row * padded as usize + (w * 4) as usize];
                                for px in row_bytes.chunks_exact(4) {
                                    ppm.extend_from_slice(&px[..3]);
                                }
                            }
                            drop(data);
                            let frame_path = format!("{dir}/pt_{:04}.ppm", s + 1);
                            let _ = std::fs::write(frame_path, ppm);
                        }
                        rb.unmap();
                    }
                } else {
                    g.queue.submit(Some(pt_enc.finish()));
                    let _ = g.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
                }
                if s + 1 == pt_spp || (s + 1) % 16 == 0 {
                    eprintln!("  PT sample {}/{pt_spp} ({:.2} s)", s + 1, ts0.elapsed().as_secs_f64());
                }
            }
            viz::encode_realistic_post(&mut g, &mut enc, &view, w, h, &panel_draws, true);
        } else {
            let swept_bufs: Vec<Vec<viz::SweptDraw>> = panels
                .iter()
                .enumerate()
                .map(|(pi, p)| {
                    let (sv, si) =
                        tessera_render::sweep::sweep_segments_to_mesh(&p.instances, sweep_sides);
                    let mut out = Vec::new();
                    if !si.is_empty() {
                        let vb = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("swept-v2-vb"),
                            contents: bytemuck::cast_slice(&sv),
                            usage: wgpu::BufferUsages::VERTEX,
                        });
                        let ib = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("swept-v2-ib"),
                            contents: bytemuck::cast_slice(&si),
                            usage: wgpu::BufferUsages::INDEX,
                        });
                        out.push((vb, ib, 0, si.len() as u32));
                    }
                    if realistic && g.defects.has_geometry() {
                        let mref = if pi == 0 { Some(&m1) } else { m2.as_ref() };
                        if let Some(m) = mref {
                            let pmask = p.feature_mask & tessera_render::v2::PRINTED_ROLE_MASK;
                            let bz = if pi == 0 { bed_z_0 } else { bed_z_1 };
                            let (dv, di) = vectra_layer_viz::defects::build_model_defects_swept(
                                m, layer_idx, t_frac, pmask, bz, g.defects,
                            );
                            if !di.is_empty() {
                                eprintln!("built defect mesh (panel {pi}): {} tris", di.len() / 3);
                                let dvb = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("defect-v2-vb"),
                                    contents: bytemuck::cast_slice(&dv),
                                    usage: wgpu::BufferUsages::VERTEX,
                                });
                                let dib = g.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("defect-v2-ib"),
                                    contents: bytemuck::cast_slice(&di),
                                    usage: wgpu::BufferUsages::INDEX,
                                });
                                out.push((dvb, dib, 0, di.len() as u32));
                            }
                        }
                    }
                    out
                })
                .collect();
            let opt_panel_bufs: Vec<Option<wgpu::Buffer>> =
                panel_bufs.into_iter().map(Some).collect();
            viz::encode_v2_frame(
                &mut g,
                &mut enc,
                &view,
                (w, h),
                Some(&depth_view),
                aa_ref,
                &panel_draws,
                &opt_panel_bufs,
                &swept_bufs,
                &shadow_specs,
                &globals_bgs,
                None,
            );
        }
    } else {
        viz::encode_frame(
            &g,
            &mut enc,
            &view,
            Some(&depth_view),
            aa_ref,
            &panel_draws,
            &panel_bufs,
            &globals_bgs,
            &bg_bgs,
            None,
        );
    }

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
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    g.queue.submit(Some(enc.finish()));
    let slice = buf.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    if let Err(e) = g.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    }) {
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
    if let Err(e) = recovery::atomic_write(&out_pb, &ppm) {
        eprintln!("layer-viz-headless: cannot write {out}: {e}");
        return EXIT_IO;
    }
    if let Some((sdir, job)) = &resume {
        let cp = recovery::Checkpoint {
            status: recovery::Stage::Done,
            out: out_pb.clone(),
            width: w,
            height: h,
            expected_bytes: expected,
            fingerprint: intent.clone(),
        };
        if let Err(e) = recovery::save_checkpoint(sdir, job, &cp) {
            eprintln!("layer-viz-headless: cannot save done checkpoint ({e})");
        }
    }
    eprintln!("wrote {out} ({} bytes, {} panels)", ppm.len(), panels.len());
    0
}

#[cfg(test)]
mod default_input_tests {
    use super::*;

    #[test]
    fn default_is_cwd_relative_or_legacy_absolute_never_bare() {
        // The default must resolve on any host: a CWD-relative path when the
        // binary runs from the repo root, else the legacy Pi absolute path.
        let d = default_input();
        assert!(
            d == "target/benchy.vir"
                || d == "/home/fff/vectrafw-tesseraslice/target/benchy.vir",
            "unexpected default: {d}"
        );
        assert!(
            std::path::Path::new(&d).is_absolute() || !d.starts_with('/'),
            "default must not be a host-specific absolute path: {d}"
        );
    }
}
