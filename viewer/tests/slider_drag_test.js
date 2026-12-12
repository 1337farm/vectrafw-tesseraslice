// Regression test: dragging the layer slider must work across the whole bar,
// not just a pixel-perfect strip on the thumb. Guards the vertical layer
// slider hit area (container pointer-events + full-width input + touch-action)
// and the slider wiring in viewer/viewer_native.js (CLAIM-1140: v1 viewer/main.js
// retired; native is the only renderer).
//
// Run: node viewer/tests/slider_drag_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// CSS: whole vertical slider column is interactive, input fills it, no scroll steal
check('vertical slider container is pointer-events:auto (whole bar hit area)',
  /#vertical-layer-slider-container \{[\s\S]*?pointer-events:\s*auto/.test(html));
check('vertical slider container has touch-action:none', /#vertical-layer-slider-container \{[\s\S]*?touch-action:\s*none/.test(html));
check('#v-layer-slider input fills the container (width:100%, not 8px)', /#v-layer-slider \{[\s\S]*?width:\s*100%/.test(html));
check('#v-layer-slider has touch-action:none', /#v-layer-slider \{[\s\S]*?touch-action:\s*none/.test(html));
check('all range inputs get touch-action:none (drag != page scroll)', /input\[type="range"\] \{\s*touch-action:\s*none/.test(html));

// JS (native): both sliders drive the layer path via input events + cross-sync.
check('horizontal slider has an input listener', /layer-slider'\)[\s\S]*?addEventListener\('input'/.test(js));
check('vertical slider has an input listener', /v-layer-slider'\)[\s\S]*?addEventListener\('input'/.test(js));
check('slider input feeds the layer queue (onLayerInput/queueSlider)', /onLayerInput\(e\.target\.value\)/.test(js) && /function queueSlider\(/.test(js));
check('sliders cross-sync each other', /if \(vs\) vs\.value = e\.target\.value/.test(js) && /if \(s\) s\.value = e\.target\.value/.test(js));
check('step buttons clamp to [0, maxLayer]', /Math\.max\(0, Math\.min\(maxLayer, curLayer \+ d\)\)/.test(js));
check('non-numeric slider value falls back to layer 0', /parseInt\(v, 10\) \|\| 0/.test(js));

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: layer slider draggable across the whole bar (native)');
