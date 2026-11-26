// Regression test: manual layer hold during progressive slice streaming.
// While layers stream in bottom-to-top, a user drag on the layer selector must
// become authoritative: streamed layers grow the range but never move the handle.
//
// Run: node viewer/tests/stream_hold_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// Hold flag exists and the stream queue drains through the pump.
check('manualLayerHold flag declared beside streamState',
  /let streamState = null;[\s\S]*?let manualLayerHold = false;/.test(js));
check('streamState carries the FIFO queue + pump flags',
  /pending: \[\], pumpScheduled: false, lastIngested: -1/.test(js));
check('layer events enqueue; the pump drains in frame budget and reschedules',
  /streamState\.pending\.push\(\{ li, ev \}\)/.test(js) &&
  /STREAM_PUMP_BUDGET_MS/.test(js) &&
  /requestAnimationFrame\(pumpStreamedLayers\)/.test(js));

// Auto-follow is gated on the hold in the pump sync block.
check('pump gates thumb auto-follow on !manualLayerHold',
  /slider\.max = String\(tip\);[\s\S]*?if \(!manualLayerHold\) \{\s*slider\.value = String\(tip\);/.test(js));

// Range still grows while holding (max set outside the gate).
check('slider.max still grows to newest ingested layer during hold',
  /slider\.max = String\(tip\);[\s\S]*?if \(!manualLayerHold\)/.test(js));

// Display/build clamped to newest ingested, never beyond it.
check('held value clamped to [0, newest ingested]',
  /const held = Math\.max\(0, Math\.min\(parseInt\(slider\.value\) \|\| 0, tip\)\);/.test(js));
check('readout + build use held value, not stream tip',
  /updateLayerDisplay\(held\);\s*buildToolpathMeshes\(held, 1\.0\)/.test(js));

// Hold is claimed by mouse/touch/keyboard on both sliders and the v-bar drag.
check('horizontal slider claims hold on pointerdown/keydown/input',
  /layerSlider\.addEventListener\(evName, \(\) => \{ manualLayerHold = true; \}\)/.test(js)
  && /for \(const evName of \['pointerdown', 'keydown', 'input'\]\)/.test(js));
check('vertical slider claims hold on pointerdown/keydown/input',
  /vLayerSlider\.addEventListener\(evName, \(\) => \{ manualLayerHold = true; \}\)/.test(js));
check('vertical bar container pointerdown claims hold',
  /cont\.addEventListener\('pointerdown'[\s\S]*?manualLayerHold = true;/.test(js));

// New runs / programmatic reset clear the hold (no leak across successive slices).
check('beginLiveSlice clears hold on new run',
  /function beginLiveSlice[\s\S]*?manualLayerHold = false;/.test(js));
check('prepareForSlice clears hold on programmatic reset',
  /function prepareForSlice[\s\S]*?manualLayerHold = false;/.test(js));

// Functional: simulate the pump sync block with a fake slider.
const gateSrc = js.match(/const tip = st\.lastIngested;[\s\S]*?if \(rangeDisp\) rangeDisp\.textContent = String\(held\);/);
check('pump sync block extractable', !!gateSrc);
if (gateSrc) {
  const body = gateSrc[0]
    .replace(/const tip = st\.lastIngested;/, 'const tip = lastIngested;')
    .replace(/const slider = document\.getElementById\('layer-slider'\);/, '')
    .replace(/const vSlider = document\.getElementById\('v-layer-slider'\);/, '')
    + '; return { max: slider.max, value: slider.value };';
  const runAppend = new Function('lastIngested', 'totalLayers', 'manualLayerHold', 'slider', 'vSlider', 'document',
    'const st = { totalLayers, lastIngested };' + body);
  const docStub = { getElementById: () => ({ textContent: '' }) };
  // no hold: follows newest ingested
  let s = { max: '0', value: '0' };
  let r = runAppend(7, 211, false, s, null, docStub);
  check('no hold -> thumb follows newest ingested (7)', r.value === '7' && r.max === '7');
  // hold active with user at 3: newest ingested 7 must not move thumb
  s = { max: '5', value: '3' };
  r = runAppend(7, 211, true, s, null, docStub);
  check('hold at 3 -> thumb stays 3 while max grows to 7', r.value === '3' && r.max === '7');
  // hold at 3, only 2 ingested (out-of-order/gap): clamp display, thumb kept
  s = { max: '3', value: '3' };
  r = runAppend(2, 211, true, s, null, docStub);
  check('hold at 3 but only 2 ingested -> clamped display, thumb 3 kept', r.max === '2' && r.value === '3');
}

if (failures) { console.error(failures + ' failures'); process.exit(1); }
console.log('all stream-hold checks passed');
