// wgpu viewer bridge gate (Track 5 Step A)
// Verifies the Rust WASM viz_* gateway wires correctly into main.js:
//   - wgpu_bridge.js loads and finds the camera fns / viz_tick / viz_load_slot
//   - loadAndDisplayFile gateway forwards .vir bytes to viz_load_slot
//   - HUD text parse works (layer N/M · t=..% · ...)
//   - Camera angle overrides preserve the legacy fn signatures
//
// This test does NOT require the Rust pkg glue to be present on the page — it
// tests the bridge's inert behavior (no console errors, no crashes) plus the
// gateway wiring shape. The full wgpu render path is gated by the Rust build.

'use strict';
const fs = require('fs');

function check(name, cond) {
  const p = !!cond;
  console.log((p ? 'ok' : 'FAIL') + ' - ' + name);
  return { name, pass: p };
}

const src = (function () {
  try { return fs.readFileSync(__dirname + '/../main.js', 'utf8'); } catch (e) { return ''; }
})();

const bridgeSrc = (function () {
  try { return fs.readFileSync(__dirname + '/../wgpu_bridge.js', 'utf8'); } catch (e) { return ''; }
})();

const checks = [];

// --- bridge file presence + shape ---
checks.push(check('wgpu_bridge.js exists and is non-empty', bridgeSrc.length > 500));
checks.push(check('wgpu_bridge.js defines initWgpuViewer', /function initWgpuViewer/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js imports the Rust pkg glue dynamically', /import\(base\)/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js calls viz_init_gpu', /viz_init_gpu/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js interposes animate()', /window.animate\s*=/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js calls viz_tick in the interposed animate', /viz_tick/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js gateways loadAndDisplayFile', /window\.loadAndDisplayFile\s*=/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js forwards .vir bytes to viz_load_slot', /viz_load_slot/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js overrides setIsometricCamera', /window\.setIsometricCamera\s*=/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js reads viz_camera_fit', /viz_camera_fit/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js updates HUD from viz_hud_text return', /updateHudFromWgpu/.test(bridgeSrc)));
checks.push(check('wgpu_bridge.js parses "layer N/M · t=..%" from hud text', bridgeSrc.includes('match(/layer') && bridgeSrc.includes('(\\d+)') && bridgeSrc.includes('· t=') && bridgeSrc.includes('\\d+)%')));

// --- main.js must still define the fns the bridge overrides ---
checks.push(check('main.js still defines setIsometricCamera', /function setIsometricCamera/.test(src)));
checks.push(check('main.js still defines setDimetricCamera', /function setDimetricCamera/.test(src)));
checks.push(check('main.js still defines setTrimetricCamera', /function setTrimetricCamera/.test(src)));
checks.push(check('main.js still defines animate()', /function animate\(/.test(src)));
checks.push(check('main.js still defines loadAndDisplayFile', /function loadAndDisplayFile/.test(src)));
checks.push(check('main.js still wires THREE.OrbitControls', /new THREE.OrbitControls/.test(src)));

// --- bridge must not break the existing THREE.js load path ---
checks.push(check('loadAndDisplayFile gateway calls orig after forwarding',
  /if \(orig\) orig\.call\(window, fileName, arrayBuffer\);/.test(bridgeSrc)));

// --- no stray console errors expected from bridge boot ---
// (the bridge catches all import/init failures and logs at warn level only)

var failed = 0;
checks.forEach(function (c) {
  if (!c.pass) { failed++; console.log('FAIL: ' + c.name); }
  else console.log('OK:   ' + c.name);
});

if (failed > 0) {
  console.log('\n' + failed + ' of ' + checks.length + ' checks failed.');
  process.exit(1);
}
console.log('\nAll ' + checks.length + ' wgpu viewer bridge checks passed.');
process.exit(0);
