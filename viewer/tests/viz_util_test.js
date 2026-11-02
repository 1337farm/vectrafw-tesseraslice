#!/usr/bin/env node
/**
 * Unit tests for viewer/viz_util.js (pure helpers, zero deps).
 *
 * Run: node viewer/tests/viz_util_test.js
 */
'use strict';

const path = require('path');
const VizUtil = require(path.join(__dirname, '..', 'viz_util.js'));

let passes = 0, failures = 0;
function check(cond, label, detail) {
  if (cond) { passes++; console.log('  ok   ' + label); }
  else { failures++; console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : '')); }
}

// --- parseStandaloneZ ---
check(VizUtil.parseStandaloneZ('Z:0.4') === 0.4, 'standalone Z parses');
check(VizUtil.parseStandaloneZ('z: 12.5') === 12.5, 'standalone Z case-insensitive + space');
check(VizUtil.parseStandaloneZ('Z:abc') === null, 'standalone Z garbage -> null');
check(VizUtil.parseStandaloneZ('LAYER_CHANGE') === null, 'layer marker is not a Z row');
check(VizUtil.parseStandaloneZ('') === null, 'empty -> null');
check(VizUtil.parseStandaloneZ(null) === null, 'non-string -> null');
check(VizUtil.parseStandaloneZ('Z:-1') === null, 'negative Z rejected');

// --- parseHeightTag ---
check(VizUtil.parseHeightTag('HEIGHT:0.2') === 0.2, 'HEIGHT tag parses');
check(VizUtil.parseHeightTag('LAYER_HEIGHT:0.228') === 0.228, 'LAYER_HEIGHT tag parses');
check(VizUtil.parseHeightTag('TYPE:WALL-OUTER') === null, 'TYPE row is not a height tag');
check(VizUtil.parseHeightTag('HEIGHT:0') === null, 'zero height rejected');

// --- recenterMoves ---
(function () {
  const layers = [{ moves: [{ x1: 100, y1: 100, x2: 110, y2: 100, z1: 0.2, z2: 0.2 }] }, { moves: [] }, {}];
  const out = VizUtil.recenterMoves(layers, 105, 100);
  check(out === layers, 'recenter returns same array');
  check(out[0].moves[0].x1 === -5 && out[0].moves[0].x2 === 5, 'recenter shifts x');
  check(out[0].moves[0].y1 === 0, 'recenter shifts y');
  const untouched = [{ moves: [{ x1: 1, y1: 2, x2: 3, y2: 4 }] }];
  VizUtil.recenterMoves(untouched, NaN, 0);
  check(untouched[0].moves[0].x1 === 1, 'non-finite center is a no-op');
})();

// --- nearestRefIndex / refIndexRangeForZ ---
(function () {
  const layers = [{ z: 0.2 }, { z: 0.4 }, { z: 0.6 }, { z: 0.8 }];
  check(VizUtil.nearestRefIndex(layers, 0.4) === 1, 'exact z hits');
  check(VizUtil.nearestRefIndex(layers, 0.45) === 1, 'nearest (tie low) ok', VizUtil.nearestRefIndex(layers, 0.45));
  check(VizUtil.nearestRefIndex([], 0.5) === 0, 'empty -> 0');
  check(VizUtil.nearestRefIndex([{ z: 'x' }], 0.5) === 0, 'non-numeric z -> 0');
  const r = VizUtil.refIndexRangeForZ(layers, 0.2, 0.6);
  check(r.rMin === 0 && r.rMax === 2, 'range maps by z', JSON.stringify(r));
  const r2 = VizUtil.refIndexRangeForZ(layers, 10, 20);
  check(r2.rMin === 3 && r2.rMax === 3, 'out-of-range clamps to single nearest');
  const r3 = VizUtil.refIndexRangeForZ([], 0, 1);
  check(r3.rMin === 0 && r3.rMax === -1, 'empty layers -> empty range');
})();

// --- pinLayerRange ---
(function () {
  let r = VizUtil.pinLayerRange(5, 3, 10, 'min', false);
  check(r.min === 5 && r.max === 5, 'unlocked push: min drives max');
  r = VizUtil.pinLayerRange(5, 3, 10, 'max', false);
  check(r.min === 3 && r.max === 3, 'unlocked push: max drives min');
  r = VizUtil.pinLayerRange(7, 3, 10, 'max', true);
  check(r.min === 3 && r.max === 3, 'locked: max drives both');
  r = VizUtil.pinLayerRange(7, 3, 10, 'min', true);
  check(r.min === 7 && r.max === 7, 'locked: min drives both');
  r = VizUtil.pinLayerRange(-5, 999, 10, 'max', false);
  check(r.min === 0 && r.max === 10, 'clamped to [0,total]');
})();

// --- findActiveMoveIndex ---
(function () {
  const cum = new Float32Array([1, 3, 6, 10]);
  check(VizUtil.findActiveMoveIndex(cum, 4, 0) === 0, 'target 0 -> first');
  check(VizUtil.findActiveMoveIndex(cum, 4, 1) === 0, 'exact boundary -> that move');
  check(VizUtil.findActiveMoveIndex(cum, 4, 5) === 2, 'interior target');
  check(VizUtil.findActiveMoveIndex(cum, 4, 99) === 3, 'past end clamps to last');
  check(VizUtil.findActiveMoveIndex(new Float32Array(0), 0, 5) === -1, 'empty -> -1');
})();

// --- buildDebugDetails ---
(function () {
  const s = {
    date: '2026-11-01T00:00:00.000Z', file: 'benchy.vir', layersTotal: 211,
    minLayer: 0, maxLayer: 210, minZ: 0.2, maxZ: 48.2, intraPct: 100,
    playing: true, speed: '1x',
    nozzle: { x: 110, y: 110, z: 0.2 },
    move: { index: 7, count: 100, role: 'outerWall', feed: 3600, speed: 60, len: 1.5, x: 1, y: 2, z: 0.2 },
    visibleLayers: 211, instances: 12345, travelVerts: 678,
    renderMode: 'role', camera: { px: 1, py: 2, pz: 3, tx: 0, ty: 0, tz: 0 },
    drawCalls: 12, tris: 345678, errors: 0
  };
  const out = VizUtil.buildDebugDetails(s);
  check(out.indexOf('VectraFW viewer debug') === 0, 'header present');
  check(out.indexOf('benchy.vir') !== -1, 'file present');
  check(out.indexOf('0..210') !== -1, 'layer range present');
  check(out.indexOf('role=outerWall') !== -1, 'active role present');
  check(out.indexOf('(110.00, 110.00, 0.200)') !== -1, 'nozzle formatted');
  check(out.indexOf('calls 12 tris 345678') !== -1, 'renderer stats present');
  const empty = VizUtil.buildDebugDetails({});
  check(empty.indexOf('move: n/a') !== -1, 'missing move renders n/a');
  check(empty.indexOf('nozzle: n/a') !== -1, 'missing nozzle renders n/a');
  check(empty.indexOf('| errors 0') !== -1, 'missing errors default 0');
})();

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
