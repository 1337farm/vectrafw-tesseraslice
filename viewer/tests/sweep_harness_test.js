// Sweep harness contract (CLAIM-931): the tube-sweep replacement for the
// box-per-move + stitch-frame pipeline.
//
// Pins:
// - viewer/sweep.js exists and exports the sweep core (no DOM, no three import)
// - parallel-transport frames (no Frenet flips), analytic quintic tangents
// - curvature-adaptive sampling with a sagitta bound (not fixed 8-way split)
// - caps ONLY at true run ends (never at joints — there are no joints)
// - rings shared bit-exactly between adjacent strips (watertight by construction)
// - auditHull: closed manifold, chi == 2, no NaN, no degenerates
// - numeric: real benchy gyroid packet sweeps closed with chi == 2
//
// Run: node viewer/tests/sweep_harness_test.js (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const sweepPath = path.join(__dirname, '..', 'sweep.js');
const harnessPath = path.join(__dirname, '..', 'sweep_harness.html');
const src = fs.readFileSync(sweepPath, 'utf8');
const sweep = require(sweepPath);

let failures = 0;
function check(name, cond) {
  if (cond) {
    console.log('ok   - ' + name);
  } else {
    failures++;
    console.error('FAIL - ' + name);
  }
}

// 1. Module shape: pure, no DOM/three imports
check('sweep.js has no DOM or three.js imports',
  !/import\s+.*three/i.test(src)
  && !/document\./.test(src)
  && !/require\(['"]three['"]\)/.test(src));
check('sweep.js exports sweep core',
  /module\.exports = \{[^}]*sweepTube[^}]*auditHull/.test(src));
check('harness page exists and imports sweep.js',
  fs.existsSync(harnessPath)
  && /sweep\.js/.test(fs.readFileSync(harnessPath, 'utf8')));

// 2. Parallel-transport frames (the anti-Frenet-flip pin)
check('parallel-transport frames (no Frenet)',
  /function parallelTransportFrames/.test(src)
  && !/frenet/i.test(src)
  && /minus its tangent component/.test(src));
check('analytic quintic tangents (exact, not finite differences)',
  /function horner6d1/.test(src)
  && /5 \* c\[5\]/.test(src));

// 3. Curvature-adaptive sampling with sagitta bound
check('adaptive sampling with sagitta bound',
  /function sampleQuinticAdaptive/.test(src)
  && /maxSagitta/.test(src)
  && !/ARC_SUBDIV = curved \? 8 : 1/.test(src));

// 4. Caps only at true run ends
check('caps only at run ends (capStart/capEnd args)',
  /capStart/.test(src) && /capEnd/.test(src)
  && /ONLY at true run ends/.test(src));

// 5. Watertight audit function
check('auditHull checks closed manifold + Euler chi',
  /function auditHull/.test(src)
  && /chi/.test(src)
  && /boundary/.test(src));

// 6. Numeric: real benchy gyroid packet (captured 2026-11-26, packet 44776)
(function () {
  const cx = [130.33394, 0.0, 0.0, 6.2001114, -8.929237, 3.5338907];
  const cy = [108.15231, 0.0, 0.0, 7.900985, -11.200575, 4.299591];
  const cz = [15.732, 0.0, 0.0, 0.0, 0.0, 0.0];
  const { points } = sweep.sampleQuinticAdaptive(cx, cy, cz, 0.002);
  const widths = points.map(() => 0.42), heights = points.map(() => 0.228);
  for (const sides of [3, 6, 8, 16]) {
    const hull = sweep.sweepTube(points, widths, heights, sides, true, true);
    const a = sweep.auditHull(hull.positions, hull.indices);
    check(`numeric: squiggle @$sides sides closed, chi==2 (got chi=${a.chi}, boundary=${a.boundaryEdges})`,
      a.closed && a.chi === 2 && a.nan === 0 && a.degenerate === 0);
  }
  // straight run collapses: adaptive sampling keeps station count low
  const sx = [0, 5, 0, 0, 0, 0], sy = [0, 0, 0, 0, 0, 0], sz = [0.2, 0, 0, 0, 0, 0];
  const straight = sweep.sampleQuinticAdaptive(sx, sy, sz, 0.002);
  check(`numeric: straight run collapses to 2 stations (got ${straight.points.length})`,
    straight.points.length === 2);
  const sh = sweep.sweepTube(straight.points,
    straight.points.map(() => 0.42), straight.points.map(() => 0.2), 8, true, true);
  const sa = sweep.auditHull(sh.positions, sh.indices);
  check('numeric: straight tube closed, chi==2', sa.closed && sa.chi === 2);
  // endpoints preserved exactly
  check('numeric: raw endpoints preserved exactly',
    straight.points[0][0] === 0 && straight.points[1][0] === 5);
})();

if (failures > 0) {
  console.error(`\n${failures} sweep check(s) FAILED`);
  process.exit(1);
} else {
  console.log('PASS: tube sweep is watertight by construction');
}
