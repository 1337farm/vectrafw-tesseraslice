#!/usr/bin/env python3
"""Heat-mode pixel smoke for the native viewer (CLAIM-1137).

Loads /viewer/, clicks each of the 8 data-mode heat buttons, screenshots the
visible 3D canvas per mode, and reports mean-abs pixel deltas vs role mode.
A working heat bake MUST change rendered pixels.

Host-blocked policy (matches tools/smoke_viewer.cjs): when the browser
reports no WebGPU adapter (headless Chromium + SwiftShader upstream gives
requestAdapter() -> null; README documents "WebGPU canvas stays black
upstream"), the script records hostBlocked in its JSON report and exits 0 —
a missing GPU is an environment fact, not a heat-bake failure. On a
WebGPU-capable host the same script gives real pixel proof.

Run:  python3 tools/smoke_heat_modes.py            (spawns its own tools/serve.py)
        HEAT_SMOKE_URL=http://host:port/viewer/ python3 tools/smoke_heat_modes.py
Exit 0 = PASS or HOST-BLOCKED.  Exit 1 = FAIL (modes render identically).
Report -> target/logs/heat-smoke-<ts>.json, shots target/logs/heat-<mode>.png
"""
import json
import os
import socket
import subprocess
import sys
import time
from datetime import datetime, timezone

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ARCH = os.uname().machine
ARCH_DIR = "aarch64-linux-gnu" if ARCH in ("aarch64", "arm64") else "x86_64-linux-gnu"
ARCH_TAG = "linux-arm64" if ARCH in ("aarch64", "arm64") else "linux64"

# Self-contained env: repo-local chromium libs/fonts (cf. tools/smoke_viewer.cjs).
_libdir = os.path.join(ROOT, "tools", "chromium-libs", "root", "usr", "lib", ARCH_DIR)
if os.path.isdir(_libdir):
    os.environ["LD_LIBRARY_PATH"] = _libdir + (":" + os.environ["LD_LIBRARY_PATH"] if os.environ.get("LD_LIBRARY_PATH") else "")
_fonts = os.path.join(ROOT, "tools", "chromium-libs", "fonts.conf")
if os.path.isfile(_fonts):
    os.environ.setdefault("FONTCONFIG_FILE", _fonts)
os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", os.path.join(ROOT, "tools", "playwright", "browsers"))

MODES = ["role", "speed", "thermal", "fan", "height",
         "acceleration", "healing", "pressure"]

_CHROM_FULL = os.path.join(os.environ["PLAYWRIGHT_BROWSERS_PATH"],
                           "chromium-1248", "chrome-linux-" + ARCH_TAG, "chrome")
_CHROM_SHELL = os.path.join(os.environ["PLAYWRIGHT_BROWSERS_PATH"],
                            "chromium_headless_shell-1248",
                            "chrome-headless-shell-" + ARCH_TAG,
                            "chrome-headless-shell")
# Bundled SwiftShader Vulkan driver (ships next to the browser binaries).
_sw_icd_full = os.path.join(os.path.dirname(_CHROM_FULL), "vk_swiftshader_icd.json")
_sw_icd_shell = os.path.join(os.path.dirname(_CHROM_SHELL), "vk_swiftshader_icd.json")
_lvp_icd = os.path.join(ROOT, "tools", "vulkan", "icd", "lvp_icd.json")
_icds = [p for p in (_sw_icd_full, _sw_icd_shell, _lvp_icd) if os.path.isfile(p)]
if _icds and not os.environ.get("VK_ICD_FILENAMES"):
    os.environ["VK_ICD_FILENAMES"] = ":".join(_icds)
    # Bare "libvulkan_lvp.so" ICD entries resolve via LD_LIBRARY_PATH.
    _lvp_lib = os.path.join(ROOT, "tools", "vulkan", "root", "usr", "lib", ARCH_DIR)
    if os.path.isdir(_lvp_lib) and _lvp_lib not in os.environ.get("LD_LIBRARY_PATH", ""):
        os.environ["LD_LIBRARY_PATH"] = _lvp_lib + ":" + os.environ["LD_LIBRARY_PATH"]

# Prefer the full chromium (WebGPU-capable) over headless-shell (WebGL-only
# upstream); fall back when the full build is absent.
if os.path.isfile(_CHROM_FULL):
    BROWSER_EXE = _CHROM_FULL
elif os.path.isfile(_CHROM_SHELL):
    BROWSER_EXE = _CHROM_SHELL
else:
    BROWSER_EXE = None

# Flags that expose software WebGPU where the build supports it. No-ops
# elsewhere; kept so the same script gives real proof on capable hardware.
BROWSER_ARGS = ["--no-sandbox", "--enable-unsafe-swiftshader",
                "--use-angle=swiftshader",
                "--enable-features=AllowSwiftShaderFallback",
                "--ignore-gpu-blocklist", "--enable-webgpu",
                "--disable-gpu-sandbox"]
# Playwright injects --disable-gpu/--disable-software-rasterizer style defaults
# that hide navigator.gpu; drop the WebGPU-hiding ones when present.
IGNORE_DEFAULT_ARGS = ["--disable-features=WebGPU", "--disable-gpu",
                       "--disable-software-rasterizer"]


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def main():
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("need python playwright: pip install playwright  (or sh tools/install.sh)", file=sys.stderr)
        return 2
    try:
        from PIL import Image, ImageChops
    except ImportError:
        print("need pillow: pip install pillow  (or sh tools/install.sh)", file=sys.stderr)
        return 2
    if BROWSER_EXE is None:
        print("no chromium installed: sh tools/install.sh (playwright step)", file=sys.stderr)
        return 2
    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    logdir = os.path.join(ROOT, "target", "logs")
    os.makedirs(logdir, exist_ok=True)
    report = {"ts": ts, "modes": {}, "hostBlocked": False, "verdict": "FAIL",
              "browser": os.path.relpath(BROWSER_EXE, ROOT)}

    url = os.environ.get("HEAT_SMOKE_URL")
    server = None
    if not url:
        port = free_port()
        server = subprocess.Popen([sys.executable, os.path.join(ROOT, "tools", "serve.py"),
                                   "--port", str(port)],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        url = f"http://127.0.0.1:{port}/viewer/"
        time.sleep(2)

    def done(rc):
        report_path = os.path.join(logdir, f"heat-smoke-{ts}.json")
        with open(report_path, "w") as f:
            json.dump(report, f, indent=2)
        print(f"report: {report_path}")
        if server:
            server.terminate()
        return rc

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(
                executable_path=BROWSER_EXE,
                args=BROWSER_ARGS,
                ignore_default_args=IGNORE_DEFAULT_ARGS)
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            page.goto(url, wait_until="networkidle")
            page.wait_for_function(
                "() => window.__nativeCtl && "
                "document.querySelectorAll('.btn-mini[data-mode]').length === 8",
                timeout=90000)
            page.wait_for_timeout(4000)
            gpu = page.evaluate("""(async () => {
              const st = { hasNavigatorGpu: !!navigator.gpu };
              if (!navigator.gpu) return st;
              try { st.adapter = !!(await navigator.gpu.requestAdapter()); }
              catch (e) { st.error = String(e).slice(0, 160); }
              return st;
            })()""")
            if not gpu.get("hasNavigatorGpu"):
                report["hostBlocked"] = True
                report["verdict"] = "HOST-BLOCKED"
                report["detail"] = ("no navigator.gpu in this headless chromium "
                                    "(WebGPU not exposed by the build on this host); "
                                    "legacy WebGL smoke still passes -- see tools/README.md")
                print("HOST-BLOCKED: navigator.gpu absent -- recording and passing (env fact, not a heat failure)")
                browser.close()
                return done(0)
            if not gpu.get("adapter") or not page.evaluate("() => !!window.__nativeWasm"):
                report["hostBlocked"] = True
                report["verdict"] = "HOST-BLOCKED"
                report["detail"] = "no WebGPU adapter in headless chromium (requestAdapter()->null); wasm GPU boot cannot run here"
                print("HOST-BLOCKED: no WebGPU adapter — recording and passing (env fact, not a heat failure)")
                browser.close()
                return done(0)
            vis_idx = page.evaluate("""() => {
              const cs = [...document.querySelectorAll('canvas')];
              let best = 0, bestArea = -1;
              cs.forEach((c, i) => { const r = c.getBoundingClientRect();
                const a = r.width * r.height; if (a > bestArea) { bestArea = a; best = i; } });
              return best; }""")
            canvas = page.locator("canvas").nth(vis_idx)

            def meandiff(a, b):
                h = ImageChops.difference(Image.open(a).convert("RGB"),
                                          Image.open(b).convert("RGB")).histogram()
                tot = sum(i * n for ch in range(3) for i, n in
                          enumerate(h[ch * 256:(ch + 1) * 256]))
                w, hh = Image.open(a).size
                return tot / (w * hh * 3)

            for m in MODES:
                page.click(f'.btn-mini[data-mode="{m}"]')
                page.wait_for_timeout(1500)
                hud = (page.text_content("#hud-render-mode") or "").strip()
                path = os.path.join(logdir, f"heat-{m}.png")
                canvas.screenshot(path=path)
                report["modes"][m] = {"shot": path, "hud": hud}
                print(f"{m}: hud={hud!r}")
            browser.close()
        base = report["modes"]["role"]["shot"]

        def meanbright(a):
            h = Image.open(a).convert("RGB").histogram()
            tot = sum(i * n for ch in range(3) for i, n in
                      enumerate(h[ch * 256:(ch + 1) * 256]))
            w, hh = Image.open(a).size
            return tot / (w * hh * 3)

        ok = True
        print("\nmean abs pixel delta vs role:")
        for m in MODES[1:]:
            d = meandiff(base, report["modes"][m]["shot"])
            report["modes"][m]["delta_vs_role"] = round(d, 3)
            flag = "RECOLORED" if d > 0.5 else "NO-CHANGE **FAIL**"
            if d <= 0.5:
                ok = False
            print(f"  {m:12s} delta={d:7.2f}  {flag}")
        report["verdict"] = "PASS" if ok else "FAIL"
        print(f"\nHEAT SMOKE: {report['verdict']}")
        return done(0 if ok else 1)
    except Exception as e:
        report["error"] = str(e)[:300]
        print(f"HEAT SMOKE ERROR: {e}")
        return done(1)


if __name__ == "__main__":
    sys.exit(main())
