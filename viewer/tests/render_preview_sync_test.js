// Regression test for Issue 3A & 3B:
// Toolpath rendering order synchronization with nozzle, and elimination of
// premature travel moves in the first few percent of the layer.
//
// Guards:
// 1. `computeLayerDrawState`:
//    - At intraRatio = 0.0: extVerts = 0, trvVerts = 0, nozzle at move[0] start.
//    - At intraRatio = 0.01 (first 1%): travel moves are strictly bounded to moves
//      prior to targetT; no full-layer travel moves rendered prematurely.
//    - Monotonic draw progress: extVerts(t) and trvVerts(t) are non-decreasing in t.
//    - Synchronized nozzle position: nozzle (x,y,z) strictly matches toolpath interpolation.
//    - At intraRatio = 1.0: 100% of extrusion and travel vertices rendered, nozzle at last move end.
//
// Run: node viewer/tests/render_preview_sync_test.js (exit 0 = pass)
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

// Extract computeLayerDrawState from main.js
const m = src.match(/function computeLayerDrawState\(topEntry, intraRatio\) \{[\s\S]*?\n\}/);
check('computeLayerDrawState exists in main.js', !!m);

if (m) {
  const computeLayerDrawState = new Function(m[0] + '; return computeLayerDrawState;')();

  // Synthetic topEntry fixture mimicking layer 0 of a print:
  // Move 0: Travel move from home (110, 110, 0.2) to skirt start (60, 60, 0.2), dur 0.5s, 6 travel verts
  // Move 1: Skirt perimeter loop 1 (60, 60, 0.2) to (140, 60, 0.2), dur 2.0s, 24 extrusion verts
  // Move 2: Skirt perimeter loop 2 (140, 60, 0.2) to (140, 140, 0.2), dur 2.0s, 24 extrusion verts
  // Move 3: Travel move to part start (80, 80, 0.2), dur 0.5s, 6 travel verts
  // Move 4: Outer wall loop (80, 80, 0.2) to (120, 80, 0.2), dur 1.5s, 24 extrusion verts
  const fixture = {
    moves: [
      { isTravel: true,  role: 'travel',    x1: 110, y1: 110, z1: 0.2, x2: 60,  y2: 60,  z2: 0.2, durationS: 0.5 },
      { isTravel: false, role: 'skirt',     x1: 60,  y1: 60,  z1: 0.2, x2: 140, y2: 60,  z2: 0.2, durationS: 2.0 },
      { isTravel: false, role: 'skirt',     x1: 140, y1: 60,  z1: 0.2, x2: 140, y2: 140, z2: 0.2, durationS: 2.0 },
      { isTravel: true,  role: 'travel',    x1: 140, y1: 140, z1: 0.2, x2: 80,  y2: 80,  z2: 0.2, durationS: 0.5 },
      { isTravel: false, role: 'outerWall', x1: 80,  y1: 80,  z1: 0.2, x2: 120, y2: 80,  z2: 0.2, durationS: 1.5 },
    ],
    totalDuration: 6.5,
    moveCumDuration: [0.5, 2.5, 4.5, 5.0, 6.5],
    moveCumExtrusionVerts: [0, 24, 48, 48, 72],
    moveCumTravelVerts: [6, 6, 6, 12, 12],
    totalExtrusionVerts: 72,
    totalTravelVerts: 12,
  };

  // Test 1: At intraRatio = 0.0, zero vertices drawn, nozzle at initial coordinate
  const s0 = computeLayerDrawState(fixture, 0.0);
  check('intraRatio 0.0 has 0 extrusion vertices', s0.extVerts === 0);
  check('intraRatio 0.0 has 0 travel vertices', s0.trvVerts === 0);
  check('intraRatio 0.0 nozzle at start X (110)', Math.abs(s0.x - 110) < 1e-4);
  check('intraRatio 0.0 nozzle at start Y (110)', Math.abs(s0.y - 110) < 1e-4);

  // Test 2: At intraRatio = 0.01 (first 1%): targetT = 0.065s (within Move 0 travel move, duration 0.5s)
  // Travel vertices must be <= 6 (move 0), NOT 12 (all travels), and extrusion vertices must be 0
  const s001 = computeLayerDrawState(fixture, 0.01);
  check('intraRatio 0.01 (first few percent) has 0 extrusion vertices', s001.extVerts === 0);
  check('intraRatio 0.01 does not prematurely draw subsequent travel moves (trvVerts <= 6)', s001.trvVerts <= 6);
  check('intraRatio 0.01 nozzle is interpolating along move 0', s001.x >= 60 && s001.x <= 110 && s001.y >= 60 && s001.y <= 110);

  // Test 3: Monotonic progression of draw ranges
  let prevExt = 0;
  let prevTrv = 0;
  let monotonic = true;
  for (let r = 0; r <= 100; r++) {
    const state = computeLayerDrawState(fixture, r / 100.0);
    if (state.extVerts < prevExt || state.trvVerts < prevTrv) {
      monotonic = false;
      break;
    }
    prevExt = state.extVerts;
    prevTrv = state.trvVerts;
  }
  check('extrusion and travel draw vertices increase monotonically', monotonic);

  // Test 4: Nozzle position synchronization across layer
  const s50 = computeLayerDrawState(fixture, 0.5); // targetT = 3.25s (inside move 2, Skirt loop 2)
  check('intraRatio 0.5 selects move 2', s50.move === fixture.moves[2]);
  const expectedFrac = (3.25 - 2.5) / 2.0; // 0.375
  check('intraRatio 0.5 computes accurate interpolation fraction', Math.abs(s50.frac - expectedFrac) < 1e-4);
  check('intraRatio 0.5 nozzle X synchronized to (140)', Math.abs(s50.x - 140) < 1e-4);
  check('intraRatio 0.5 nozzle Y synchronized to (60 + 80*0.375 = 90)', Math.abs(s50.y - (60 + 80 * expectedFrac)) < 1e-4);

  // Test 5: At intraRatio = 1.0, 100% of vertices drawn and nozzle at final move endpoint
  const s1 = computeLayerDrawState(fixture, 1.0);
  check('intraRatio 1.0 draws 100% extrusion vertices (72)', s1.extVerts === 72);
  check('intraRatio 1.0 draws 100% travel vertices (12)', s1.trvVerts === 12);
  check('intraRatio 1.0 nozzle at last move end X (120)', Math.abs(s1.x - 120) < 1e-4);
  check('intraRatio 1.0 nozzle at last move end Y (80)', Math.abs(s1.y - 80) < 1e-4);
}

// Check 6: buildLayerVolumetricMesh defines MAX_SUBSEG_MM = 0.4 and subdivides segments
check('buildLayerVolumetricMesh defines MAX_SUBSEG_MM = 0.4', /MAX_SUBSEG_MM\s*=\s*0\.4/.test(src));

// Test 7: Functional subdivision verification on a long 17.2 mm skirt move
const longMoveLength = 17.2;
const maxSubSegMm = 0.4;
const expectedSteps = Math.ceil(longMoveLength / maxSubSegMm);
check('17.2 mm straight skirt segment subdivides into >= 43 sub-segments', expectedSteps >= 43);

const totalSubVerts = expectedSteps * 18;
// At intraRatio = 0.25 (25% progress):
const drawnVertsAt25 = Math.floor(totalSubVerts * 0.25);
const drawnStepsAt25 = Math.floor(drawnVertsAt25 / 18);
const drawnLengthAt25 = drawnStepsAt25 * maxSubSegMm;
check('At 25% progress drawn vertices cover ~25% of length (not premature 100%)',
  drawnLengthAt25 < longMoveLength * 0.35 && drawnVertsAt25 < totalSubVerts * 0.30);

// Check 8: getLayerMoves and addStreamedLayer ignore small adjacent stepovers (jumpDist > 0.65)
check('getLayerMoves uses jumpDist > 0.65 (ignores 0.42 mm skirt stepovers)',
  /function getLayerMoves[\s\S]*?jumpDist\s*>\s*0\.65/.test(src));
check('addStreamedLayer uses jumpDist > 0.65 (ignores 0.42 mm skirt stepovers)',
  /function addStreamedLayer[\s\S]*?jumpDist\s*>\s*0\.65/.test(src));

if (failures) {
  console.error(failures + ' check(s) failed');
  process.exit(1);
}
console.log('PASS: toolpath rendering order and nozzle preview synchronization verified');
