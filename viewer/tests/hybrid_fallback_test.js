'use strict';
// CLAIM-1029: hybrid viewer — no black viewport when WebGPU cannot boot.
// Static, no browser needed.
//
// Run: node viewer/tests/hybrid_fallback_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const main = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');
const bundle = fs.readFileSync(path.join(__dirname, '..', 'viewer_bundle.js'), 'utf8');
const tube = fs.readFileSync(path.join(__dirname, '..', 'tube_shader.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. The no-WebGPU stand-down happens before ANY native wiring.
check('native defines a legacy WebGL booter', native.includes('function bootLegacyGL('));
check('DOMContentLoaded stands down when navigator.gpu is missing',
  /DOMContentLoaded[\s\S]{0,600}navigator && navigator\.gpu[\s\S]{0,300}bootLegacyGL/.test(native) &&
  /bootLegacyGL\('navigator\.gpu missing'\)[\s\S]{0,200}return;/.test(native));
check('native boot failure falls back instead of only showing the overlay',
  /bootFailed[\s\S]{0,600}bootLegacyGL\('native boot failed/.test(native));
check('fallback is guarded against double-boot and boot loops',
  native.includes('window.__hybridBooted') && native.includes('window.__hybridGL'));

// 2. The fallback chain is exactly the vendored legacy stack, in order.
check('fallback loads bundle then tube shader then main, in order',
  /loadLegacyScript\('\.\/viewer_bundle\.js'[\s\S]{0,200}loadLegacyScript\('\.\/tube_shader\.js'[\s\S]{0,200}loadLegacyScript\('\.\/main\.js'/.test(native));
check('fallback never pulls the wasm experiment bridge or pkg',
  !/loadLegacyScript\('[^']*(wgpu_bridge|pkg|wasm)[^']*'\)/.test(native) &&
  (native.match(/loadLegacyScript\('/g) || []).length === 3);
check('legacy bundle provides the THREE global main.js needs',
  bundle.includes('window.THREE='));
check('legacy tube shader provides the TubeShader global',
  tube.includes('window.TubeShader ='));

// 3. main.js yields autoload to the driver (it is injected post-DCL).
check('legacy autoload yields to the hybrid driver flag',
  /__hybridDriver[\s\S]{0,80}return;/.test(main));
check('driver sets the yield flag before main.js evals',
  /__hybridDriver = true[\s\S]{0,400}loadLegacyScript/.test(native));
check('driver performs the boot-sync calls main.js skips under the flag',
  native.includes("window.updateViewportSize") && native.includes("window.updateLegendUI") &&
  native.includes('window.loadAndDisplayFile'));
check('driver honors the same ?vir= override as both viewers',
  /URLSearchParams\(window\.location\.search\)\.get\('vir'\)[\s\S]{0,600}fetchFileWithFallbacks/.test(native));

// 4. The Shot button stays useful in fallback mode (WebGL composites).
check('fallback wires the snapshot button to a same-task legacy render',
  native.includes('function wireFallbackShot(') &&
  /requestRender[\s\S]{0,200}canvas\.toBlob/.test(native));
check('fallback snapshot uploads the same shot field to /shots/upload',
  /fd\.append\('shot'/.test(native) && native.includes("'/shots/upload'"));

// 4b. Fallback failures are badge-visible (a black viewport is never silent).
check('fallback model-fetch failure paints the badge overlay, not just telemetry',
  native.includes("showError('Model fetch failed") &&
  native.includes("'WebGL fallback fetch failed: ' + fmtErr3d(err)"));
check('fallback autoload guard paints the overlay too',
  native.includes("showError('Renderer failed") &&
  native.includes("'WebGL fallback autoload failed: ' + fmtErr3d(e)"));
// 5. No remote URLs anywhere in the fallback path (vendored-only rule).
check('no remote http(s) URL in the fallback loader',
  !/loadLegacyScript\('https?:\/\//.test(native) &&
  !/src = 'https?:\/\//.test(native));
check('fallback scripts are same-directory relative paths',
  (native.match(/loadLegacyScript\('\.\//g) || []).length >= 3);

// 6. Cache-bust moves so phones drop the pre-fix bundle.
check('native script ref is cache-busted past the pre-hybrid bundle',
  (() => { const m = html.match(/viewer_native\.js\?v=(\d+)/); return m && +m[1] >= 1029; })());

if (failures) process.exit(1);
console.log('PASS: hybrid WebGL fallback fenced (CLAIM-1029)');
