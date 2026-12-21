'use strict';

const assert = require('assert');
const {
  TRIPTYCH_ORDER,
  computeLuma,
  badgeForDelta,
  detectFlawRegions,
  compareImageBuffers,
} = require('../compare_lab.js');

// 1. Identical images -> 0 MAE, 0 bias, all 16 zones green, 0 flaws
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
  assert.strictEqual(m.flaws.length, 0);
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

// 4. Fine 8x8 spatial zone grid (64 zones)
{
  const w = 64, h = 64;
  const a = new Uint8ClampedArray(w * h * 4);
  const b = new Uint8ClampedArray(w * h * 4);
  for (let i = 0; i < w * h; i++) {
    a[i * 4] = 100; a[i * 4 + 1] = 100; a[i * 4 + 2] = 100; a[i * 4 + 3] = 255;
    b[i * 4] = 100; b[i * 4 + 1] = 100; b[i * 4 + 2] = 100; b[i * 4 + 3] = 255;
  }
  const m = compareImageBuffers(a, b, w, h, { gridCols: 8, gridRows: 8 });
  assert.strictEqual(m.zones.length, 64);
  assert.strictEqual(m.greenCount, 64);
}

// 5. CV flaw detection & structural feature classification: shadow, grain, bokeh_spot, color_drift
{
  const w = 128, h = 128;
  const makePair = (bg) => {
    const a = new Uint8ClampedArray(w * h * 4);
    const b = new Uint8ClampedArray(w * h * 4);
    for (let i = 0; i < w * h; i++) {
      a[i * 4] = bg; a[i * 4 + 1] = bg; a[i * 4 + 2] = bg; a[i * 4 + 3] = 255;
      b[i * 4] = bg; b[i * 4 + 1] = bg; b[i * 4 + 2] = bg; b[i * 4 + 3] = 255;
    }
    return { a, b };
  };
  const setPx = (buf, x, y, r, g, b) => {
    const o = (y * w + x) * 4;
    buf[o] = r; buf[o + 1] = g; buf[o + 2] = b; buf[o + 3] = 255;
  };

  // 5a. Smooth dark shadow blob (40x24 at x=20..60, y=30..54)
  {
    const { a, b } = makePair(90);
    for (let y = 30; y < 54; y++) {
      for (let x = 20; x < 60; x++) {
        setPx(a, x, y, 40, 40, 40);
        setPx(b, x, y, 65, 65, 65);
      }
    }
    const flaws = detectFlawRegions(a, b, w, h);
    assert.strictEqual(flaws.length, 1);
    assert.strictEqual(flaws[0].type, 'shadow');
    assert.strictEqual(flaws[0].shape, 'rect');
    assert.ok(Math.abs(flaws[0].x0 - 20) <= 2 && Math.abs(flaws[0].x1 - 60) <= 2);
    assert.ok(Math.abs(flaws[0].y0 - 30) <= 2 && Math.abs(flaws[0].y1 - 54) <= 2);
  }

  // 5b. High-frequency directional wood-grain / layer banding patch
  {
    const { a, b } = makePair(120);
    for (let y = 20; y < 60; y++) {
      for (let x = 20; x < 60; x++) {
        const stripe = ((Math.floor(y / 2) % 2) === 0) ? 28 : -28;
        setPx(b, x, y, 120 + stripe, 120 + stripe, 120 + stripe);
      }
    }
    const flaws = detectFlawRegions(a, b, w, h);
    assert.ok(flaws.length >= 1);
    assert.strictEqual(flaws[0].type, 'grain');
    assert.ok(Array.isArray(flaws[0].dash));
  }

  // 5c. Compact bright circular bokeh / spot artifact
  {
    const { a, b } = makePair(110);
    const cx = 80, cy = 70, r = 6;
    for (let y = cy - r; y <= cy + r; y++) {
      for (let x = cx - r; x <= cx + r; x++) {
        if ((x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r) {
          setPx(b, x, y, 210, 210, 210);
        }
      }
    }
    const flaws = detectFlawRegions(a, b, w, h);
    assert.strictEqual(flaws.length, 1);
    assert.strictEqual(flaws[0].type, 'bokeh_spot');
    assert.strictEqual(flaws[0].shape, 'circle');
  }

  // 5d. Iso-luma chroma / color drift patch
  {
    const { a, b } = makePair(128);
    for (let y = 40; y < 72; y++) {
      for (let x = 40; x < 72; x++) {
        // Shift R up, G slightly down, B down so luma stays ~128 while chroma shifts strongly
        setPx(b, x, y, 190, 115, 100);
      }
    }
    const flaws = detectFlawRegions(a, b, w, h);
    assert.strictEqual(flaws.length, 1);
    assert.strictEqual(flaws[0].type, 'color_drift');
  }
}

assert.strictEqual(badgeForDelta(4.9), 'green');
assert.strictEqual(badgeForDelta(8.5), 'yellow');
assert.strictEqual(badgeForDelta(12.1), 'red');
assert.ok(Math.abs(computeLuma(255, 255, 255) - 255) < 1e-4);

assert.deepStrictEqual(TRIPTYCH_ORDER, ['slicer', 'photo', 'pt']);

const fs = require('fs');
const path = require('path');
const idxHtml = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const clabJs = fs.readFileSync(path.join(__dirname, '..', 'compare_lab.js'), 'utf8');

assert.ok(/\.clab-actions\s*\{[^}]*flex-wrap:\s*wrap/.test(idxHtml), 'clab-actions must wrap on narrow screens');
assert.ok(/#clab-stage-canvas\s*\{[^}]*touch-action:\s*none/.test(idxHtml), 'clab-stage-canvas must set touch-action: none for mobile wipe drag');
assert.ok(clabJs.includes('setPointerCapture') && clabJs.includes('pointercancel'), 'compare_lab.js must use pointer capture and handle pointercancel');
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
assert.ok(/#clab-swap-btn\s*\{[^}]*width:\s*22px;\s*height:\s*22px/.test(idxHtml), 'swap button must be compact 22x22 icon-only button');
assert.ok(clabJs.includes('state.swapSides') && idxHtml.includes('id="clab-chk-diff"') && idxHtml.includes('id="clab-chk-zones"') && idxHtml.includes('id="clab-chk-flaws"'), 'Split Wipe must expose independent visual diff, grid zones, and flaw outlines toggles plus swapSides');
assert.ok(/state\.showDiff && m && m\.heatmapRgba[\s\S]*?state\.showZones && m[\s\S]*?state\.showFlaws && m/.test(clabJs), 'Visual Diff, Grid Zones, and Flaw Outlines must render independently layered on Split Wipe');
assert.ok(clabJs.includes('gridCols: 8') && clabJs.includes('gridRows: 8'), 'Compare Lab UI must use fine-tuned 8x8 spatial zone grid');
assert.ok(idxHtml.includes('id="clab-btn-copy-flaws"') && idxHtml.includes('id="clab-flaw-tbody"'), 'Sidebar must expose structured CV flaw table and Copy JSON export');

console.log('compare_lab_test: all assertions passed');
