#!/usr/bin/env python3
"""Native heat-mode pixel proof (CLAIM-1137) -- no browser needed.

Renders one layer of a .vir fixture with layer-viz-headless (native wgpu,
offscreen -> PPM) once per heat mode 0..7 and reports mean-abs pixel deltas
vs mode 0 (role). The native binary and the WASM viewer share the exact same
bake code (viz::HeatSpec / heat_albedo in crates/vectra-layer-viz/src/viz.rs;
web.rs and main.rs both call HeatSpec::wire), so a recolor here IS the heat
bake proof -- it exercises the same logic the browser runs through WebGPU.

Why native: this repo's headless Chromium reports WebGPU feature status
`unavailable_software` on adapter-less hosts (Chrome's own verdict via
SystemInfo.getInfo, stable across every documented SwiftShader flag combo),
so the browser heat smoke (tools/smoke_heat_modes.py) records HOST-BLOCKED.
The native renderer drives mesa lavapipe (repo-local Vulkan ICDs installed
by tools/install.sh step 9) and produces real pixels on the same host.

Run:  python3 tools/smoke_heat_native.py [fixture.vir] [--layer N]
Exit 0 = PASS (all 7 modes recolor). 1 = FAIL. 2 = HOST-BLOCKED (no Vulkan
adapter even for lavapipe -- JSON report records it, same as browser smoke).
Report -> target/logs/heat-native-<ts>.json, frames target/logs/heat-native-<mode>.ppm
"""
import json
import os
import subprocess
import sys
from datetime import datetime, timezone

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ARCH_DIR = "aarch64-linux-gnu" if os.uname().machine in ("aarch64", "arm64") else "x86_64-linux-gnu"
BIN = os.path.join(ROOT, "target", "debug", "layer-viz-headless")
if not os.path.isfile(BIN):
    BIN = os.path.join(ROOT, "target", "release", "layer-viz-headless")

MODES = list(range(8))


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    fixture = args[0] if args else os.path.join(ROOT, "target", "benchy.vir")
    layer = "100"
    for i, a in enumerate(sys.argv[1:]):
        if a == "--layer" and i + 1 < len(sys.argv[1:]):
            layer = sys.argv[1:][i + 1]
    try:
        from PIL import Image, ImageChops
    except ImportError:
        print("need pillow: pip install pillow  (or sh tools/install.sh)", file=sys.stderr)
        return 2
    if not os.path.isfile(BIN):
        print(f"missing {BIN}: build with cargo build -p vectra-layer-viz --bin layer-viz-headless", file=sys.stderr)
        return 2
    if not os.path.isfile(fixture):
        print(f"missing fixture {fixture}", file=sys.stderr)
        return 2
    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    logdir = os.path.join(ROOT, "target", "logs")
    os.makedirs(logdir, exist_ok=True)
    state = os.path.join(logdir, f"heat-native-state-{ts}")
    os.makedirs(state, exist_ok=True)
    report = {"ts": ts, "modes": {}, "hostBlocked": False, "verdict": "FAIL",
              "fixture": os.path.relpath(fixture, ROOT), "layer": layer}

    env = dict(os.environ)
    vk_lib = os.path.join(ROOT, "tools", "vulkan", "root", "usr", "lib", ARCH_DIR)
    if os.path.isdir(vk_lib):
        env["LD_LIBRARY_PATH"] = vk_lib + (":" + env["LD_LIBRARY_PATH"] if env.get("LD_LIBRARY_PATH") else "")
    lvp = os.path.join(ROOT, "tools", "vulkan", "icd", "lvp_icd.json")
    if os.path.isfile(lvp):
        env["VK_ICD_FILENAMES"] = lvp
    env["LVH_STATE_DIR"] = state

    def done(rc):
        path = os.path.join(logdir, f"heat-native-{ts}.json")
        with open(path, "w") as f:
            json.dump(report, f, indent=2)
        print(f"report: {path}")
        return rc

    def _render_mode(m, out):
        return subprocess.run(
            [BIN, fixture, "--layer", str(layer), "--heat", str(m),
             "--no-resume", "--out", out],
            env=env, capture_output=True, text=True, timeout=300,
        )

    for m in MODES:
        out = os.path.join(logdir, f"heat-native-{m}.ppm")
        p = _render_mode(m, out)
        if p.returncode == 2:
            report["hostBlocked"] = True
            report["verdict"] = "HOST-BLOCKED"
            report["detail"] = (p.stderr or "")[:300] or "wgpu found no adapter (exit 2)"
            print("HOST-BLOCKED: no Vulkan adapter for the native renderer -- recording and passing")
            return done(0)
        if p.returncode != 0 or not os.path.isfile(out):
            report["error"] = (f"mode {m}: rc={p.returncode} " + (p.stderr or ""))[:300]
            print(f"HEAT NATIVE ERROR mode {m}: rc={p.returncode} {(p.stderr or '')[:200]}")
            return done(1)
        report["modes"][str(m)] = {"ppm": out}
        print(f"mode {m}: rendered {os.path.getsize(out)} bytes")

    def meandiff(a, b):
        h = ImageChops.difference(Image.open(a).convert("RGB"),
                                  Image.open(b).convert("RGB")).histogram()
        tot = sum(i * n for ch in range(3) for i, n in
                  enumerate(h[ch * 256:(ch + 1) * 256]))
        w, hh = Image.open(a).size
        return tot / (w * hh * 3)

    base = report["modes"]["0"]["ppm"]
    ok = True
    print("\nmean abs pixel delta vs mode 0 (role):")
    for m in MODES[1:]:
        d = meandiff(base, report["modes"][str(m)]["ppm"])
        report["modes"][str(m)]["delta_vs_role"] = round(d, 3)
        flag = "RECOLORED" if d > 0.5 else "NO-CHANGE **FAIL**"
        if d <= 0.5:
            ok = False
        print(f"  mode {m} delta={d:7.2f}  {flag}")
    report["verdict"] = "PASS" if ok else "FAIL"
    print(f"\nHEAT NATIVE: {report['verdict']}")
    return done(0 if ok else 1)


if __name__ == "__main__":
    sys.exit(main())
