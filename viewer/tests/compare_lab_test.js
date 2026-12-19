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

console.log('compare_lab_test: all assertions passed');
