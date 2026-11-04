# Vendored Three.js (legacy viewer) — r187

All files extracted from the official `three@0.187.0` npm tarball, fetched once
at install time via `npm pack three@0.187.0` (app-local, per AGENTS.md
install-time exception). No CDN, no runtime network fetch. MIT license in
`LICENSE`.

- `three.module.js` — r187 ES-module build (`REVISION === "187"`); imports
  `./three.core.js` (also vendored here).
- `three.core.js` — r187 core chunk required by `three.module.js`.
- `addons/controls/OrbitControls.js` — r187 `examples/jsm/controls/OrbitControls.js`;
  imports the bare specifier `three`, resolved by the importmap in
  `../index.html` (`"three": "./vendor/three.module.js"`,
  `"three/addons/": "./vendor/addons/"`).

Loading (index.html): importmap + a small module shim that exposes
`window.THREE` (a Proxy that also serves `THREE.OrbitControls`) for the
classic `main.js`, which is loaded with `<script src="./main.js" defer>`.
Deferred classic scripts and module scripts execute in document order before
`DOMContentLoaded`, so `THREE` is ready when `main.js` runs.

History: originally r128 UMD (`three.min.js` + `OrbitControls.js`, r128 has no
ES-module addons path used here); upgraded to r187 on 2026-11-04 — UMD builds
were removed upstream in r160, hence the importmap/module layout.

Verified 2026-11-04: headless Chromium (SwiftShader WebGL) loads the modules
locally, `THREE.REVISION` = 187, renders `target/benchy.vir`
(218,200 triangles / 299 draw calls), `?vir=/target/cube.vir` renders
(2,398 triangles), zero console errors, and `page.screenshot` captures the
canvas (WebGL reaches the headless compositor, unlike WebGPU).
