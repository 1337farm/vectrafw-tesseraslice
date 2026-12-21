// Regression test: layer N is fully drawn immediately upon load/slice,
// without requiring a browser reload or a manual scrub.
//
// Native port (CLAIM-1140): v1 viewer/main.js was deleted. The load path is
// syncHudFromLoad in viewer_native.js: it opens at the top layer with intra =
// 1000 (100% drawn) and parks every slider at its loaded value, so no layer
// ever renders blank. Role colors / skirt separation now live Rust-side
// (tessera-render role table + audit gates), not in JS — see AGENTS.md.
//
// Run: node viewer/tests/layer_zero_preview_test.js (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const src = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) {
    console.log('ok   - ' + name);
  } else {
    failures++;
    console.error('FAIL - ' + name);
  }
}

// Load opens at the top layer, 100% drawn.
check('syncHudFromLoad parks intralayer-slider at 1000',
  /function syncHudFromLoad[\s\S]*?intralayer-slider[\s\S]*?value\s*=\s*['"]1000['"]/.test(src));
check('load opens at curLayer = maxLayer (top layer, never blank)',
  /maxLayer = Math\.max\(0, n - 1\); curLayer = maxLayer; curIntra1000 = 1000;/.test(src));
check('load renders the top layer at full intra (setLayer(maxLayer, 1.0))',
  /setLayer\(maxLayer, 1\.0\)/.test(src));
check('load parks both layer sliders at maxLayer',
  /if \(s\) s\.value = String\(maxLayer\);/.test(src) &&
  /if \(vs\) vs\.value = String\(maxLayer\);/.test(src));
check('load announces 100% on the progress readout',
  /setText\('play-progress-display', '100%'\)/.test(src));

// Scrubbing with an unreadable intra slider still draws 100% (no blanking).
check('slider input defaults intra to 1000 when the readout is unreadable',
  /parseFloat\(intra && intra\.value\) \|\| 1000/.test(src));

// Layer-count readout follows the loaded model.
check('setSliderMax publishes current-layer-max',
  /function setSliderMax[\s\S]*?setText\('current-layer-max'/.test(src));

// Fresh bytes on every load: no stale-cache .vir.
check('fetchFileWithFallbacks requests with cache: "no-store" by default',
  /fetch\(p, allowCache \? \{\} : \{ cache: 'no-store' \}\)/.test(src));

const idxHtml = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
check('intra-layer progress bar sits above playback-bar with a single #intralayer-slider',
  idxHtml.indexOf('id="intralayer-bar"') !== -1 &&
  idxHtml.indexOf('id="intralayer-bar"') < idxHtml.indexOf('id="playback-bar"') &&
  (idxHtml.match(/id="intralayer-slider"/g) || []).length === 1);

if (failures) {
  console.error(failures + ' check(s) failed');
  process.exit(1);
}
console.log('PASS: loaded layers render fully drawn (native, CLAIM-1140)');
