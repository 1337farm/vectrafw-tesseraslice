#!/usr/bin/env python3
"""Automated WebGPU Render & Multi-Pass Timeline Proof Suite.

Drives `layer-viz-headless` (native wgpu, offscreen -> PPM) to verify and
visualize every v2 rendering mode, modular @group(3) FDM defect preset, and
multi-pass progressive rendering step:

  1. `defect_presets_grid.png`     - 3x2 full-plate comparison of 6 defect presets
  2. `defect_presets_closeup.png`  - 3x2 auto-cropped 2x close-up around the model
  3. `render_modes_matrix.png`     - 3x2 matrix: Studio v2, Editor (GTAO), Realistic
  4. `multipass_timeline.png`      - 4x2 numbered filmstrip of each render pass
  5. `multipass_timeline.gif`      - Looping animated GIF stepping through each pass
  6. `render_matrix_report.json`   - Structured pixel-delta & timing pass/fail report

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
    ("none", "1. Baseline (Clean Print)"),
    ("wet_filament", "2. Wet Filament + Under-Extrusion"),
    ("warped_shift", "3. Warping + Elephant's Foot + Layer Shift"),
    ("ringing_vfa", "4. Ringing / Ghosting + VFAs + Z-Banding"),
    ("stringing_overhang", "5. Stringing + Overhang Sag + Blobs"),
    ("all_demo", "6. All Defects Combined (Demo)"),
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
            ImageFont.truetype(bold, 21),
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
    """Find tight crop around the printed model using pixel deltas between clean & defect frames."""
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
    # Enforce minimum 260x220 box while staying inside frame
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


def build_multipass_timeline(
    stages: list[dict],
    out_png: str,
    out_gif: str,
    gif_duration_ms: int,
) -> None:
    """Build both a numbered multi-pass timeline filmstrip PNG and an animated looping GIF."""
    font_title, font_label, font_sub = load_fonts()
    n = len(stages)
    pw, ph = stages[0]["img"].size

    # 1. Animated GIF: each frame gets a clean header bar, pass progress pills, and render timing
    gif_frames = []
    bar_h = 56
    for i, st in enumerate(stages):
        frame = Image.new("RGB", (pw, ph + bar_h), (16, 18, 24))
        draw = ImageDraw.Draw(frame)
        draw.rectangle([0, 0, pw, bar_h], fill=(22, 26, 36))
        # Pass badge
        badge = f"PASS {i + 1}/{n}"
        draw.rounded_rectangle([12, 10, 108, 34], radius=5, fill=(24, 198, 120))
        draw.text((22, 14), badge, fill=(12, 16, 22), font=font_label)
        draw.text((120, 13), st["label"], fill=(238, 242, 248), font=font_label)
        timing = f"{st['ms']:.0f} ms"
        tb = draw.textbbox((0, 0), timing, font=font_sub)
        draw.text((pw - (tb[2] - tb[0]) - 14, 15), timing, fill=(138, 224, 178), font=font_sub)

        # Progress bar segments along bottom of header
        seg_gap = 6
        seg_w = (pw - 24 - (n - 1) * seg_gap) / n
        for k in range(n):
            sx0 = 12 + k * (seg_w + seg_gap)
            sx1 = sx0 + seg_w
            col = (24, 198, 120) if k <= i else (52, 60, 76)
            draw.rounded_rectangle([sx0, 42, sx1, 48], radius=3, fill=col)

        frame.paste(st["img"], (0, bar_h))
        gif_frames.append(frame)

    durations = [gif_duration_ms] * len(gif_frames)
    durations[-1] = int(gif_duration_ms * 1.8)  # brief hold on final converged pass
    gif_frames[0].save(
        out_gif,
        save_all=True,
        append_images=gif_frames[1:],
        duration=durations,
        loop=0,
        optimize=True,
    )

    # 2. Static Filmstrip Timeline PNG (4 columns x 2 rows)
    cols = min(4, n)
    rows = (n + cols - 1) // cols
    tw, th = 420, int(420 * ph / pw)
    pad, header_h, title_h = 16, 44, 52
    cw = cols * tw + (cols + 1) * pad
    ch = title_h + rows * (th + header_h) + (rows + 1) * pad
    sheet = Image.new("RGB", (cw, ch), (16, 18, 24))
    draw = ImageDraw.Draw(sheet)
    draw.text(
        (pad, 14),
        "TesseraSlice Multi-Pass Render Pipeline Timeline (v1 -> Studio v2 -> Editor GTAO -> Realistic Path Trace)",
        fill=(238, 242, 248),
        font=font_title,
    )

    for i, st in enumerate(stages):
        r, c = divmod(i, cols)
        x = pad + c * (tw + pad)
        y = title_h + pad + r * (th + header_h + pad)
        draw.rectangle([x, y, x + tw, y + header_h], fill=(28, 33, 44))
        draw.rounded_rectangle([x + 8, y + 9, x + 52, y + 33], radius=4, fill=(24, 198, 120))
        draw.text((x + 15, y + 13), f"P{i + 1}", fill=(12, 16, 22), font=font_label)
        draw.text((x + 60, y + 8), st["short"], fill=(230, 238, 248), font=font_label)
        draw.text((x + 60, y + 25), f"{st['ms']:.0f} ms  |  {st['note']}", fill=(150, 168, 192), font=font_sub)
        thumb = st["img"].resize((tw, th), Image.Resampling.LANCZOS)
        sheet.paste(thumb, (x, y + header_h))
        # Draw subtle forward arrow between sequential passes on the same row
        if c < cols - 1 and i + 1 < n:
            ax = x + tw + 3
            ay = y + header_h + th // 2
            draw.polygon([(ax, ay - 7), (ax + 10, ay), (ax, ay + 7)], fill=(24, 198, 120))

    sheet.save(out_png)


def main() -> int:
    ap = argparse.ArgumentParser(description="Render visual defect matrix & multi-pass pipeline timeline.")
    ap.add_argument("fixture", nargs="?", default=DEFAULT_FIXTURE, help="Path to .gcode or .vir fixture")
    ap.add_argument("--bin", dest="bin_path", default=None, help="Path to layer-viz-headless binary")
    ap.add_argument("--layer", type=int, default=999999, help="Layer index (clamps to top layer)")
    ap.add_argument("--w", type=int, default=640, help="Frame width")
    ap.add_argument("--h", type=int, default=480, help="Frame height")
    ap.add_argument("--spp-steps", default="1,4,8", help="Comma-separated SPP counts for Realistic timeline")
    ap.add_argument("--gif-ms", type=int, default=1100, help="GIF frame duration in milliseconds")
    ap.add_argument("--out-dir", default=None, help="Output directory for PNGs, GIF, and JSON report")
    ap.add_argument("--skip-presets", action="store_true")
    ap.add_argument("--skip-modes", action="store_true")
    ap.add_argument("--skip-timeline", action="store_true")
    args = ap.parse_args()

    bin_path = find_binary(args.bin_path)
    env = ensure_vulkan_env()
    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out_dir = args.out_dir or os.path.join(ROOT, "target", "logs", f"render-matrix-{ts}")
    ppm_dir = os.path.join(out_dir, "ppm")
    os.makedirs(ppm_dir, exist_ok=True)

    spp_steps = [int(x.strip()) for x in args.spp_steps.split(",") if x.strip()]
    report: dict = {
        "timestamp_utc": ts,
        "fixture": os.path.relpath(args.fixture, ROOT) if os.path.exists(args.fixture) else args.fixture,
        "resolution": [args.w, args.h],
        "layer": args.layer,
        "presets": {},
        "modes": {},
        "timeline": [],
        "outputs": {},
        "status": "PASS",
    }
    failures: list[str] = []

    preset_imgs: dict[str, Image.Image] = {}
    preset_ms: dict[str, float] = {}

    # 1. Modular @group(3) Defect Presets Grid + Auto-Cropped Close-up
    if not args.skip_presets:
        print("=== 1/3 Rendering @group(3) FDM Defect Presets (Studio v2) ===")
        for key, label in DEFECT_PRESETS:
            img, ms = render_frame(
                bin_path, args.fixture, os.path.join(ppm_dir, f"preset_{key}.ppm"),
                ["--v2", "--defect", key], args.w, args.h, args.layer, env,
            )
            preset_imgs[key] = img
            preset_ms[key] = ms
            print(f"  {key:20s}: {ms:7.1f} ms")

        base_img = preset_imgs["none"]
        grid_panels = []
        close_panels = []
        crop_box = auto_model_crop_box(base_img, preset_imgs["all_demo"])
        cw = (crop_box[2] - crop_box[0]) * 2
        ch = (crop_box[3] - crop_box[1]) * 2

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
            cropped = preset_imgs[key].crop(crop_box).resize((cw, ch), Image.Resampling.LANCZOS)
            close_panels.append((label, sub, cropped))

        p_grid = os.path.join(out_dir, "defect_presets_grid.png")
        p_close = os.path.join(out_dir, "defect_presets_closeup.png")
        compose_grid("TesseraSlice WebGPU (v2) — FDM Print Defect Shader Presets", grid_panels, 3, p_grid)
        compose_grid("TesseraSlice WebGPU (v2) — FDM Print Defect Shaders (Auto-Cropped 2x Close-Up)", close_panels, 3, p_close)
        report["outputs"]["defect_presets_grid"] = p_grid
        report["outputs"]["defect_presets_closeup"] = p_close

    # 2. Multi-Mode Verification Matrix (Studio v2, Editor GTAO, Realistic Preview)
    mode_cache: dict[str, tuple[Image.Image, float]] = {}
    if not args.skip_modes:
        print("=== 2/3 Rendering 3-Mode Verification Matrix ===")
        mode_specs = [
            ("studio_clean", ["--v2", "--defect", "none"]),
            ("studio_defects", ["--v2", "--defect", "all_demo"]),
            ("editor_clean", ["--v2", "--editor", "--defect", "none"]),
            ("editor_defects", ["--v2", "--editor", "--defect", "all_demo"]),
            ("realistic_clean", ["--v2", "--realistic", "--spp", str(spp_steps[0]), "--defects", "clean"]),
            ("realistic_wet", ["--v2", "--realistic", "--spp", str(spp_steps[0]), "--defects", "wet"]),
        ]
        for key, extra in mode_specs:
            if key == "studio_clean" and "none" in preset_imgs:
                mode_cache[key] = (preset_imgs["none"], preset_ms["none"])
            elif key == "studio_defects" and "all_demo" in preset_imgs:
                mode_cache[key] = (preset_imgs["all_demo"], preset_ms["all_demo"])
            else:
                img, ms = render_frame(
                    bin_path, args.fixture, os.path.join(ppm_dir, f"mode_{key}.ppm"),
                    extra, args.w, args.h, args.layer, env,
                )
                mode_cache[key] = (img, ms)
                print(f"  {key:20s}: {ms:7.1f} ms")

        mode_pairs = [
            ("studio", "studio_clean", "studio_defects"),
            ("editor", "editor_clean", "editor_defects"),
            ("realistic", "realistic_clean", "realistic_wet"),
        ]
        for mname, k_a, k_b in mode_pairs:
            st = pixel_diff_stats(mode_cache[k_a][0], mode_cache[k_b][0])
            report["modes"][mname] = st
            if st["changed_px"] == 0:
                failures.append(f"mode {mname} produced 0 changed pixels between clean and defect")

        matrix_panels = [
            ("Studio v2 — Clean", f"{mode_cache['studio_clean'][1]:.0f} ms", mode_cache["studio_clean"][0]),
            ("Editor Mode (GTAO + Reversed-Z) — Clean", f"{mode_cache['editor_clean'][1]:.0f} ms", mode_cache["editor_clean"][0]),
            (f"Realistic Preview ({spp_steps[0]} SPP) — Clean", f"{mode_cache['realistic_clean'][1]:.0f} ms", mode_cache["realistic_clean"][0]),
            ("Studio v2 — --defect all_demo", f"{report['modes']['studio']['changed_pct']:.2f}% px", mode_cache["studio_defects"][0]),
            ("Editor Mode (GTAO) — --defect all_demo", f"{report['modes']['editor']['changed_pct']:.2f}% px", mode_cache["editor_defects"][0]),
            (f"Realistic Preview ({spp_steps[0]} SPP) — --defects wet", f"{report['modes']['realistic']['changed_pct']:.2f}% px", mode_cache["realistic_wet"][0]),
        ]
        p_matrix = os.path.join(out_dir, "render_modes_matrix.png")
        compose_grid("TesseraSlice Render Verification Matrix — Studio v2, Editor Mode (GTAO), & Realistic Preview", matrix_panels, 3, p_matrix)
        report["outputs"]["render_modes_matrix"] = p_matrix

    # 3. Multi-Pass Pipeline Timeline Filmstrip PNG + Animated GIF
    if not args.skip_timeline:
        print("=== 3/3 Rendering Multi-Pass Pipeline Timeline & GIF ===")
        stages: list[dict] = []

        def add_stage(key: str, short: str, label: str, note: str, extra: list[str]):
            if key in mode_cache:
                img, ms = mode_cache[key]
            else:
                img, ms = render_frame(
                    bin_path, args.fixture, os.path.join(ppm_dir, f"pass_{key}.ppm"),
                    extra, args.w, args.h, args.layer, env,
                )
                print(f"  pass {key:18s}: {ms:7.1f} ms")
            stages.append({"key": key, "short": short, "label": label, "note": note, "img": img, "ms": ms})
            report["timeline"].append({"pass": len(stages), "key": key, "label": label, "render_ms": round(ms, 1)})

        add_stage("v1", "Legacy v1 Tubes", "Legacy v1 Instanced Tubes (Baseline)", "Direct v1", [])
        add_stage("studio_clean", "Studio v2 + Shadows", "Studio v2 Swept Hulls + 2048px Shadow Map", "Swept + PCF", ["--v2", "--defect", "none"])
        add_stage("editor_clean", "Editor Mode (GTAO)", "Editor Mode: Reversed-Z + Dual-Scale GTAO + PBR Neutral", "GTAO + PEI", ["--v2", "--editor", "--defect", "none"])
        add_stage("editor_defects", "Editor + FDM Defects", "Editor Mode + @group(3) Modular FDM Defects", "18-defect shader", ["--v2", "--editor", "--defect", "all_demo"])
        for spp in spp_steps:
            ck = "realistic_clean" if spp == spp_steps[0] and "realistic_clean" in mode_cache else f"pt_spp_{spp}"
            add_stage(
                ck,
                f"Realistic ({spp} SPP)",
                f"Realistic Preview — Progressive Path Trace ({spp} SPP)",
                f"BVH PT {spp} SPP",
                ["--v2", "--realistic", "--spp", str(spp), "--defects", "clean"],
            )
        final_spp = spp_steps[-1]
        add_stage(
            f"pt_spp_{final_spp}_wet",
            f"Realistic ({final_spp} SPP + Wet)",
            f"Realistic Preview ({final_spp} SPP) + Wet Filament Oddities",
            "PT + 3D oddities",
            ["--v2", "--realistic", "--spp", str(final_spp), "--defects", "wet"],
        )

        p_tl_png = os.path.join(out_dir, "multipass_timeline.png")
        p_tl_gif = os.path.join(out_dir, "multipass_timeline.gif")
        build_multipass_timeline(stages, p_tl_png, p_tl_gif, args.gif_ms)
        report["outputs"]["multipass_timeline_png"] = p_tl_png
        report["outputs"]["multipass_timeline_gif"] = p_tl_gif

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
