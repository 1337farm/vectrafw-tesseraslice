'use strict';

const assert = require('assert');
const { TRIPTYCH_ORDER, computeLuma, badgeForDelta, compareImageBuffers } = require('../compare_lab.js');

// 1. Identical images -> 0 MAE, 0 bias, all 16 zones green
{
  const w = 16, h = 16;
  const buf = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    buf[i * 4] = 120;
    buf[i * 4 + 1] = 80;
    buf[i * 4 + 2] = 60;
    buf[i * 4 + 3] = 255;
  }
  const m = compareImageBuffers(buf, buf, w, h);
  assert.strictEqual(m.fullMae, 0);
  assert.strictEqual(m.signedBias, 0);
  assert.strictEqual(m.greenCount, 16);
  assert.strictEqual(m.yellowCount, 0);
  assert.strictEqual(m.redCount, 0);
  assert.ok(m.psnrDb > 90);
}

// 2. Uniform +20 luma shift -> +20 signed bias, 20 MAE, all 16 zones red, red-orange heatmap
{
  const w = 8, h = 8;
  const a = new Uint8ClampedArray(w * h * 4);
  const b = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    a[i * 4] = 50; a[i * 4 + 1] = 50; a[i * 4 + 2] = 50; a[i * 4 + 3] = 255;
    b[i * 4] = 70; b[i * 4 + 1] = 70; b[i * 4 + 2] = 70; b[i * 4 + 3] = 255;
  }
  const m = compareImageBuffers(a, b, w, h);
  assert.ok(Math.abs(m.fullMae - 20) < 1e-4);
  assert.ok(Math.abs(m.signedBias - 20) < 1e-4);
  assert.strictEqual(m.redCount, 16);
  assert.strictEqual(m.heatmapRgba[0], 60); // +20 * 3 = 60 red
  assert.strictEqual(m.heatmapRgba[2], 0);  // 0 blue
}

// 3. Negative -10 shift -> yellow zones, cyan-blue heatmap
{
  const w = 8, h = 8;
  const a = new Uint8ClampedArray(w * h * 4);
  const b = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    a[i * 4] = 100; a[i * 4 + 1] = 100; a[i * 4 + 2] = 100; a[i * 4 + 3] = 255;
    b[i * 4] = 90;  b[i * 4 + 1] = 90;  b[i * 4 + 2] = 90;  b[i * 4 + 3] = 255;
  }
  const m = compareImageBuffers(a, b, w, h);
  assert.ok(Math.abs(m.signedBias + 10) < 1e-4);
  assert.strictEqual(m.yellowCount, 16);
  assert.strictEqual(m.heatmapRgba[0], 0);  // 0 red
  assert.strictEqual(m.heatmapRgba[2], 30); // |-10| * 3 = 30 blue
}

assert.strictEqual(badgeForDelta(4.9), 'green');
assert.strictEqual(badgeForDelta(8.5), 'yellow');
assert.strictEqual(badgeForDelta(12.1), 'red');
assert.ok(Math.abs(computeLuma(255, 255, 255) - 255) < 1e-4);

assert.deepStrictEqual(TRIPTYCH_ORDER, ['slicer', 'photo', 'pt']);


const fs = require('fs');
const path = require('path');
const indexHtml = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const compareJs = fs.readFileSync(path.join(__dirname, '..', 'compare_lab.js'), 'utf8');
assert.ok(/\.clab-actions\s*\{[^}]*flex-wrap:\s*wrap/.test(indexHtml), 'clab-actions must wrap on narrow screens');
assert.ok(/#clab-stage-canvas\s*\{[^}]*touch-action:\s*none/.test(indexHtml), 'clab-stage-canvas must set touch-action: none for mobile wipe drag');
assert.ok(compareJs.includes('setPointerCapture') && compareJs.includes('pointercancel'), 'compare_lab.js must use pointer capture and handle pointercancel');

// Regression checks for full-height stage (no nested scrollbar) and synchronous WebGPU capture
const idxHtml = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const clabJs = fs.readFileSync(path.join(__dirname, '..', 'compare_lab.js'), 'utf8');
assert.ok(
  /\.clab-stage-wrap\s*\{[^}]*overflow:\s*visible/.test(idxHtml),
  '.clab-stage-wrap must use overflow: visible so the stage shows full height without an inner scrollbar',
);
assert.ok(
  /hooks\.renderNow\(\);\s*\n\s*var slMs = [\s\S]*?state\.frames\.slicer = grabCanvasFrame/.test(clabJs),
  'Slicer capture must call grabCanvasFrame synchronously after hooks.renderNow() before nextFrame()',
);
assert.ok(
  clabJs.includes('hooks.presentPt') && clabJs.includes('if (res.presented)'),
  'PT capture must grab synchronously on res.presented and fall back to hooks.presentPt() when already converged',
);
assert.ok(
  clabJs.includes('hooks.resetPt()') && /hooks\.resetPt\(\)[\s\S]*?hooks\.renderNow\(\);[\s\S]*?state\.frames\.photo = grabCanvasFrame/.test(clabJs),
  'Fast Photo capture must reset cached PT accumulation before renderNow() so Split Wipe does not compare PT vs PT',
);
assert.ok(/id="clab-wipe-slider"[^>]*min="0"[^>]*max="100"/.test(idxHtml), 'wipe slider must span full 0..100 range');
assert.ok(clabJs.includes('Math.max(0.0, Math.min(1.0,') && !clabJs.includes('Math.max(0.05, Math.min(0.95,'), 'wipePos must clamp to [0, 1] edge-to-edge');
assert.ok(idxHtml.includes('id="clab-swap-btn"') && idxHtml.includes('id="clab-wipe-bottom-tab"') && idxHtml.includes('<svg'), 'bottom wipe handle tab must include phone-style swap icon button');
assert.ok(clabJs.includes('state.swapSides') && idxHtml.includes('id="clab-chk-diff"') && idxHtml.includes('id="clab-chk-zones"'), 'Split Wipe must expose independent visual diff and diff boxes toggles plus swapSides');
assert.ok(/state\.showDiff && m && m\.heatmapRgba[\s\S]*?state\.showZones && m/.test(clabJs), 'Visual Diff overlay and Diff Boxes must render independently layered on Split Wipe');
console.log('compare_lab_test: all assertions passed');
