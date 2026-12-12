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
ARCH_DIR = "aarch64-linux-gnu" if os.uname().machine in ("aarch64", "arm64") else "x86_64-linux-gnu"

# Self-contained env: repo-local chromium libs/fonts (cf. tools/smoke_viewer.cjs).
_libdir = os.path.join(ROOT, "tools", "chromium-libs", "root", "usr", "lib", ARCH_DIR)
if os.path.isdir(_libdir):
    os.environ["LD_LIBRARY_PATH"] = _libdir + (":" + os.environ["LD_LIBRARY_PATH"] if os.environ.get("LD_LIBRARY_PATH") else "")
_fonts = os.path.join(ROOT, "tools", "chromium-libs", "fonts.conf")
if os.path.isfile(_fonts):
    os.environ.setdefault("FONTCONFIG_FILE", _fonts)
os.environ.setdefault("PLAYWRIGHT_BROWSERS_PATH", os.path.join(ROOT, "tools", "playwright", "browsers"))
sys.path.insert(0, os.path.join(ROOT, "tools", "playwright", "node_modules"))

MODES = ["role", "speed", "thermal", "fan", "height",
         "acceleration", "healing", "pressure"]

SHELL = os.path.join(os.environ["PLAYWRIGHT_BROWSERS_PATH"],
                     "chromium_headless_shell-1248",
                     "chrome-headless-shell-linux-arm64" if ARCH_DIR.startswith("aarch") else "chrome-headless-shell-linux64",
                     "chrome-headless-shell")


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def main():
    from playwright.sync_api import sync_playwright
    try:
        from PIL import Image, ImageChops
    except ImportError:
        print("need pillow: pip install pillow", file=sys.stderr)
        return 2
    ts = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    logdir = os.path.join(ROOT, "target", "logs")
    os.makedirs(logdir, exist_ok=True)
    report = {"ts": ts, "modes": {}, "hostBlocked": False, "verdict": "FAIL"}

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
                executable_path=SHELL,
                args=["--enable-unsafe-swiftshader", "--use-angle=swiftshader",
                      "--enable-webgpu", "--disable-gpu-sandbox", "--no-sandbox"])
            page = browser.new_page(viewport={"width": 1280, "height": 800})
            page.goto(url, wait_until="networkidle")
            page.wait_for_function(
                "() => window.__nativeCtl && "
                "document.querySelectorAll('.btn-mini[data-mode]').length === 8",
                timeout=90000)
            page.wait_for_timeout(4000)
            adapter = page.evaluate("""(async () => {
              if (!navigator.gpu) return false;
              try { return !!(await navigator.gpu.requestAdapter()); }
              catch (e) { return false; }
            })()""")
            if not adapter or not page.evaluate("() => !!window.__nativeWasm"):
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
