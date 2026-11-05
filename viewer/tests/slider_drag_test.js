// Regression test: dragging the layer slider must work across the whole bar,
// not just a pixel-perfect strip on the thumb. Guards the vertical layer
// slider hit area (container pointer-events + full-width input + touch-action)
// and the pointer-driven value mapping in viewer/main.js.
//
// Run: node viewer/tests/slider_drag_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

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

// JS: pointer handlers on the container drive the slider from any Y
check('main.js maps pointer Y to layer value (vSliderValueFromY)', /function vSliderValueFromY\(/.test(js));
check('container pointerdown captures pointer and sets value', /vertical-layer-slider-container'[\s\S]*pointerdown[\s\S]*setPointerCapture[\s\S]*setFromY/.test(js));
check('container pointermove updates value while dragging', /pointermove[\s\S]*setFromY\(e\.clientY\)/.test(js));
check('dispatched input event triggers the normal layer rebuild path', /dispatchEvent\(new Event\('input'/.test(js));

// Functional: the Y->value math. Top of bar = max layer, bottom = 0.
const m = js.match(/function vSliderValueFromY\([\s\S]*?\n\}/);
if (m) {
  const vSliderValueFromY = new Function(m[0] + '; return vSliderValueFromY;')();
  check('Y at top of bar -> max layer', vSliderValueFromY(100, 100, 400, 210) === 210);
  check('Y at bottom of bar -> layer 0', vSliderValueFromY(500, 100, 400, 210) === 0);
  check('Y at middle -> ~half', vSliderValueFromY(300, 100, 400, 210) === 105);
  check('clamped above/below the bar', vSliderValueFromY(0, 100, 400, 210) === 210 && vSliderValueFromY(999, 100, 400, 210) === 0);
} else {
  check('vSliderValueFromY extractable', false);
}

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: layer slider draggable across the whole bar');
