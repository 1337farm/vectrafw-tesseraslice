#!/usr/bin/env node
/**
 * Regression test: iNrm carries the LEFT normal (-dirY, dirX), not the tangent.
 *
 * Writing the tangent into iNrm collapses every bead into a vertical ribbon
 * (height x length, no width) because the vertex shader offsets width along
 * iNrm. Run: node viewer/tests/bead_normals_test.js
 */
'use strict';

const path = require('path');
const BP = require(path.join(__dirname, '..', 'bead_physics.js'));

const MACHINE = BP.resolveMachine();

let passes = 0, failures = 0;
function check(cond, label, detail) {
  if (cond) { passes++; console.log('  ok   ' + label); }
  else { failures++; console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : '')); }
}
function near(a, b, eps) { return Math.abs(a - b) <= eps; }

function seg(x1, y1, x2, y2) {
  const len = Math.hypot(x2 - x1, y2 - y1);
  return {
    x1: x1, y1: y1, z1: 0.2, x2: x2, y2: y2, z2: 0.2,
    f: 3000, isExtrude: true, role: 'outerWall',
    nominalWidthMm: 0.42, nominalHeightMm: 0.20,
    durationS: len / 50, nozzleTemp: 215, partFanPwm: 128
  };
}

function run(moves) {
  const n = moves.length;
  const out = {
    p0: new Float32Array(n * 3), p1: new Float32Array(n * 3),
    nrm: new Float32Array(n * 4), wid: new Float32Array(n * 4),
    hgt: new Float32Array(n * 2), bulge: new Float32Array(n * 2),
    smear: new Float32Array(n * 2),
    instOf: new Int32Array(n), offsets: new Int32Array(n), moveOf: new Int32Array(n)
  };
  const res = BP.computeLayer(moves, MACHINE,
    { physics: false, squish: false, ringing: false }, out);
  return { out, res };
}

// Straight +X move: direction (1,0) -> left normal (0,1) on both ends.
{
  const { out, res } = run([seg(0, 0, 10, 0)]);
  check(res.count === 1, 'single +X move emits one instance', res.count);
  check(near(out.nrm[0], 0, 1e-6) && near(out.nrm[1], 1, 1e-6),
    '+X start normal is (0,1)', out.nrm[0].toFixed(4) + ',' + out.nrm[1].toFixed(4));
  check(near(out.nrm[2], 0, 1e-6) && near(out.nrm[3], 1, 1e-6),
    '+X end normal is (0,1)', out.nrm[2].toFixed(4) + ',' + out.nrm[3].toFixed(4));
}

// Straight +Y move: direction (0,1) -> left normal (-1,0) on both ends.
{
  const { out, res } = run([seg(0, 0, 0, 10)]);
  check(res.count === 1, 'single +Y move emits one instance', res.count);
  check(near(out.nrm[0], -1, 1e-6) && near(out.nrm[1], 0, 1e-6),
    '+Y start normal is (-1,0)', out.nrm[0].toFixed(4) + ',' + out.nrm[1].toFixed(4));
  check(near(out.nrm[2], -1, 1e-6) && near(out.nrm[3], 0, 1e-6),
    '+Y end normal is (-1,0)', out.nrm[2].toFixed(4) + ',' + out.nrm[3].toFixed(4));
}

// L-turn (+X then +Y, shared junction): junction normal is the unit bisector
// of the two left normals (0,1) and (-1,0) -> (-1,1)/sqrt(2).
{
  const { out, res } = run([seg(0, 0, 10, 0), seg(10, 0, 10, 10)]);
  check(res.count === 2, 'L-turn emits two instances', res.count);
  const inv = 1 / Math.sqrt(2);
  check(near(out.nrm[2], -inv, 1e-4) && near(out.nrm[3], inv, 1e-4),
    'shared junction normal is mitered (-0.707,0.707)',
    out.nrm[2].toFixed(4) + ',' + out.nrm[3].toFixed(4));
  // Widths stay lateral: half-width nominal on the outer side.
  check(near(out.wid[0], 0.21, 1e-4), 'half-width still 0.21', out.wid[0].toFixed(5));
}

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
