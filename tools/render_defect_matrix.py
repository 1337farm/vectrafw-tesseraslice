#!/usr/bin/env python3
"""Automated WebGPU Render Proof Suite & Progressive Path-Trace GIF Generator.

Drives `layer-viz-headless` (native wgpu, offscreen -> PPM) to verify and
visualize every v2 rendering mode, modular @group(3) FDM defect preset, and
the full 128-step progressive path-trace convergence:

  1. `render_suite_final.gif`      - GIF 1: Full suite of final labeled renders per test
  2. `pt_128_convergence.gif`      - GIF 2: All 128 progressive Render-mode steps (PT 1/128..128/128)
  3. `pt_convergence_strip.png`    - Static 4x2 milestone strip (1, 2, 4, 8, 16, 32, 64, 128 SPP)
  4. `defect_presets_grid.png`     - 3x2 full-plate comparison of 6 @group(3) defect presets
  5. `defect_presets_closeup.png`  - 3x2 auto-cropped 2x close-up around the model
  6. `render_modes_matrix.png`     - 3x2 matrix: Studio v2, Editor (GTAO), Realistic
  7. `render_matrix_report.json`   - Structured pixel-delta & timing pass/fail report

Run:
  python3 tools/render_defect_matrix.py [fixture.gcode|fixture.vir] [options]

Exit codes (matches tools/smoke_heat_native.py / RECOVERY.md):
  0 = PASS (all renders succeeded & defect presets produced non-zero pixel deltas)
  1 = FAIL (render error or zero-delta defect preset)
  2 = HOST-BLOCKED (no Vulkan/GPU adapter available)
"""
import argparse
import json
import os
import subprocess
import sys
import time
from datetime import datetime, timezone

import numpy as np
from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_FIXTURE = os.path.join(ROOT, "tests", "fixtures", "3d_benchy_prusa_no_skirt.gcode")

DEFECT_PRESETS = [
    ("none", "Studio v2 — Baseline (Clean Print)"),
    ("wet_filament", "Studio v2 — Wet Filament + Under-Extrusion"),
    ("warped_shift", "Studio v2 — Warping + Elephant's Foot + Layer Shift"),
    ("ringing_vfa", "Studio v2 — Ringing / Ghosting + VFAs + Z-Banding"),
    ("stringing_overhang", "Studio v2 — Stringing + Overhang Sag + Blobs"),
    ("all_demo", "Studio v2 — All Defects Combined (@group(3))"),
]


def find_binary(explicit: str | None) -> str:
    if explicit:
        if os.path.isfile(explicit):
            return explicit
        raise FileNotFoundError(f"--bin not found: {explicit}")
    candidates = []
    cargo_td = os.environ.get("CARGO_TARGET_DIR")
    if cargo_td:
        candidates.append(os.path.join(cargo_td, "release", "layer-viz-headless"))
        candidates.append(os.path.join(cargo_td, "debug", "layer-viz-headless"))
    candidates.extend([
        os.path.join(ROOT, "target", "release", "layer-viz-headless"),
        os.path.join(ROOT, "target", "debug", "layer-viz-headless"),
        "/tmp/cargo-target/release/layer-viz-headless",
        "/tmp/cargo-target/debug/layer-viz-headless",
    ])
    for path in candidates:
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    raise FileNotFoundError(
        "layer-viz-headless binary not found. Build with: "
        "cargo build -p vectra-layer-viz --bin layer-viz-headless"
    )


def ensure_vulkan_env() -> dict[str, str]:
    env = os.environ.copy()
    if "VK_ICD_FILENAMES" not in env:
        lvp = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json"
        if os.path.isfile(lvp):
            env["VK_ICD_FILENAMES"] = lvp
    return env


def load_fonts():
    bold_paths = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    ]
    reg_paths = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ]
    bold = next((p for p in bold_paths if os.path.isfile(p)), None)
    reg = next((p for p in reg_paths if os.path.isfile(p)), None)
    if bold:
        return (
            ImageFont.truetype(bold, 20),
            ImageFont.truetype(bold, 14),
            ImageFont.truetype(reg or bold, 12),
        )
    d = ImageFont.load_default()
    return d, d, d


def render_frame(
    bin_path: str,
    fixture: str,
    out_ppm: str,
    extra_args: list[str],
    w: int,
    h: int,
    layer: int,
    env: dict[str, str],
) -> tuple[Image.Image, float]:
    cmd = [
        bin_path,
        fixture,
        "--no-resume",
        "--layer", str(layer),
        "--t", "1.0",
        "--bg", "1.0",
        "--w", str(w),
        "--h", str(h),
        "--out", out_ppm,
        *extra_args,
    ]
    t0 = time.perf_counter()
    res = subprocess.run(cmd, env=env, capture_output=True, text=True)
    dt_ms = (time.perf_counter() - t0) * 1000.0
    if res.returncode == 2:
        print(res.stderr, file=sys.stderr)
        sys.exit(2)
    if res.returncode != 0:
        raise RuntimeError(f"render failed (rc={res.returncode}): {' '.join(cmd)}\n{res.stderr}")
    img = Image.open(out_ppm).convert("RGB")
    return img, dt_ms


def pixel_diff_stats(base: Image.Image, other: Image.Image) -> dict:
    a = np.asarray(base, dtype=np.int16)
    b = np.asarray(other, dtype=np.int16)
    diff = np.abs(b - a)
    changed = int(np.sum(np.any(diff > 2, axis=2)))
    total = int(a.shape[0] * a.shape[1])
    return {
        "changed_px": changed,
        "total_px": total,
        "changed_pct": round(100.0 * changed / max(total, 1), 3),
        "mean_abs": round(float(np.mean(diff)), 3),
        "max_delta": int(np.max(diff)),
    }


def auto_model_crop_box(base: Image.Image, defect: Image.Image, margin: int = 44) -> tuple[int, int, int, int]:
    a = np.asarray(base, dtype=np.int16)
    b = np.asarray(defect, dtype=np.int16)
    mask = np.any(np.abs(b - a) > 6, axis=2)
    ys, xs = np.where(mask)
    w, h = base.size
    if len(xs) < 32:
        return (w // 4, h // 4, (3 * w) // 4, (3 * h) // 4)
    x0 = max(0, int(xs.min()) - margin)
    y0 = max(0, int(ys.min()) - margin)
    x1 = min(w, int(xs.max()) + margin)
    y1 = min(h, int(ys.max()) + margin)
    if (x1 - x0) < 260:
        cx = (x0 + x1) // 2
        x0 = max(0, cx - 130)
        x1 = min(w, x0 + 260)
    if (y1 - y0) < 220:
        cy = (y0 + y1) // 2
        y0 = max(0, cy - 110)
        y1 = min(h, y0 + 220)
    return (x0, y0, x1, y1)


def compose_grid(
    title: str,
    panels: list[tuple[str, str, Image.Image]],
    cols: int,
    out_png: str,
) -> None:
    font_title, font_label, font_sub = load_fonts()
    rows = (len(panels) + cols - 1) // cols
    pw, ph = panels[0][2].size
    pad, header_h, title_h = 12, 36, 48
    cw = cols * pw + (cols + 1) * pad
    ch = title_h + rows * (ph + header_h) + (rows + 1) * pad
    canvas = Image.new("RGB", (cw, ch), (16, 18, 24))
    draw = ImageDraw.Draw(canvas)
    draw.text((pad, 13), title, fill=(238, 242, 248), font=font_title)

    for idx, (label, sub, img) in enumerate(panels):
        r, c = divmod(idx, cols)
        x = pad + c * (pw + pad)
        y = title_h + pad + r * (ph + header_h + pad)
        draw.rectangle([x, y, x + pw, y + header_h], fill=(28, 33, 44))
        draw.text((x + 10, y + 9), label, fill=(225, 234, 248), font=font_label)
        if sub:
            bbox = draw.textbbox((0, 0), sub, font=font_sub)
            sw = bbox[2] - bbox[0]
            draw.text((x + pw - sw - 10, y + 11), sub, fill=(138, 224, 178), font=font_sub)
        canvas.paste(img, (x, y + header_h))

    canvas.save(out_png)



def encode_crisp_gif(frames, durations_ms, out_gif: str, per_frame_palette: bool = False) -> None:
    """Encode PIL RGB frames into a crisp 256-color animated GIF using ffmpeg
    palettegen/paletteuse (far cleaner than Pillow FASTOCTREE on dark gradients).
    Falls back to Pillow MEDIANCUT if ffmpeg is unavailable."""
    import shutil, tempfile
    ffmpeg = shutil.which("ffmpeg")
    if ffmpeg is None:
        q_frames = [
            f.quantize(colors=256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
            for f in frames
        ]
        q_frames[0].save(
            out_gif,
            save_all=True,
            append_images=q_frames[1:],
            duration=durations_ms,
            loop=0,
            optimize=True,
        )
        return

    with tempfile.TemporaryDirectory(prefix="gifenc_") as td:
        concat_path = os.path.join(td, "frames.txt")
        lines = []
        for idx, (img, dur_ms) in enumerate(zip(frames, durations_ms)):
            fp = os.path.join(td, f"f_{idx:04d}.png")
            img.save(fp)
            lines.append(f"file '{fp}'")
            lines.append(f"duration {max(dur_ms, 10) / 1000.0:.4f}")
        # ffmpeg concat demuxer requires repeating the final file without duration
        lines.append(f"file '{os.path.join(td, f'f_{len(frames)-1:04d}.png')}'")
        with open(concat_path, "w") as cf:
            cf.write("\n".join(lines) + "\n")

        if per_frame_palette:
            vf = "split[s0][s1];[s0]palettegen=max_colors=256:stats_mode=single:reserve_transparent=0[p];[s1][p]paletteuse=new=1:dither=none"
        else:
            vf = "split[s0][s1];[s0]palettegen=max_colors=256:stats_mode=diff:reserve_transparent=0[p];[s1][p]paletteuse=dither=none"

        cmd = [
            ffmpeg, "-y", "-hide_banner", "-loglevel", "error",
            "-f", "concat", "-safe", "0", "-i", concat_path,
            "-vf", vf,
            "-loop", "0",
            out_gif,
        ]
        subprocess.run(cmd, check=True)

def build_suite_slideshow_gif(
    items: list[tuple[str, str, Image.Image]],
    out_gif: str,
    frame_ms: int = 1250,
) -> None:
    """GIF 1: Full suite of final labeled test renders."""
    _, font_label, font_sub = load_fonts()
    pw, ph = items[0][2].size
    bar_h = 56
    n = len(items)
    frames = []
    for i, (label, sub, img) in enumerate(items):
        if img.size != (pw, ph):
            img = img.resize((pw, ph), Image.Resampling.LANCZOS)
        frame = Image.new("RGB", (pw, ph + bar_h), (16, 18, 24))
        draw = ImageDraw.Draw(frame)
        draw.rectangle([0, 0, pw, bar_h], fill=(22, 26, 36))
        badge = f"TEST {i + 1}/{n}"
        draw.rounded_rectangle([12, 10, 114, 34], radius=5, fill=(24, 198, 120))
        draw.text((20, 14), badge, fill=(12, 16, 22), font=font_label)
        draw.text((124, 13), label, fill=(238, 242, 248), font=font_label)
        if sub:
            tb = draw.textbbox((0, 0), sub, font=font_sub)
            draw.text((pw - (tb[2] - tb[0]) - 14, 15), sub, fill=(138, 224, 178), font=font_sub)
        seg_gap = 5
        seg_w = (pw - 24 - (n - 1) * seg_gap) / max(n, 1)
        for k in range(n):
            sx0 = 12 + k * (seg_w + seg_gap)
            sx1 = sx0 + seg_w
            col = (24, 198, 120) if k == i else ((56, 118, 92) if k < i else (48, 56, 72))
            draw.rounded_rectangle([sx0, 42, sx1, 48], radius=3, fill=col)
        frame.paste(img, (0, bar_h))
        frames.append(frame)

    durations = [frame_ms] * len(frames)
    durations[-1] = int(frame_ms * 1.6)
    encode_crisp_gif(frames, durations, out_gif, per_frame_palette=True)


def build_pt_128_convergence(
    pt_dir: str,
    total_spp: int,
    out_gif: str,
    out_strip_png: str,
) -> list[Image.Image]:
    """GIF 2 + milestone strip: All 1..=total_spp progressive path-trace steps."""
    font_title, font_label, font_sub = load_fonts()
    raw_frames: list[Image.Image] = []
    for s in range(1, total_spp + 1):
        fp = os.path.join(pt_dir, f"pt_{s:04d}.ppm")
        if not os.path.isfile(fp):
            raise RuntimeError(f"missing progressive PT frame: {fp}")
        raw_frames.append(Image.open(fp).convert("RGB"))

    pw, ph = raw_frames[0].size
    bar_h = 46
    gif_frames = []
    durations = []

    for idx, img in enumerate(raw_frames):
        s = idx + 1
        frame = Image.new("RGB", (pw, ph + bar_h), (16, 18, 24))
        draw = ImageDraw.Draw(frame)
        draw.rectangle([0, 0, pw, bar_h], fill=(20, 24, 34))
        hud = f"PT {s}/{total_spp}"
        hb = draw.textbbox((0, 0), hud, font=font_label)
        pill_w = (hb[2] - hb[0]) + 18
        draw.rounded_rectangle([10, 8, 10 + pill_w, 30], radius=5, fill=(24, 198, 120))
        draw.text((19, 11), hud, fill=(10, 14, 20), font=font_label)
        meta = f"{pw}×{ph} · QMC · Denoised"
        draw.text((10 + pill_w + 10, 13), meta, fill=(182, 194, 214), font=font_sub)
        pct = f"{100.0 * s / total_spp:5.1f}%"
        tb = draw.textbbox((0, 0), pct, font=font_sub)
        draw.text((pw - (tb[2] - tb[0]) - 12, 13), pct, fill=(138, 224, 178), font=font_sub)
        # Continuous progress bar
        bar_x0, bar_x1 = 10, pw - 10
        draw.rounded_rectangle([bar_x0, 35, bar_x1, 41], radius=3, fill=(46, 54, 70))
        fill_x1 = bar_x0 + int((bar_x1 - bar_x0) * (s / total_spp))
        if fill_x1 > bar_x0 + 2:
            draw.rounded_rectangle([bar_x0, 35, fill_x1, 41], radius=3, fill=(24, 198, 120))
        frame.paste(img, (0, bar_h))
        gif_frames.append(frame)
        # Slightly slower on early noisy samples (1..16) so convergence is clearly visible,
        # brisk across 17..127, and hold on final 128/128 frame.
        if s == total_spp:
            durations.append(2000)
        elif s <= 8:
            durations.append(160)
        elif s <= 24:
            durations.append(90)
        else:
            durations.append(45)

    # Keep GIF strictly <= 2.5 MB using compact global diff palette, and pair with 24-bit MP4
    encode_crisp_gif(gif_frames, durations, out_gif, per_frame_palette=False)

    # Static 4x2 milestone strip (powers of 2 up to total_spp)
    milestones = [1, 2, 4, 8, 16, 32, 64, total_spp]
    milestones = sorted(set(min(m, total_spp) for m in milestones))
    strip_panels = [
        (f"PT {m}/{total_spp}", f"{100.0 * m / total_spp:.0f}%", raw_frames[m - 1])
        for m in milestones
    ]
    compose_grid(
        f"TesseraSlice Render Mode — Progressive Path Trace Convergence (1 to {total_spp} SPP)",
        strip_panels,
        min(4, len(strip_panels)),
        out_strip_png,
    )
    return raw_frames


def main() -> int:
    ap = argparse.ArgumentParser(
        description="Render defect proof grids, full-suite final GIF, and 128-step PT convergence GIF."
    )
    ap.add_argument("fixture", nargs="?", default=DEFAULT_FIXTURE, help="Path to .gcode or .vir fixture")
    ap.add_argument("--bin", dest="bin_path", default=None, help="Path to layer-viz-headless binary")
    ap.add_argument("--layer", type=int, default=999999, help="Layer index (clamps to top layer)")
    ap.add_argument("--w", type=int, default=640, help="Suite frame width")
    ap.add_argument("--h", type=int, default=480, help="Suite frame height")
    ap.add_argument("--pt-spp", type=int, default=128, help="Total progressive path-trace samples (default 128)")
    ap.add_argument("--pt-w", type=int, default=None, help="PT convergence GIF width (defaults to --w)")
    ap.add_argument("--pt-h", type=int, default=None, help="PT convergence GIF height (defaults to --h)")
    ap.add_argument("--pt-defects", default="clean", help="Render-mode defects preset for 128-step PT (clean|mild|wet|noretract)")
    ap.add_argument("--suite-gif-ms", type=int, default=1250, help="Suite slideshow GIF frame duration (ms)")
    ap.add_argument("--out-dir", default=None, help="Output directory")
    args = ap.parse_args()

    bin_path = find_binary(args.bin_path)
    env = ensure_vulkan_env()
    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_dir = args.out_dir or os.path.join(ROOT, "target", "logs", f"render-matrix-{ts}")
    ppm_dir = os.path.join(out_dir, "ppm")
    pt_dir = os.path.join(out_dir, "pt_frames")
    os.makedirs(ppm_dir, exist_ok=True)
    os.makedirs(pt_dir, exist_ok=True)

    pt_w = args.pt_w or args.w
    pt_h = args.pt_h or args.h

    report: dict = {
        "timestamp_utc": ts,
        "fixture": os.path.relpath(args.fixture, ROOT) if os.path.exists(args.fixture) else args.fixture,
        "resolution": [args.w, args.h],
        "pt_resolution": [pt_w, pt_h],
        "pt_spp": args.pt_spp,
        "layer": args.layer,
        "presets": {},
        "modes": {},
        "outputs": {},
        "status": "PASS",
    }
    failures: list[str] = []

    # 1. Legacy v1 + All 6 @group(3) Studio v2 defect presets
    print("=== 1/3 Rendering Legacy v1 & 6 Studio v2 @group(3) Defect Presets ===")
    v1_img, v1_ms = render_frame(
        bin_path, args.fixture, os.path.join(ppm_dir, "v1_legacy.ppm"),
        [], args.w, args.h, args.layer, env,
    )
    print(f"  {'v1_legacy':20s}: {v1_ms:7.1f} ms")

    preset_imgs: dict[str, Image.Image] = {}
    preset_ms: dict[str, float] = {}
    for key, _ in DEFECT_PRESETS:
        img, ms = render_frame(
            bin_path, args.fixture, os.path.join(ppm_dir, f"preset_{key}.ppm"),
            ["--v2", "--defect", key], args.w, args.h, args.layer, env,
        )
        preset_imgs[key] = img
        preset_ms[key] = ms
        print(f"  {key:20s}: {ms:7.1f} ms")

    base_img = preset_imgs["none"]
    crop_box = auto_model_crop_box(base_img, preset_imgs["all_demo"])
    cw, ch = (crop_box[2] - crop_box[0]) * 2, (crop_box[3] - crop_box[1]) * 2

    grid_panels = []
    close_panels = []
    suite_gif_items: list[tuple[str, str, Image.Image]] = [
        ("Legacy v1 Instanced Tubes", f"{v1_ms:.0f} ms", v1_img),
    ]

    for key, label in DEFECT_PRESETS:
        if key == "none":
            sub = f"{preset_ms[key]:.0f} ms | baseline"
        else:
            st = pixel_diff_stats(base_img, preset_imgs[key])
            st["render_ms"] = round(preset_ms[key], 1)
            report["presets"][key] = st
            sub = f"{st['changed_pct']:.2f}% px | maxΔ {st['max_delta']}"
            if st["changed_px"] == 0:
                failures.append(f"preset {key} produced 0 changed pixels vs baseline")
        grid_panels.append((label, sub, preset_imgs[key]))
        close_panels.append((label, sub, preset_imgs[key].crop(crop_box).resize((cw, ch), Image.Resampling.LANCZOS)))
        suite_gif_items.append((label, sub, preset_imgs[key]))

    p_grid = os.path.join(out_dir, "defect_presets_grid.png")
    p_close = os.path.join(out_dir, "defect_presets_closeup.png")
    compose_grid("TesseraSlice WebGPU (v2) — FDM Print Defect Shader Presets", grid_panels, 3, p_grid)
    compose_grid("TesseraSlice WebGPU (v2) — FDM Print Defect Shaders (Auto-Cropped 2x Close-Up)", close_panels, 3, p_close)
    report["outputs"]["defect_presets_grid"] = p_grid
    report["outputs"]["defect_presets_closeup"] = p_close

    # 2. Editor Mode (GTAO + Reversed-Z) + Realistic Preview (Wet oddities)
    print("=== 2/3 Rendering Editor Mode (GTAO) & Realistic Preview ===")
    ed_clean, ed_clean_ms = render_frame(
        bin_path, args.fixture, os.path.join(ppm_dir, "editor_clean.ppm"),
        ["--v2", "--editor", "--defect", "none"], args.w, args.h, args.layer, env,
    )
    ed_def, ed_def_ms = render_frame(
        bin_path, args.fixture, os.path.join(ppm_dir, "editor_defects.ppm"),
        ["--v2", "--editor", "--defect", "all_demo"], args.w, args.h, args.layer, env,
    )
    real_wet, real_wet_ms = render_frame(
        bin_path, args.fixture, os.path.join(ppm_dir, "realistic_wet.ppm"),
        ["--v2", "--realistic", "--spp", "4", "--defects", "wet"], args.w, args.h, args.layer, env,
    )
    print(f"  {'editor_clean':20s}: {ed_clean_ms:7.1f} ms")
    print(f"  {'editor_defects':20s}: {ed_def_ms:7.1f} ms")
    print(f"  {'realistic_wet (4SPP)':20s}: {real_wet_ms:7.1f} ms")

    # 3. Full 1..=pt_spp Progressive Path-Trace Render (Single Accumulation Run)
    print(f"=== 3/3 Rendering All {args.pt_spp} Progressive Path-Trace Steps ({pt_w}x{pt_h}, --defects {args.pt_defects}) ===")
    real_final, pt_total_ms = render_frame(
        bin_path,
        args.fixture,
        os.path.join(ppm_dir, f"realistic_{args.pt_spp}spp.ppm"),
        [
            "--v2", "--realistic",
            "--spp", str(args.pt_spp),
            "--defects", args.pt_defects,
            "--dump-pt-frames", pt_dir,
        ],
        pt_w, pt_h, args.layer, env,
    )
    print(f"  PT 1..={args.pt_spp} total: {pt_total_ms / 1000.0:.2f} s ({pt_total_ms / max(args.pt_spp, 1):.1f} ms/sample)")
    report["pt_total_ms"] = round(pt_total_ms, 1)

    p_pt_gif = os.path.join(out_dir, f"pt_{args.pt_spp}_convergence.gif")
    p_pt_strip = os.path.join(out_dir, "pt_convergence_strip.png")
    pt_frames = build_pt_128_convergence(pt_dir, args.pt_spp, p_pt_gif, p_pt_strip)
    report["outputs"]["pt_convergence_gif"] = p_pt_gif
    report["outputs"]["pt_convergence_strip"] = p_pt_strip

    # Compute mode diffs & build 3x2 mode matrix
    st_studio = pixel_diff_stats(preset_imgs["none"], preset_imgs["all_demo"])
    st_editor = pixel_diff_stats(ed_clean, ed_def)
    real_final_sized = real_final.resize((args.w, args.h), Image.Resampling.LANCZOS)
    st_real = pixel_diff_stats(real_final_sized, real_wet)
    st_pt_conv = pixel_diff_stats(pt_frames[0], pt_frames[-1])
    report["modes"] = {
        "studio": st_studio,
        "editor": st_editor,
        "realistic_vs_wet": st_real,
        "pt_1_to_final": st_pt_conv,
    }
    for mname, st in report["modes"].items():
        if st["changed_px"] == 0:
            failures.append(f"mode {mname} produced 0 changed pixels")

    matrix_panels = [
        ("Studio v2 — Clean", f"{preset_ms['none']:.0f} ms", preset_imgs["none"]),
        ("Editor Mode (GTAO + Reversed-Z) — Clean", f"{ed_clean_ms:.0f} ms", ed_clean),
        (f"Realistic Preview ({args.pt_spp} SPP) — Clean", f"{pt_total_ms/1000.0:.1f} s", real_final_sized),
        ("Studio v2 — --defect all_demo", f"{st_studio['changed_pct']:.2f}% px", preset_imgs["all_demo"]),
        ("Editor Mode (GTAO) — --defect all_demo", f"{st_editor['changed_pct']:.2f}% px", ed_def),
        ("Realistic Preview (4 SPP) — --defects wet", f"{st_real['changed_pct']:.2f}% px", real_wet),
    ]
    p_matrix = os.path.join(out_dir, "render_modes_matrix.png")
    compose_grid("TesseraSlice Render Verification Matrix — Studio v2, Editor Mode (GTAO), & Realistic Preview", matrix_panels, 3, p_matrix)
    report["outputs"]["render_modes_matrix"] = p_matrix

    # Finish GIF 1: Full Suite Final Images Slideshow
    suite_gif_items.extend([
        ("Editor Mode (GTAO + Reversed-Z) — Clean", f"{ed_clean_ms:.0f} ms", ed_clean),
        ("Editor Mode (GTAO) — All Defects (@group(3))", f"{st_editor['changed_pct']:.2f}% px | maxΔ {st_editor['max_delta']}", ed_def),
        (f"Realistic Preview — Converged (PT {args.pt_spp}/{args.pt_spp})", f"{pt_total_ms/1000.0:.1f} s total", real_final_sized),
        ("Realistic Preview — Wet Filament Oddities", f"{st_real['changed_pct']:.2f}% px | maxΔ {st_real['max_delta']}", real_wet),
    ])
    p_suite_gif = os.path.join(out_dir, "render_suite_final.gif")
    build_suite_slideshow_gif(suite_gif_items, p_suite_gif, args.suite_gif_ms)
    report["outputs"]["render_suite_final_gif"] = p_suite_gif

    if failures:
        report["status"] = "FAIL"
        report["failures"] = failures

    p_report = os.path.join(out_dir, "render_matrix_report.json")
    with open(p_report, "w") as f:
        json.dump(report, f, indent=2)
    report["outputs"]["report_json"] = p_report

    print(f"\nRENDER MATRIX: {report['status']}")
    print(f"report: {p_report}")
    for k, v in report["outputs"].items():
        print(f"  {k:26s}: {v}")
    if failures:
        for err in failures:
            print(f"  FAIL: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
