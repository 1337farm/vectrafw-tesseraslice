# Vendored Three.js r128 (legacy viewer)

- `three.min.js` — three.js **r128** (`REVISION === "128"`), MIT license,
  from the official `three@0.128.0` npm tarball, extracted
  (`build/three.min.js`). Fetched once at install time via
  `npm pack three@0.128.0` (app-local, per AGENTS.md install-time exception);
  no CDN, no runtime network fetch.
- `OrbitControls.js` — r128 `examples/js/controls/OrbitControls.js`
  (attaches `THREE.OrbitControls`), same tarball, MIT license.

Verified 2026-11-04: headless Chromium (SwiftShader WebGL) loads both files
locally, `THREE.REVISION` = 128, renders `target/benchy.vir`
(218,200 triangles / 299 draw calls), and `page.screenshot` captures the
canvas (WebGL reaches the headless compositor, unlike WebGPU).
