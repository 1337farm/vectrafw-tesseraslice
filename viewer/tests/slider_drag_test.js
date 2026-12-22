// Regression test: dragging the vertical dual-thumb layer-range slider must
// work across the whole bar, display top/bottom layer numbers directly on the
// bar, support a bottom thumb for slicing from any layer, and implement
// push-and-spring-back intersection when either thumb crosses the other.
//
// Run: node viewer/tests/slider_drag_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// CSS & DOM: whole vertical slider column is interactive, dual thumbs + visible layer numbers
check('vertical slider container is pointer-events:auto (whole bar hit area)',
  /#vertical-layer-slider-container \{[\s\S]*?pointer-events:\s*auto/.test(html));
check('vertical slider container has touch-action:none',
  /#vertical-layer-slider-container \{[\s\S]*?touch-action:\s*none/.test(html));
check('#v-layer-track-wrap fills container width and has touch-action:none',
  /#v-layer-track-wrap \{[\s\S]*?width:\s*100%[\s\S]*?touch-action:\s*none/.test(html));
check('all range inputs get touch-action:none (drag != page scroll)',
  /input\[type="range"\] \{\s*touch-action:\s*none/.test(html));
check('vertical bar shows always-visible top & bottom layer number labels',
  html.includes('id="v-layer-top-label"') && html.includes('id="v-layer-bot-label"'));
check('vertical bar includes both top and bottom slider thumbs + range fill',
  html.includes('id="v-layer-thumb-max"') &&
  html.includes('id="v-layer-thumb-min"') &&
  html.includes('id="v-layer-range-fill"'));
check('redundant sidebar Layer Inspection & Playback card is removed',
  !html.includes('Layer Inspection & Playback') && !html.includes('id="layer-slider"'));

// JS (native): dual-thumb range wiring + WASM viz_set_layer_range
check('top vertical slider has an input listener',
  /v-layer-slider'\)[\s\S]*?addEventListener\('input'/.test(js));
check('bottom vertical slider has an input listener',
  /v-layer-min-slider'\)[\s\S]*?addEventListener\('input'/.test(js));
check('slider input feeds the layer queue (onLayerInput/onLayerMinInput/queueSlider)',
  /onLayerInput\(e\.target\.value\)/.test(js) &&
  /onLayerMinInput\(e\.target\.value\)/.test(js) &&
  /function queueSlider\(/.test(js));
check('setLayerRange calls W.viz_set_layer_range',
  /W\.viz_set_layer_range\(minI, maxI, f\)/.test(js));
check('step buttons clamp to [0, maxLayer]',
  /Math\.max\(0, Math\.min\(maxLayer, curLayer \+ d\)\)/.test(js));
check('non-numeric slider value falls back to layer 0',
  /parseInt\(v, 10\) \|\| 0/.test(js));

// Behavioral unit tests for resolveLayerRangeDrag (push-and-spring-back intersection)
const fnMatch = js.match(/function resolveLayerRangeDrag\([\s\S]*?\n  \}/);
check('resolveLayerRangeDrag helper is defined in viewer_native.js', !!fnMatch);
if (fnMatch) {
  const ctx = {};
  vm.runInNewContext(fnMatch[0], ctx);
  const resolve = ctx.resolveLayerRangeDrag;

  // Top thumb dragging down from 80 with bottom anchored at 30
  let r = resolve('max', 50, 30, 80, 100);
  check('top thumb above bottom anchor leaves bottom at 30', r.min === 30 && r.max === 50);

  r = resolve('max', 30, 30, 80, 100);
  check('top thumb meeting bottom anchor gives [30, 30]', r.min === 30 && r.max === 30);

  r = resolve('max', 10, 30, 80, 100);
  check('top thumb crossing below bottom pushes bottom down to 10', r.min === 10 && r.max === 10);

  r = resolve('max', 22, 30, 80, 100);
  check('pulling top thumb back up restores bottom to 22 (spring-back)', r.min === 22 && r.max === 22);

  r = resolve('max', 60, 30, 80, 100);
  check('pulling top thumb past original anchor stops bottom at 30', r.min === 30 && r.max === 60);

  // Bottom thumb dragging up from 30 with top anchored at 80
  r = resolve('min', 60, 30, 80, 100);
  check('bottom thumb below top anchor leaves top at 80', r.min === 60 && r.max === 80);

  r = resolve('min', 95, 30, 80, 100);
  check('bottom thumb crossing above top pushes top up to 95', r.min === 95 && r.max === 95);

  r = resolve('min', 85, 30, 80, 100);
  check('pulling bottom thumb back down restores top to 85 (spring-back)', r.min === 85 && r.max === 85);

  r = resolve('min', 50, 30, 80, 100);
  check('pulling bottom thumb past original anchor stops top at 80', r.min === 50 && r.max === 80);

  // Verify push-only anchor ratcheting in applyDragAt
  check('applyDragAt ratchets opposite anchor on uninterrupted drag (no spring-back)',
    js.includes("dragAnchorMax = next.max;") && js.includes("dragAnchorMin = next.min;"));
}

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: dual-thumb vertical layer-range slider + push-and-spring-back verified');
