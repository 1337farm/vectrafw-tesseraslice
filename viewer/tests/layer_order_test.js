// Regression test: when layers must be rendered one at a time in the viewer,
// they are added to the view bottom-to-top (layer 0 = bed first), never
// top-to-bottom. Guards viewer/main.js `layerBuildOrder` + the absence of the
// old descending build loops.
//
// Run: node viewer/tests/layer_order_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const src = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) {
    console.log('ok   - ' + name);
  } else {
    failures++;
    console.error('FAIL - ' + name);
  }
}

// Extract and eval just the layerBuildOrder function (main.js touches `document`
// at top level, so it cannot be require()d whole).
const m = src.match(/function layerBuildOrder\(maxLayerIdx\) \{[\s\S]*?\n\}/);
check('layerBuildOrder exists in main.js', !!m);
if (m) {
  const layerBuildOrder = new Function(m[0] + '; return layerBuildOrder;')();
  check('order(4) === [0,1,2,3,4] (bottom-to-top)',
    JSON.stringify(layerBuildOrder(4)) === JSON.stringify([0, 1, 2, 3, 4]));
  check('order(0) === [0]', JSON.stringify(layerBuildOrder(0)) === '[0]');
  check('order(-1) === [] (no layers)', JSON.stringify(layerBuildOrder(-1)) === '[]');
  const benchy = layerBuildOrder(210); // 211 benchy layers
  check('order(210) has 211 entries, strictly ascending from 0',
    benchy.length === 211 && benchy.every((v, i) => v === i));
}

// The old top-to-bottom build loops must be gone from buildToolpathMeshes.
check('no descending `while (l >= 0)` build loop remains', !/while\s*\(l\s*>=\s*0\)/.test(src));
check('no `l--` / `curL--` layer decrement remains', !/\b(l|curL)--\s*;/.test(src));
check('no `remainingStart` (old top-down resume var) remains', !/remainingStart/.test(src));

if (failures) {
  console.error(failures + ' check(s) failed');
  process.exit(1);
}
console.log('PASS: layers are added to the view bottom-to-top');
