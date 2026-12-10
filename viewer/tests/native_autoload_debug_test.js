'use strict';
// CLAIM-1108: the phone 3D load failed with "native autoload failed:
// undefined" and no stage info. The native driver now reports load stages,
// formats any thrown value (never "undefined"), dumps stages into the error
// overlay + telemetry, and offers a ?debug3d=1 on-page stage panel.
// Static, no browser needed.
//
// Run: node viewer/tests/native_autoload_debug_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. Errors never render as "undefined": stack -> message -> String + typeof.
check('driver defines an error formatter', native.includes('function fmtErr3d(err)'));
check('formatter guards null and undefined rejections',
  native.includes('err === null || err === undefined'));
check('formatter prefers stacks, then messages',
  native.includes('if (err.stack)') && native.includes('if (err.message)'));
check('formatter coerces foreign values with their type',
  native.includes('String(err)') && native.includes('typeof err'));

// 2. The autoload failure that read "undefined" is routed through it.
check('native autoload failure is formatted, not err.message',
  native.includes("native autoload failed: ' + fmtErr3d(err)"));
check('autoload overlay detail is formatted too (a bare rejection must not throw inside the handler)',
  native.includes("'Model fetch failed: ' + fmtErr3d(err)") &&
  !native.includes("'Model fetch failed: ' + err.message"));
check('first-present render failure paints the badge (black viewport is never silent)',
  native.includes("showError('Render failed") &&
  native.includes("'Render failed: ' + fmtErr3d(e)"));
check('layer-count failure throws into the autoload catch (no silent empty model)',
  native.includes("throw new Error('Layer count failed: ' + fmtErr3d(lcErr))"));
check('manual file-open failure is formatted too',
  native.includes("native load failed: ' + fmtErr3d(err)"));
check('native success clears the streaming badge (ready message, like the WebGL fallback)',
  native.includes("Native ready \\u2014") && native.includes('layers)'));
check('native boot failure is formatted into the error overlay (no legacy fallback)',
  native.includes("Native WebGPU renderer failed to initialize: ' + detail") &&
  !native.includes('hybrid: fallback model fetch failed'));

// 3. Staged load logging: start -> per-URL try/status/ok -> bytes -> slot.
check('autoload logs its start with the tried path list',
  native.includes("stage3d('autoload-start'"));
check('fetch helper logs every attempt', native.includes("stage3d('fetch-try'"));
check('fetch helper logs HTTP statuses', native.includes("stage3d('fetch-status'"));
check('fetch helper logs failures and byte counts',
  native.includes("stage3d('fetch-fail'") && native.includes("stage3d('fetch-ok'"));
check('model handoff logs bytes in and slot result',
  native.includes("stage3d('bytes'") && native.includes("stage3d('slot-begin'") &&
  native.includes("stage3d('slot-ok'"));

// 4. The stage ring rides into the tap-for-details overlay and telemetry.
check('stages are kept in a ring buffer', native.includes('var stages3d = []'));
check('error overlay full text carries the stages',
  native.includes('stages3d.join') && native.includes('lastErrorFull = full3d'));
check('stages are telemetered on failure',
  native.includes("native autoload stages: ' + stages3d.join"));

// 5. ?debug3d=1 on-page panel reusing existing HUD/error elements.
check('debug panel is gated on the query flag',
  native.includes('debug3d=1') && native.includes('location.search'));
check('debug panel element is created with a stable id',
  native.includes("getElementById('debug3d-panel')") && native.includes("el.id = 'debug3d-panel'"));
check('debug panel host ships in static HTML, hidden until flagged',
  html.includes('id="debug3d-panel"') && html.includes('display:none'));
check('panel newline avoids raw escapes', native.includes('String.fromCharCode(10)'));
check('stages are inspectable from the console',
  native.includes('window.__debug3d = { stages: stages3d'));

// 6. Cache-bust moves so the phone drops the pre-fix driver.
check('native script ref is cache-busted past the 1108 driver',
  (() => { const m = html.match(/viewer_native\.js\?v=(\d+)/); return m && +m[1] >= 1108; })());

if (failures) process.exit(1);
console.log('PASS: 3D autoload stages + formatted errors + debug panel (CLAIM-1108)');
