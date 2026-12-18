#!/usr/bin/env node
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');

const viewerDir = path.resolve(__dirname, '..');
const html = fs.readFileSync(path.join(viewerDir, 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(viewerDir, 'viewer_native.js'), 'utf8');

// 1. All 18 defect bit checkboxes (0..17) exist in viewer/index.html
for (let bit = 0; bit <= 17; bit++) {
  assert(
    html.includes(`data-defect-bit="${bit}"`),
    `viewer/index.html missing checkbox for defect bit ${bit}`
  );
}

// 2. All 6 preset buttons exist in viewer/index.html
for (const preset of ['none', 'wet_filament', 'ringing_vfa', 'warped_shift', 'stringing_overhang', 'all_demo']) {
  assert(
    html.includes(`data-defect-preset="${preset}"`),
    `viewer/index.html missing preset button for ${preset}`
  );
}

// 3. viewer_native.js wires checkboxes and presets to WASM setters
assert(js.includes('W.viz_set_defect_flags'), 'viewer_native.js must call W.viz_set_defect_flags');
assert(js.includes('W.viz_set_defect_preset'), 'viewer_native.js must call W.viz_set_defect_preset');
assert(js.includes('syncDefectCheckboxes'), 'viewer_native.js must sync checkboxes after preset click');

console.log('ok - defect_controls_test: all 18 defect bits, 6 presets, and WASM hooks verified');
