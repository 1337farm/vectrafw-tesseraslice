'use strict';
// BROKEN-1125: reload shows stale 3D, then 1-3s of page-background black
// (wasm compile + adapter/device + 8MB benchy fetch/parse), then fresh 3D.
// The boot veil paints at first contentful paint so the gap reads as
// loading; renderNow() hides it on the first presented frame.
// Static, no browser needed.
//
// Run: node viewer/tests/boot_veil_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const veilId = 'native-boot-veil';
const veilDiv = 'id="native-boot-veil"';

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. Veil exists, inside the viewport container, right after the canvas.
check('boot veil div exists in index.html', html.indexOf(veilId) !== -1);
check('veil lives inside #viewport-container after the canvas',
  html.indexOf('id="viewport-container"') < html.indexOf('id="webgl-canvas"') &&
  html.indexOf('id="webgl-canvas"') < html.indexOf(veilDiv));
check('veil has a CSS-only spinner (no remote assets, no JS needed to show)',
  html.indexOf('#native-boot-veil') !== -1 && html.indexOf('veil-spin') !== -1 &&
  html.indexOf('@keyframes veil-spin') !== -1);
check('veil cannot eat gestures (pointer-events none)',
  /#native-boot-veil\s*\{[^}]*pointer-events:\s*none/.test(html));
check('veil paints over the blank canvas but under the topbar chrome',
  /#native-boot-veil\s*\{[^}]*z-index:\s*5/.test(html));

// 2. Native hides it exactly once, on the first successful present.
check('native hides the veil in renderNow', native.indexOf(veilId) !== -1);
check('veil hide is one-shot (veilHidden guard)',
  /if\s*\(!veilHidden\)/.test(native) && native.indexOf('veilHidden = true') !== -1);
check('boot failure also drops the veil so the error overlay is visible',
  /function hideBootVeil\([\s\S]{0,160}native-boot-veil/.test(native) &&
  /var bootFailed = function[\s\S]{0,120}hideBootVeil\(\)/.test(native));
check('veil hides only on the success path (after syncHud, inside try)',
  native.indexOf('syncHud(W.viz_render_now())') !== -1 &&
  native.indexOf('syncHud(W.viz_render_now())') < native.indexOf(veilId));

// 3. Cold-start split is telemetered (one-shot error-level pings).
check('first-frame cold-start ping present', native.indexOf('cold-start first-frame') !== -1);
check('gpu-ready stamp recorded at init resolve', native.indexOf('coldGpuMs') !== -1);
check('model-ready cold-start ping present', native.indexOf('cold-start model-ready') !== -1);
check('model-ready ping splits out the fetch ms', native.indexOf('coldFetchMs') !== -1);

// 4. The fetch never looks stalled: cached static fixture + live %.
check('static fixture may use the browser cache (opt.cache)',
  native.indexOf('opt.cache') !== -1 || native.indexOf('allowCache') !== -1);
check('explicit ?vir= URLs stay no-store (just-sliced output)',
  /virParam \? \{\} : \{ cache: true \}/.test(native));
check('streaming progress writes % into the badge while bytes arrive',
  native.indexOf('getReader') !== -1 && /Streaming ' \+ label/.test(native));

// 5. CLAIM-1128: the parse never looks stalled either — chunked yields.
check('chunked parse uses begin/poll/abort with yields between chunks',
  native.indexOf('viz_load_slot_begin') !== -1 &&
  native.indexOf('viz_load_slot_poll') !== -1 &&
  native.indexOf('setTimeout(poll, 0)') !== -1);
check('chunked badge shows layer progress (Loading layers x/y)',
  /Loading layers ' \+/.test(native));
check('chunked polls carry the begin load id and stale loops stop silently',
  /viz_load_slot_poll\(0, \d+, lid\)/.test(native) &&
  native.indexOf('r.stale') !== -1 &&
  native.indexOf('beginRes).lid') !== -1);
check('intermediate polls only repaint (no per-chunk HUD/camera/telemetry reset)',
  (native.match(/syncHudFromLoad\(r\.hud\)/g) || []).length === 1);
check('first paint precedes fetch (fitAndPresent runs before autoload)',
  native.indexOf('fitAndPresent();') !== -1 &&
  native.indexOf('fitAndPresent();') < native.indexOf('autoload();'));
check('atomic gcode path preserved when begin/poll absent',
  native.indexOf('viz_load_slot(0,') !== -1);

process.exit(failures ? 1 : 0);
