'use strict';
// Pure Rust/WASM WebGPU viewer contract — zero Three.js fallback.
// Static, no browser needed.
//
// Run: node viewer/tests/hybrid_fallback_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. No Three.js fallback in viewer_native.js or index.html.
check('native viewer has no bootLegacyGL fallback', !native.includes('function bootLegacyGL('));
check('native viewer never dynamically loads viewer_bundle.js, tube_shader.js, or main.js',
  !native.includes('viewer_bundle.js') &&
  !native.includes('tube_shader.js') &&
  !native.includes("'./main.js'") &&
  !native.includes('loadLegacyScript'));
check('index.html loads only viewer_native.js (no Three.js scripts)',
  !/<script[^>]+(three|viewer_bundle|tube_shader|main\.js)/i.test(html));

// 2. Missing navigator.gpu or failed WASM/WebGPU boot surfaces a visible error overlay.
check('DOMContentLoaded checks navigator.gpu and shows error overlay when absent',
  /DOMContentLoaded[\s\S]{0,600}navigator && navigator\.gpu[\s\S]{0,400}showError\(/.test(native));
check('bootFailed hides the boot veil and surfaces the error overlay',
  /var bootFailed = function[\s\S]{0,200}hideBootVeil\(\)[\s\S]{0,200}showError\(/.test(native));

// 3. No remote URLs anywhere in viewer_native.js (vendored-only rule).
check('no remote http(s) script URL in viewer_native.js',
  !/\.src\s*=\s*['"]https?:\/\//.test(native));

// 4. Native WASM entry is imported from local ./pkg/vectra_layer_viz.js.
check('native viewer imports local ./pkg/vectra_layer_viz.js',
  native.includes("import('./pkg/vectra_layer_viz.js')"));

if (failures) process.exit(1);
console.log('PASS: pure Rust/WASM WebGPU viewer fenced (no Three.js fallback)');
