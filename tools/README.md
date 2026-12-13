# Local tooling — install & run (all repo-local, all git-ignored except manifests/scripts/docs/fixture)

Everything installs under `tools/` and never touches `/tmp` or the system.
One command does it all (idempotent — re-running skips what already exists):

```bash
bash tools/install.sh          # cargo PATH + playwright + chromium libs/fonts + prusaslicer + fixture + wasm-bindgen
python3 tools/serve.py         # serve the repo root on :8081 + slice API for the viewer's Slice button
                               # (plain `python3 -m http.server 8081` also works, but then /api/slice is absent)
```

Slice API (used by the viewer's ⚙️ Slice buttons), actively streamed:
- `POST /api/slice/start?name=x.stl` (STL as raw body) or `?default=benchy` → `{"job": id}`
- `GET /api/slice/progress?job=id` → SSE stream of the CLI's live per-layer
  `{"event":"layer",...}` events (from `vectra-cli slice --stream`) until `complete`/`error`
- `GET /api/slice/result?job=id` → the `.vir` bytes (409 while running, 404 once consumed)
- Blocking compat endpoints: `POST /api/slice?name=x.stl` / `?default=benchy` → `.vir` bytes directly
- `GET /api/slice/status` → readiness + `layer_height_mm` (0.228) + default model
  z-bounds and `est_layers` (pre-slice layer count: `ceil(max(zmax-zmin,h)/h)`,
  mirrors `vectra-cli/src/lib.rs:1169`; benchy 48.0 mm → 211)

The viewer estimates the exact layer count from the uploaded STL's z-bounds
before slicing starts and pre-sizes the layer slider. Runs `target/release/vectra-cli`
in a per-job temp dir, argv-only (no shell), 900 s timeout, 256 MiB upload cap,
basename-only names. Test: `python3 tools/test_serve_slice.py` (spawns a real
server, streams a benchy job end-to-end, checks 409/404/error paths).

## Error telemetry + mandatory smoke gate

- Client → server: `viewer/index.html` hooks `error`, `unhandledrejection` and
  `console.error/warn` and POSTs them to `/api/log` (sendBeacon, keepalive
  fallback) → `target/logs/client.log` (JSONL, rotated at 5 MiB). Read back
  with `GET /api/logs?tail=N`. So any error a user sees while using the app is
  already in the log; if a report has no log entries, reproduce headlessly.
- Push gate: `tools/validate.sh` (py_compile + `viewer/tests/*.js` +
  `node tools/smoke_viewer.cjs`). Installed as `.git/hooks/pre-push` by
  `tools/install.sh` step 7. The smoke spawns its own `serve.py` on a free
  port, loads `/viewer/` headless (SwiftShader WebGL) at phone-portrait
  390x844 and tablet-landscape 1024x768, waits for `window.__viewerReady`,
  exercises the layer slider + step button, fires a telemetry probe and
  asserts it reached `/api/log`; verdict is from error logs only (no
  screenshots). `SMOKE_WITH_SLICE=1` additionally runs a real benchy slice.
  Results: `target/logs/smoke-<ts>.json`.

## What serves from the repo root on :8081

- `/viewer/` — browser viewer (three.js vendored r187, zero remote URLs),
  loads `/target/benchy.vir` or `?vir=...`; headless-verified (CLAIM-171/172).
- `/tools/hil/hil.html` — HIL + fault lab (vendored `hil.wasm` + firmware bins).
- `/crates/vectra-layer-viz/` — the Rust→WASM app (1–2 panel layer compare
  viewer). Build/pkg:

```bash
cargo build -p vectra-layer-viz --target wasm32-unknown-unknown
tools/wasm-bindgen/bin/wasm-bindgen --target web --out-dir crates/vectra-layer-viz/pkg \
  target/wasm32-unknown-unknown/debug/vectra_layer_viz.wasm
python3 -m http.server 8081   # from the repo root
# open: http://localhost:8081/crates/vectra-layer-viz/index.html
# native headless check (no browser, offscreen -> PNG): target/debug/layer-viz-headless
```

`crates/vectra-layer-viz/src/` carries its own `camera`/`flatten`/`nozzle`
modules; `tools/check_fresh.py` + `tools/watch_rebuild.py` web side tracks
`vectra-layer-viz`.

Browser smoke for the legacy viewer (headless Chromium + SwiftShader WebGL, all app-local):

```bash
npm ci --prefix tools/playwright --cache tools/npm-cache --no-audit --no-fund
PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
  npx --prefix tools/playwright playwright install chromium
A=$(uname -m)
export LD_LIBRARY_PATH=$PWD/tools/chromium-libs/root/usr/lib/$A-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
export FONTCONFIG_FILE=$PWD/tools/chromium-libs/fonts.conf
export NODE_PATH=$PWD/tools/playwright/node_modules
export PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers
# load http://localhost:8081/viewer/ headless, assert THREE.REVISION + 0 console errors
# (recipe proven in CLAIM-171/172; WebGL capture works headless; the NATIVE heat
# viewer is a different GPU path -- see "Heat pixel-proof (WebGPU)" below)
```

## Heat pixel-proof (WebGPU) vs legacy smoke (WebGL) -- why screenshots work but heat is HOST-BLOCKED here

Two different GPU paths, two different headless outcomes on this machine:

| Path | What | Headless result here |
|---|---|---|
| WebGL (SwiftShader GLES) | legacy viewer `viewer/` (three.js r187), `tools/smoke_viewer.cjs` | **WORKS** -- screenshots, slider, telemetry all green |
| WebGPU (`navigator.gpu`) | native viewer `crates/vectra-layer-viz` WASM via wgpu, `tools/smoke_heat_modes.py` | **HOST-BLOCKED** -- this repo's headless chromium exposes no `navigator.gpu` at all (every config tried: headless-shell, full-chrome `--headless=new`, `+swiftshader/vulkan/angle` flags, bundled `vk_swiftshader` ICD + repo-local lavapipe wired via `VK_ICD_FILENAMES`), so `requestAdapter()` is unreachable and the wasm GPU boot cannot start |

That is an environment fact, not a heat-bake failure: `smoke_heat_modes.py`
records `{"hostBlocked": true, "verdict": "HOST-BLOCKED"}` in
`target/logs/heat-smoke-<ts>.json` and exits 0. On a WebGPU-capable host the
same script clicks all 8 `data-mode` heat buttons, screenshots the visible
canvas per mode, and asserts mean-abs pixel deltas vs role mode (PASS when all
7 deltas > 0.5). `tools/install.sh` step 3b installs the script's python deps
(`pillow`, python `playwright`) and runs the same `navigator.gpu` probe at
install time so the verdict is known up front (`READY` vs `HOST-BLOCKED`).

Repro on any host:

```bash
python3 tools/smoke_heat_modes.py   # spawns its own tools/serve.py; needs pillow + python-playwright
cat target/logs/heat-smoke-*.json   # check hostBlocked / verdict / per-mode deltas
```

What `install.sh` guarantees for this (nothing system-wide, all repo-local):
chromium libs + fonts (`tools/chromium-libs`, `ldd`-verified), SwiftShader ICD
(bundled `vk_swiftshader_icd.json` next to each browser) + mesa lavapipe ICDs
(`tools/vulkan/icd/*.json` with `libvulkan_lvp.so`, resolved via
`LD_LIBRARY_PATH`), and the launch flags the smoke uses
(`--enable-unsafe-swiftshader --use-angle=swiftshader
--enable-features=AllowSwiftShaderFallback --ignore-gpu-blocklist
--enable-webgpu`, with Playwright's WebGPU-hiding defaults dropped). If a
future chromium build on this hardware exposes `navigator.gpu`, the same
script flips to real pixel proof with no changes.

## What gets installed, where, and pinned versions

| Tool | Version (pinned) | Lands in | Committed |
|---|---|---|---|
| cargo | system toolchain at `/home/dan/.cargo/bin` (NOT on default PATH — `install.sh` exports it) | — | — |
| Playwright | **1.64.1** exactly | `tools/playwright/node_modules` (ignored), browsers in `tools/playwright/browsers` (ignored), npm cache `tools/npm-cache` (ignored) | `tools/playwright/package.json`, `package-lock.json` |
| Chromium headless shell | bundled with playwright 1.64.1 (chromium_headless_shell-1248) | `tools/playwright/browsers` (ignored) | — |
| Chromium system libs + fonts | Debian bookworm/trixie arm64 debs (t64 ABI) | `tools/chromium-libs/` (ignored) | apt list below |
| PrusaSlicer CLI | **3.0.0-alpha12** via flathub-beta flatpak (`com.prusa3d.PrusaSlicer//beta`, aarch64) — GitHub has NO 3.0 linux-aarch64 asset; fallback **2.9.2** arm64 deb; on **x86_64** the distro build (Ubuntu noble **2.7.2**) assembled from debs into `root-2x/` | `tools/prusaslicer/` (ignored) | wrapper scripts, `config/`, `root-2x/`, `cache-2x/` |
| Reference fixture | generated | `tests/fixtures/ref_cube.gcode` | the text fixture only |
| wasm-bindgen CLI | **0.2.130** exactly (must match Cargo.lock wasm-bindgen lib) | `tools/wasm-bindgen/bin` (ignored) | step 6 in `install.sh` |

## Chromium system libraries (needed to launch headless; fonts are mandatory)

Without a font, Skia dies with `FATAL SkFontMgr_FontConfigInterface` when any page
draws canvas text. Without libatk etc., the binary won't start at all.

```
libatk1.0-0t64 libatk-bridge2.0-0t64 libatspi2.0-0t64 libcups2t64 libdrm2
libxkbcommon0 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 libgbm1
libpango-1.0-0 libcairo2 libnss3 libnspr4 fontconfig fonts-dejavu-core
libavahi-client3 libavahi-common3
```

As root: `apt-get install -y <list>`. Unprivileged (this container): `tools/install.sh`
downloads the .debs (`apt-get install --print-uris`) and extracts them with `dpkg -x`
into `tools/chromium-libs/root`, and `tools/smoke_viewer.cjs` (the gate's browser
smoke) prepends
`tools/chromium-libs/root/usr/lib/<arch>` to `LD_LIBRARY_PATH` and points
`FONTCONFIG_FILE` at `tools/chromium-libs/fonts.conf`. A caller-set
`LD_LIBRARY_PATH`/`FONTCONFIG_FILE`/`PW_LIBS_DIR` always wins. Any other
headless script must do the same — copy the 6-line env block at the top of
`tools/smoke_viewer.cjs`, or run `sh tools/install.sh` first (it `ldd`-verifies
the extracted libs against the bundled headless shell and reports MISSING).

## Staying fresh — auto-rebuild watcher (never serve a stale binary again)

A stale release binary once served a stale `.vir` for a day. Two tools close
the loop:

```bash
python3 tools/watch_rebuild.py &      # watcher loop (no server needed)
python3 tools/check_fresh.py           # exit 0 fresh / 1 stale (gates, cron)
python3 tools/check_fresh.py --json    # machine-readable report
python3 tools/watch_rebuild.py --once  # build-if-stale + .vir refresh, then exit
```

- `tools/watch_rebuild.py` polls crate mtimes (2 s, `crates/*/src/**/*.rs` +
  manifests only — never `target/`), waits for 8 s of edit quiescence, then
  rebuilds whatever `tools/check_fresh.py` reports stale — split by side:
  non-web edits → `cargo build --release -p vectra-cli` + `target/benchy.vir`
  refresh; `crates/vectra-layer-viz/**` edits → wasm dev build (seconds) +
  `wasm-bindgen` pkg refresh. Web edits never trigger the minutes-long
  release CLI build. Build failures are logged and the old artifacts kept
  (never break a running app). Missing `wasm-bindgen` skips only the web
  side (run `tools/install.sh` step 6).
- `tools/check_fresh.py` compares mtimes only (no build): CLI side (release
  binary + `.vir` vs all non-web sources) and web side (wasm + `pkg/` vs
  vectra-layer-viz sources). Exit 1 names the stale input.
- `tools/serve.sh` starts both; Ctrl-C stops the server and the watcher.

What is (and isn't) watched: Rust sources + manifests only. `target/benchy.vir`
is refreshed by the watcher after every successful build (the smoke harness
loads it by local file path).

## Playwright (web gate only)

```bash
npm --prefix tools/playwright ci --cache tools/npm-cache      # lockfile-pinned install
PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
  npx --prefix tools/playwright playwright install chromium    # browser, repo-local
bash                                         # the gate (needs repo root on :8081)
```

`` sets `NODE_PATH` + `PLAYWRIGHT_BROWSERS_PATH` app-locally and runs
`` (env overrides: `WEB_URL`, `VIR` path, `WEB_ATTEMPTS`).
Last green: SMOKE-PASS, exit 0, zero console/page errors.

## PrusaSlicer CLI (reference slicer for audits)

Preferred — **3.0.0-alpha12** via the flathub **beta** remote (aarch64 build exists there;
GitHub releases ship no 3.0 linux-aarch64 asset):

```bash
# repo-local flatpak data (all under tools/prusaslicer/, git-ignored)
export XDG_DATA_HOME=$PWD/tools/prusaslicer/flatpak-data XDG_CACHE_HOME=$PWD/tools/prusaslicer/flatpak-cache
flatpak --user remote-add --if-not-exists flathub-beta https://flathub.org/beta-repo/flathub-beta.flatpakrepo
flatpak --user install -y flathub-beta com.prusa3d.PrusaSlicer//beta
tools/prusaslicer/prusa-slicer-3x --version     # -> PrusaSlicer-3.0.0-alpha12+flathub.org ...
```

The wrapper adds `--filesystem=host` (the sandbox otherwise hides `/tmp` and the repo —
that cost us one lost `--save`). No system flatpak? `tools/install.sh` extracts one
repo-locally from debs (`flatpak ostree bubblewrap xdg-dbus-proxy`) and runs it under
`dbus-run-session`.

Fallback — **2.9.2 arm64** deb (last GitHub/linux-aarch64 asset): `tools/prusaslicer/prusa-slicer`
(same wrapper pattern, `dpkg -x` into `tools/prusaslicer/root-2x`). Real version string:
`PrusaSlicer-2.9.2+UNKNOWN based on Slic3r`. Never label it 3.0.

Regenerate the reference fixture (matched profile: 0.228 mm, 4 perimeters 0.42/0.54,
20% gyroid, 4 top / 3 bottom solid, no skirt/brim/raft, no elephant-foot):

```bash
bash tools/regen_ref_cube.sh          # writes tests/fixtures/ref_cube.gcode
```

Gotchas:
- PrusaSlicer rejects binary STLs with all-zero facet normals (`calibration_cube.stl` has
  them) — `regen_ref_cube.sh` slices a normal-recomputed copy with identical vertices.
- 3.0 configs are **JSON** (`--save`/`--load`); 2.9.2 used sectioned INI (silently ignored
  by 3.0 `--load`). The regen script handles both.
- 3.0 CLI: use `--version`/`--help` freely; action subcommands (`--export-gcode`) take no `--cli`.
- Keep the model at z=0 when comparing (our slicer slices at the STL's own min-Z; Prusa drops
  to the bed — see scripts/diff_layer_toolpaths.py).

## Slicer Audit & Diagnostic Tooling

The repository provides automated diagnostics and comparison utilities for cross-verifying TesseraSlice against reference engines (PrusaSlicer) and checking geometric fidelity:

### 0. Token-Minimal Local Verification Suite (`tools/verify_suite.rs`)
**Primary verification tool for autonomous agents.**
To prevent multi-turn token churn and costly repetitive build/test cycles, agents should run:
```bash
rustc -O tools/verify_suite.rs -o tools/verify_suite  # compile if binary missing or updated
./tools/verify_suite                                 # default fast mode (~8s warm)
```
Default mode runs in ~8s on a warm cache (first run on a cold cache pays one-time
release builds; the lean-profile perf-gate graph lives in an isolated
`target-perf/` dir so it is built exactly once and never thrashes the plain
cache), writing verbose output to `target/logs/verify_suite.log` while
outputting a clean <25 line summary table (CLAIM-301 flow):
- **Print Guardian audit**: Audits all 316 layers of `target/benchy.vir` for collisions, collinear overlaps, and extrusion dropouts.
- **Viewer unit tests**: Runs all suites in `viewer/tests/*.js` via Node.js (overlapped on a worker thread).
- **HIL reference test**: Runs `tools/hil/hil_refs_test.js` (overlapped).
- **Lean spec gate**: `lean lean/TesseraSliceSpec.lean` (overlapped).
- **Batched slicer + bridge tests**: ONE `cargo test --release -p tessera-slicer -p vectra-cli --test <5 slicer bins> --test lean_contract_bridge` invocation — cargo links all six binaries in parallel instead of serial per-test invocations.
- **Perf regression gate**: builds `audit_lean_algorithms --features lean-profile` into the isolated `CARGO_TARGET_DIR=target-perf` (concurrent with the batch) and execs the binary directly, so the feature-unified build never invalidates the plain `target/` cache.

Additional CLI flags:
- `./tools/verify_suite --lib`: Also runs `cargo test -p tessera-slicer --lib` (348+ unit tests).
- `./tools/verify_suite --slice`: Re-slices `tests/fixtures/3d_benchy.stl` to `target/benchy.vir` before running Print Guardian.
- `./tools/verify_suite --smoke`: Also runs headless browser smoke tests (`node tools/smoke_viewer.cjs`).
- `./tools/verify_suite --all`: Runs `--lib` and `--smoke`.

### 1. Print Guardian: Autonomous Slicer Toolpath Safety Audit (`tools/print_guardian.rs`)
Zero-dependency `std`-only Rust tool for physical print safety invariant verification directly against `.vir` binary packet streams:
```bash
rustc -O tools/print_guardian.rs -o tools/print_guardian
./tools/print_guardian target/benchy.vir --layer all     # audit all 316 layers
./tools/print_guardian target/benchy.vir --layer 0       # inspect layer 0 only
```
Invariants audited:
- **Segment Collisions**: Incompatible extrusion crossings (`HoleWall` vs `SolidSkin`/`InnerWall`/`OuterWall`, `Skirt` vs Part, `OuterWall` vs `SolidSkin`/`Infill`/`Support`).
- **Collinear Overlaps**: Near-parallel extrusion beads with $<0.05\text{ mm}$ lateral distance and $>0.25\text{ mm}$ longitudinal overlap.
- **Extrusion Completeness**: Flags empty layers (`pkt_cnt > 0 && extrude_count == 0`) or sudden $>85\%$ volume drops relative to both adjacent layers.
- **Build Volume**: Strict containment in $[0, 220] \times [0, 220]\text{ mm}$.

### 2. Precision & Drift Gates (`tests/precision_comparison.rs` & `tools/vir_gcode_diff.rs`)
- `tests/precision_comparison.rs`: Automated three-way bounding box and centroid check between Mesh ground truth, TesseraSlice VIR spline toolpaths, and PrusaSlicer G-code extrusion paths. Run with:
  ```bash
  cargo test --test precision_comparison -- --nocapture
  ```
- `tools/vir_gcode_diff.rs`: High-resolution per-layer bounding box delta extractor. Aligns G-code coordinates to mesh space and computes per-layer outer contour deviation between VIR and reference G-code (`tests/fixtures/3d_benchy_prusa_no_skirt.gcode`).

### 3. Claims Ledger CLI (`tools/claims_cli.rs`)
Tracks claims, requirements, and verification states across the slicer architecture in `docs/development/CLAIMS_LEDGER.md`:
```bash
tools/claims_cli list                 # display active claims
tools/claims_cli claim <ID>           # mark claim as in progress
tools/claims_cli verify <ID> [notes]  # record claim verification
```

### 4. Slicer File Server (`tools/slicer_files_server.rs`)
Lightweight local HTTP review server for browsing slicer source modules with line-anchored syntax inspection.

### 5. Continuous Service & Live Auto-Rebuild Watcher
- `tools/serve.py`: Serves port `8081` with live SSE slicing progress (`/api/slice/progress`), blocking slicing fallback, STL telemetry, and client error aggregation (`/api/log`).
- `tools/watch_rebuild.py`: Background watcher that detects stale binaries/VIR models and triggers incremental compilation + `.vir` export whenever code changes settle:
  ```bash
  python3 tools/watch_rebuild.py &
  python3 tools/check_fresh.py --json
  ```
- `tools/validate.sh`: Comprehensive pre-push test harness covering Python compilation, viewer unit tests, HIL references, and headless browser smoke testing across multiple viewport layouts.

## Git hygiene

`.gitignore` covers `tools/playwright/{node_modules,browsers,test-results,playwright-report}`,
`tools/npm-cache/`, `tools/chromium-libs/`, `tools/prusaslicer/`, `tools/wasm-bindgen/`,
`crates/vectra-layer-viz/pkg*/` (generated glue). Committed from `tools/`:
`README.md`, `install.sh`, `regen_ref_cube.sh`, `playwright/package{,-lock}.json`,
`prusaslicer/prusa-slicer{,-3x}` wrappers + `prusaslicer/config/`, `hil/hil.html`, `hil.wasm`, firmware `.bin`s.

### x86_64 hosts (no flatpak, no root)

PrusaSlicer 3.0 has no x86_64 GitHub asset (flatpak-only), so on x86_64 use the distro build.
This needs no root and installs nothing system-wide — the same "unpack, point `LD_LIBRARY_PATH`
at it" pattern as the arm64 deb wrapper:

```bash
# 1. user-local apt state (all Dir overrides land in /tmp)
mkdir -p /tmp/apt/{lists,cache,etc/apt/sources.list.d}
cp /etc/apt/sources.list.d/*.sources /tmp/apt/etc/apt/sources.list.d/
APT="apt-get -o Dir::State::lists=/tmp/apt/lists -o Dir::Cache=/tmp/apt/cache \
 -o Dir::Etc::SourceList=/tmp/apt/etc/apt/sources.list \
 -o Dir::Etc::SourceParts=/tmp/apt/etc/apt/sources.list.d \
 -o Dir::State::status=/var/lib/dpkg/status"
$APT update

# 2. fetch prusa-slicer + deps as .debs (Ubuntu noble: 2.7.2, 122 packages, 167 MB)
mkdir -p tools/prusaslicer/cache-2x && cd tools/prusaslicer/cache-2x
$APT install --print-uris -y prusa-slicer | grep -oE "'https?://[^']+\.deb'" | tr -d "'" > uris.txt
xargs -P 6 -n 1 curl -sS -O -m 240 < uris.txt

# 3. unpack into root-2x (never `apt install`) and wrap it
cd .. && mkdir -p root-2x && for d in cache-2x/*.deb; do dpkg -x "$d" root-2x; done
# wrapper: see tools/prusaslicer/prusa-slicer (LD_LIBRARY_PATH -> root-2x/usr/lib/x86_64-linux-gnu,
# repo-local HOME). Measured: PrusaSlicer-2.7.2+UNKNOWN.
tools/prusaslicer/prusa-slicer --version
```

`scripts/bench_vs_prusa.py` banner-detects the version, so reports say **2.7.2** — never label
it 2.9 or 3.0. `--prusa-version 2.9` only selects the `tools/prusaslicer/prusa-slicer` +
`scripts/benchy_matched_prusa.ini` pair. Note PrusaSlicer rejects `calibration_cube.stl`
(all-zero facet normals); use `tools/regen_ref_cube.sh`'s normal-recomputed copy.
