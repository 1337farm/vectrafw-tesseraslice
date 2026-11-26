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
check('volumetric extrusion goes through window.Sweep.sweepTube',
  /window\.Sweep\.sweepTube\(run\.points, run\.widths, run\.heights/.test(src)
  || /SW\.sweepTube\(run\.points, run\.widths, run\.heights/.test(src));
check('caps only at run ends (true, true)',
  /sweepTube\(run\.points, run\.widths, run\.heights, SWEEP_SIDES, true, true\)/.test(src));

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

if (failures > 0) {
  console.error(`\n${failures} sweep-cutover check(s) FAILED`);
  process.exit(1);
} else {
  console.log('PASS: sweep cutover watertight, no stitch remnants');
}
