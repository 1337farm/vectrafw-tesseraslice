# Track 5: Eliminate Three.js — Replacement Plan

## Current state (2026-11-14)
- `viewer/main.js` (~4180 lines) uses THREE.js r187 (vendored at `viewer/vendor/`) for:
  - Scene graph (Scene, Group), PerspectiveCamera, WebGLRenderer
  - OrbitControls (damping, touch rotate/dolly-pan)
  - Primitives: GridHelper, AxesHelper, LineSegments+BufferGeometry, CylinderGeometry, RingGeometry, PlaneGeometry, Mesh+MeshStandardMaterial, CanvasTexture
  - Lights: HemisphereLight, DirectionalLight (×2)
  - Colors: THREE.Color
  - Thermal/speed/role color maps via THREE.Color getter methods
- The Rust WASM module `crates/vectra-layer-viz` already renders `.vir` via wgpu
  (instanced swept tubes, OrbitCamera in `camera.rs`, nozzle marker in `nozzle.rs`).
- The JS side has its OWN .vir parser (parseVirContainer) that builds `moves[]` —
  it does NOT use the Rust Model::load_vir. The Rust WASM viewer is a parallel path.

## Replacement strategy (incremental, gate at each step)

### Step A: Add a wgpu-rendered 3D viewport behind a feature flag — IN PROGRESS
- The Rust WASM `web.rs` already owns a `<canvas>` via `viz_init_gpu(canvas_id, w, h)`.
- Reuse `#webgl-canvas` (same canvas id) so the CSS layout/resize observers/HUD overlay
  keep working; only the render backend switches.
- Bridge module `viewer/wgpu_bridge.js` (loaded after main.js) interposes:
  - `initWgpuViewer()` dynamically imports the Rust pkg glue and calls `viz_init_gpu`.
  - `animate()` interposition: when wgpuActive, calls `viz_tick(dt)` instead of
    `renderer.render(scene, camera)`.
  - `loadAndDisplayFile` gateway: forwards .vir bytes to `viz_load_slot(0, name, bytes)`.
  - Camera angle fns (`setIsometricCamera` etc.) forward to `viz_camera_fit` when active.
  - HUD text updated from `viz_hud_text` return.
- The THREE.js path stays fully initialized (needed for the wayland compositor bug)
  and keeps serving the viewport when the wasm pkg is absent.
- Gate: the existing JS tests check `main.js` patterns; add a parallel test file
  `viewer/tests/wgpu_viewer_test.js` that loads benchy.vir via the Rust WASM path and
  verifies layers > 0 + HUD text present. Keep both paths working until Step D.

### Step B: Replace OrbitControls with the Rust OrbitCamera
- `crates/vectra-layer-viz/src/camera.rs` already has `OrbitCamera` with drag/zoom/pan/fit.
- Expose wasm-bindgen fns: `viz_camera_drag(dx, dy)`, `viz_camera_zoom(delta)`,
  `viz_camera_pan(dx_px, dy_px, viewport_h)`, `viz_camera_fit()`.
- Wire mouse/touch events in `main.js` (or a small new `camera.js`) to call these
  instead of `controls.rotateLeft/rotateUp/dollyIn/etc`. The existing event handling
  in main.js already computes deltas — just redirect to the Rust fns.

### Step C: Replace the THREE.js nozzle indicator with the Rust nozzle
- `crates/vectra-layer-viz/src/nozzle.rs` already builds a hex+cone nozzle marker as
  `ToolpathSegmentInstance`s rendered by the tube pipeline.
- The Rust `panel_for` already appends `nozzle_instances(cur)` as the last instance.
- Remove the THREE.js `createNozzleIndicator` / `createNozzleEngravingTexture` / reticle
  from main.js when the wgpu path is active. The Rust nozzle is rendered as part of the
  tube instanced draw — no separate JS geometry needed.

### Step D: Delete THREE.js scene setup from main.js
- Remove: `new THREE.Scene()`, `new THREE.PerspectiveCamera()`, `new THREE.WebGLRenderer()`,
  `new THREE.OrbitControls()`, all `new THREE.*Geometry()`/`new THREE.*Material()` calls,
  `new THREE.Color()` calls, `new THREE.Group()`, `scene.add(...)`, `renderer.render(...)`.
- Keep: file loading, slice API, playback controller, thermal simulation, HUD text,
  slider/Layer UI, role color *mappings* (the JS ROLE_COLORS map is just data — keep it,
  it feeds the HUD text and the server-side thermal sim, not the GPU).
- The `animate()` loop becomes: call `viz_tick(dt)` (already exists in web.rs) instead of
  `controls.update()` + `renderer.render(scene, camera)`.

### Step E: Remove the vendored three.js + esbuild bundle from the build
- Delete `viewer/vendor/` (three.core.js, three.module.js, addons/).
- Delete `scripts/build-viewer-bundle.sh`.
- Update `index.html`: remove the importmap + `<script type="module" src="./viewer_bundle.js">`,
  keep the `<script src="./main.js?v=245" defer>` (now THREE-free).
- Update `tools/render_equiv.cjs`: it compares vendored-importmap vs esbuild-bundle rendering —
  both paths use THREE.js. Replace with a single-path render check via the Rust WASM viewer.
- Update `tools/install.sh` step 8 (esbuild) — can be removed or kept for other uses.
- Update `viewer/vendor/README.md` — remove or mark legacy.

### Step F: Re-benchmark the ship set
- After Step E, the served ship set loses: vendor/three.module.js (~1.1 MB),
  vendor/three.core.js (~0.9 MB), vendor/addons/ (small), viewer_bundle.js (~770 KB).
- Expect ship set to drop from 2.10 MB to ~1.3 MB (the wasm pkg + firmware + clipped main.js).
- Run `tools/render_equiv.cjs` equivalent to verify the wgpu viewport renders benchy.vir
  pixel-identically to the previous THREE.js render (hard — different backends).
  Substitute: verify layers=211, no console errors, canvas non-blank.

## What we keep from THREE.js knowledge
- The role color palette (data only — moved to a JS const, not THREE.Color).
- The thermal/speed/healing/pressure color gradient functions (pure math, no THREE).
- The CanvasTexture nozzle engraving — replace with a wgpu sampling of a canvas-generated
  texture, OR drop the engraving entirely (it's cosmetic on the hex collar).

## Risks
- The JS `main.js` is 4180 lines with tight coupling between THREE objects and UI state.
  Step D is the risky one — do it in small hunks, keep the JS tests green at each step.
- `render_equiv.cjs` proves pixel-identical render between two THREE.js paths; replacing
  THREE.js means we lose that exact equivalence guarantee. Mitigate with non-blank canvas
  + layer count + zero console errors as the new gate.
- The thermal simulation in main.js uses `THREE.Color` for its gradient outputs. Replace
  with pure-math RGB computations (the color stop logic is already there, just via
  `new THREE.Color().setRGB(...)` / `.setHSL(...)` — trivial to inline).

## Gate
- All 7 existing JS test suites must stay green throughout (they test main.js logic, not
  THREE.js rendering directly — most are unaffected by the THREE.js removal).
- `node tools/smoke_viewer.cjs` must pass (headless Chromium, phone + tablet viewports).
- The Rust WASM `cargo test -p vectra-layer-viz` must stay green.
- No new console errors in the headless smoke.
