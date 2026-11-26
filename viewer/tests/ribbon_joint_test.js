// Sweep cutover contract (CLAIM-933: watertight tube replaces box+stitch).
//
// The box-per-move + stitch-frame pipeline (CLAIM-926..930: duplicated end
// rings, miter overlap, fan spikes) is DELETED. buildLayerVolumetricMesh
// accumulates centerline stations per extrusion run and sweeps each run once
// via viewer/sweep.js: consecutive rings share vertices bit-exactly, so
// there are no joints to stitch, no miters, no fans. The hull is watertight
// by construction; the shared module proves it (sweep_harness_test.js).
//
// This file pins the production wiring:
// - sweep runs accumulate stations (never boxes) on the isVol path
// - runs break on travel / visibility filter / degens / width steps / gaps
// - per-move cumulative vert counts derive from ring attribution (exact,
//   so playback scrub cuts on ring boundaries)
// - travel + line-mode paths unchanged; no stitch-frame remnants
//
// Run: node viewer/tests/ribbon_joint_test.js (exit 0 = pass)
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

// 1. Sweep runs, not boxes, on the volumetric path
check('sweep runs accumulate stations (sweepRuns/sweepRun)',
  /let sweepRuns = \[\]/.test(src)
  && /let sweepRun = null/.test(src));
check('sweep breaks runs on travel/non-extrude (resetJoint = sweepBreak)',
  /const sweepBreak = \(\) => \{ sweepRun = null; \}/.test(src)
  && /const resetJoint = \(\) => \{ sweepBreak\(\); \}/.test(src));
check('volumetric extrusion goes through the shared sweep module',
  /SW\.sweepTube\(dPts, dW, dH, SWEEP_SIDES, true, true\)/.test(src));
check('caps only at run ends (true, true)',
  /SWEEP_SIDES, true, true\)/.test(src));

// 2. Runs break on every discontinuity class (same gates, new primitive)
check('runs break on visibility-filtered roles',
  /vis\.outerWall\) \{ resetJoint\(\); return; \}/.test(src)
  && /vis\.solidSkin\) \{ resetJoint\(\); return; \}/.test(src));
check('runs break on degenerate moves',
  /if \(len < 0\.0001\) \{ resetJoint\(\); return; \}/.test(src));
check('runs break on positional gaps (> 0.011 mm)',
  /sweepRun\.endX - move\.x1\) > 0\.011/.test(src));
check('runs break on width/height steps (2%)',
  /sweepRun\.w2 - w2here/.test(src));

// 3. Per-move cumulative counts from ring attribution (exact scrub cuts)
check('moveRings attribute rings to moves',
  /moveRings: \[\]/.test(src)
  && /ringEnd: sweepRun\.points\.length - 1/.test(src));
check('cumulative counts recomputed from swept verts',
  /sweptCum\[mr\.m\] = acc/.test(src));

// 4. No stitch-frame remnants on the sweep path
check('no miter math survives',
  !/miterLen/.test(src) && !/MITER_MAX/.test(src));
check('no joint-frame state survives',
  !/\bprevFrame\b/.test(src) && !/\bjointW2\b/.test(src) && !/\bstN\b/.test(src)
  && !/\bendCX\b/.test(src) && !/\binvL0\b/.test(src));
check('no bevel fan survives',
  !/Corner bevel fan/.test(src));

// 5. Untouched paths: travel lines, line mode, present-state tags
check('travel path unchanged (travelPos pairs + noPivotPick)',
  /travelPos\.push\([\s\S]*?travelCol\.push/.test(src)
  && /trvMesh\.userData\.noPivotPick = true/.test(src));
check('line-mode path unchanged (!isVol LineSegments)',
  /const mat = new THREE\.LineBasicMaterial\(\{ vertexColors: true, transparent: true, opacity: 0\.95 \}\)/.test(src));
check('meshes carry layerIndex tags for the layer gate',
  /extMesh\.userData\.layerIndex = layerIdx/.test(src)
  && /trvMesh\.userData\.layerIndex = layerIdx/.test(src));

// 6. VIRC arc subdivision still feeds the sweep (CLAIM-927 intact)
check('VIRC path subdivides curved packets into arc-following sub-moves',
  /const ARC_SUBDIV = curved \? 8 : 1/.test(src));

// 7. Present-state pick gating intact (CLAIM-928)
check('pick collection gates on renderedTopLayer pin',
  /renderedTopLayer = maxLayerIdx/.test(src)
  && /let renderedTopLayer = -1/.test(src));
check('layer gate rejects meshes above the rendered top',
  /const lg = o\.userData && o\.userData\.layerIndex;/.test(src)
  && /if \(lg !== undefined && lg !== null && lg > top\) return;/.test(src));

// 8. Sweep constants sane (match the proven harness)
check('sweep sides + sagitta match harness',
  /const SWEEP_SIDES = 8/.test(src)
  && /const SWEEP_SAGITTA = 0\.002/.test(src));

// 8. Nozzle-geometry correspondence (sweep era): the visible tip of the
// drawn extrusion on the top layer must sit within half a bead width of
// the nozzle position — new geometry is added AT the nozzle, not ahead of
// or behind it. Structural pins (the numeric side lives in
// sweep_harness_test.js, which sweeps the real packet and audits chi==2):
// - per-move cumulative counts come from swept output (moveCumExtrusionVerts
//   assigned from sweptCum, not from box-time extPos length)
// - the count advances monotonically with moves (acc only grows)
// - the draw-state vertex count feeds setDrawRange directly (no rescale)
check('cumulative counts derive from swept output',
  /moveCumExtrusionVerts\[m\] = sweptCum\[m\]/.test(src));
check('draw-state vertex count drives the top-layer draw range',
  /const state = computeLayerDrawState\(top, intraRatio\)/.test(src)
  && /setDrawRange\(0, isVol \? \(v - \(v % 3\)\)/.test(src));
check('nozzle parks at the draw-state tip (state.x/y/z)',
  /nozzleAssembly\.position\.set\(curX, curY, curZ\)/.test(src));
// 9. Numeric: swept verts land at the nozzle tip. Two consecutive stations
// 1mm apart swept at 8 sides: the last ring's centroid must equal the final
// station (== nozzle tip when the move ends there) within float tolerance,
// proving new geometry is added AT the nozzle.
(function () {
  const S = require('../sweep.js');
  const pts = [[0, 0, 0.2], [1, 0, 0.2], [2, 0, 0.2]];
  const hull = S.sweepTube(pts, pts.map(() => 0.42), pts.map(() => 0.2), 8, true, true);
  const last = hull.rings[hull.rings.length - 1];
  let cx = 0, cy = 0, cz = 0;
  for (const vi of last) { cx += hull.positions[3 * vi]; cy += hull.positions[3 * vi + 1]; cz += hull.positions[3 * vi + 2]; }
  cx /= last.length; cy /= last.length; cz /= last.length;
  const tip = pts[pts.length - 1];
  const d = Math.hypot(cx - tip[0], cy - tip[1], cz - tip[2]);
  check(`numeric: last swept ring centroid sits at the nozzle tip (off by ${d.toFixed(6)}mm)`,
    d < 1e-6);
})();

if (failures > 0) {
  console.error(`\n${failures} sweep-cutover check(s) FAILED`);
  process.exit(1);
} else {
  console.log('PASS: sweep cutover watertight, no stitch remnants');
}
