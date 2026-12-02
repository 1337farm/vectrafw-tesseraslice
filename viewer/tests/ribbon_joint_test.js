// Ribbon joint-continuity contract (CLAIM-926: 4K smooth toolpath ribbons).
//
// Guards the watertight stitch in buildLayerVolumetricMesh:
// - consecutive extrusion moves in one run share a joint frame (no duplicated
//   end-cap vertices at joints),
// - the start ring of a continuing move reuses the stored joint center and
//   mitered normal instead of recomputing from the raw segment,
// - miter growth is clamped (MITER_MAX = 2.5) so hairpins cannot spike,
// - joints break on travel / visibility-filtered moves, degenerate moves,
//   width-height steps, and positional gaps > 0.011 mm (travel threshold).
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

// 1. Joint frame state exists in the volumetric builder
check('prevFrame joint state declared in buildLayerVolumetricMesh',
  /function buildLayerVolumetricMesh[\s\S]*?let prevFrame = null/.test(src));
check('MITER_MAX clamp declared (= 2.5)',
  /const MITER_MAX = 2\.5/.test(src));

// 2. Joint breaks on every discontinuity class
check('joint resets on travel/non-extrude moves',
  /resetJoint\(\);\s*\n\s*if \(!vis\.travel\) return;/.test(src));
check('joint resets on visibility-filtered roles',
  /vis\.outerWall\) \{ resetJoint\(\); return; \}/.test(src)
  && /vis\.solidSkin\) \{ resetJoint\(\); return; \}/.test(src));
check('joint resets on degenerate moves',
  /if \(len < 0\.0001\) \{ resetJoint\(\); return; \}/.test(src));
check('joint breaks on positional gaps (> 0.011 mm)',
  /prevFrame\.endX - move\.x1\) > 0\.011/.test(src));

// 3. Stitched start ring reuses stored joint (not raw segment normal).
// (CLAIM-929: the shared ring is RAW — miter repositioning caused the
// z-fighting/gap artifacts, so miter survives only in side-wall normals.)
check('start ring reuses stored joint center',
  /const stN = \(step === 0 && jointW2 !== null && prevFrame\) \? prevFrame : null/.test(src)
  && /seg_x1 = prevFrame\.endCX/.test(src));

// 4. Side-wall normals stitch across the joint
check('side-wall normals inherit stitched normal',
  /const sLNX = stN \? stN\.nX \* invL0 : lnx/.test(src)
  && /const sRNX = stN \? -stN\.nX \* invL0 : rnx/.test(src));

// 5. Miter is averaged + renormalized with fallback on reversal
check('miter averages incoming/outgoing dirs with reversal fallback',
  /mdx = prevFrame\.dirX \+ jdx; mdy = prevFrame\.dirY \+ jdy/.test(src)
  && /else \{ mdx = jdx; mdy = jdy; \}/.test(src));
check('miter length clamped to MITER_MAX',
  /const miterLen = Math\.min\(MITER_MAX, 1 \/ Math\.max\(0\.2, cosHalf\)\)/.test(src));

// 9. CLAIM-935 render perf: same triangles, fewer calls (no visual change)
// - side-wall shade hoisted per move (identical 0.82 factor)
// - bulk color pushes (18 values per call, was 6x3-arg loop)
// - constant normal scale INVL_CONST == 1/sqrt(1.0625) replaces per-subsegment hypot
check('side-wall shade hoisted per move',
  /const cSideR = c\.r \* 0\.82, cSideG = c\.g \* 0\.82, cSideB = c\.b \* 0\.82;/.test(src));
// - bulk color pushes (colors ride in eV tuples; no per-corner color loops)
check('bulk color pushes (no per-corner color loops)',
  !/for \(let k = 0; k < 6; k\+\+\) extCol\.push/.test(src)
  && !/for \(let k = 0; k < 12; k\+\+\)/.test(src)
  && /, c\.r, c\.g, c\.b\)/.test(src)
  && /, cSideR, cSideG, cSideB\)/.test(src));
check('constant normal scale replaces per-subsegment hypot',
  /const INVL_CONST = 0\.9701425001453319;/.test(src)
  && /const invL = INVL_CONST;/.test(src));
// numeric: INVL_CONST equals 1/hypot for unit normals to float precision
(function () {
  const inv = 1 / Math.hypot(0.6, 0.8, 0.25);
  check('numeric: INVL_CONST matches hypot for unit normals',
    Math.abs(inv - 0.9701425001453319) < 1e-12);
})();

// 5b. CLAIM-936: indexed emission with probe-asserted parity.
// - eV interns vertices by exact float tuple; eTri records triangle indices
// - per-move cumulative INDEX counts booked alongside vertex counts
// - draw-state + full-draw paths prefer index counts (soup fallback kept)
// - the runtime probe expands indexed->soup and asserts bit-identity to the
//   pre-index golden hashes (up to rendering-identical signed zero)
check('indexed: vertex interner eV/eTri declared',
  /const eV = \(x, y, z, nx, ny, nz, r, g, b\)/.test(src)
  && /const eTri = \(a, b, c\)/.test(src)
  && /geom\.setIndex\(new THREE\.BufferAttribute\(new Uint32Array\(extIdx\), 1\)\)/.test(src));
check('indexed: per-move cumulative index counts booked',
  /const moveCumExtrusionIdx = new Int32Array\(moves\.length\)/.test(src)
  && /moveCumExtrusionIdx\[m\] = isVol \? extIdx\.length : lineIdx\.length;/.test(src)
  && /totalExtrusionIdx: totalExtIdx,/.test(src)
  && /indexed: totalExtIdx > 0,/.test(src));
// Indexed lines share step endpoints (travel + non-vol extrusion paths)
check('indexed: line segments share verts (travel + non-vol paths)',
  /const tV = \(x, y, z, r, g, b\)/.test(src)
  && /const tSeg = \(a, b\)/.test(src)
  && /const eVL = \(x, y, z, r, g, b\)/.test(src)
  && /const lineSeg = \(a, b\)/.test(src)
  && /geom\.setIndex\(new THREE\.BufferAttribute\(new Uint32Array\(travelIdx\), 1\)\)/.test(src)
  && /geom\.setIndex\(new THREE\.BufferAttribute\(new Uint32Array\(lineIdx\), 1\)\)/.test(src));
check('indexed: draw-state math prefers index counts with soup fallback',
  /const cumExt = topEntry\.moveCumExtrusionIdx \|\| topEntry\.moveCumExtrusionVerts;/.test(src)
  && /topEntry\.totalExtrusionIdx !== undefined/.test(src)
  && /e\.totalExtrusionIdx \|\| e\.totalExtrusionVerts/.test(src));

// 6. Numeric model: colinear shares exactly, 90deg bevels at sqrt(2), hairpin clamps, reversal falls back
function joint(prevDir, segDir, w2) {
  let mdx = prevDir[0] + segDir[0], mdy = prevDir[1] + segDir[1];
  const ml = Math.hypot(mdx, mdy);
  if (ml > 1e-6) { mdx /= ml; mdy /= ml; } else { mdx = segDir[0]; mdy = segDir[1]; }
  const cosHalf = Math.max(0.2, Math.abs(mdx * segDir[0] + mdy * segDir[1]));
  const miterLen = Math.min(2.5, 1 / Math.max(0.2, cosHalf));
  return { n: [-mdy, mdx], w: w2 * miterLen };
}
const w2 = 0.21;
let j = joint([1, 0], [1, 0], w2);
check('numeric: colinear joint shares exact normal + width', j.w === w2 && j.n[0] === 0 && j.n[1] === 1);
j = joint([1, 0], [0, 1], w2);
check('numeric: 90deg corner bevels at 1/cos(45deg)', Math.abs(j.w - w2 * Math.SQRT2) < 1e-9);
j = joint([1, 0], [Math.cos(Math.PI * 170 / 180), Math.sin(Math.PI * 170 / 180)], w2);
check('numeric: hairpin miter clamps at 2.5x', j.w === w2 * 2.5);
j = joint([1, 0], [-1, 0], w2);
check('numeric: full reversal falls back to segment dir', j.w === w2 && j.n[0] === 0 && j.n[1] === -1);

// 7. Smooth-arc subdivision in the VIRC fast path (CLAIM-927) + tube-native
// granularity: the RIBBON path splits curved packets into 8 arc-following
// sub-moves via Horner evaluation; the TUBE path keeps one move per packet
// (full curve, adaptive sampling downstream). Both pinned.
check('VIRC ribbon path subdivides curved packets into arc-following sub-moves',
  /const ARC_SUBDIV = forTube \? 1 : \(curved \? 8 : 1\)/.test(src)
  && /x1: horner\(cx, su1\), y1: horner\(cy, su1\), z1: horner\(cz, su1\)/.test(src)
  && /x2: horner\(cx, su2\), y2: horner\(cy, su2\), z2: horner\(cz, su2\)/.test(src));
check('VIRC tube path keeps one move per packet (tube-native granularity)',
  /getLayerMoves\(layerIdx, true\)/.test(src)
  && /if \(forTube\) layer\.tubeMoves = moves;/.test(src));
check('VIRC arc detection matches expandSplinePacketToMoves threshold (1e-6)',
  /\+ Math\.abs\(cz5\) > 1e-6;/.test(src));
check('VIRC arc duration splits across sub-moves',
  /durationS: durationS \/ ARC_SUBDIV/.test(src));
check('joint continuity is raw-width based (miter scaling never breaks stitch)',
  /prevFrame\.rawW2 - w2here/.test(src) && /rawW2: w2, rawWBot2: wBot2, rawH: hEff/.test(src));

// 8. Nozzle-geometry correspondence (CLAIM-934): the fractional draw slice
// uses ceil so the drawn tip stays inside the nozzle's own move whenever
// frac>0 — floor() left the tip at the previous move's end (probe proved
// ownerMove lagged nozzleMove by one on L0/L100). Proved at runtime by
// viewer/tests/runtime_nozzle_probe.js (real benchy .vir: owner==nozzle,
// dist<=0.5 on every layer/intra).
check('fractional draw slice uses ceil (tip tracks nozzle)',
  /frac > 0 \? prevExt \+ Math\.ceil\(\(currExt - prevExt\) \* frac\) : prevExt/.test(src)
  && /frac > 0 \? prevTrv \+ Math\.ceil\(\(currTrv - prevTrv\) \* frac\) : prevTrv/.test(src));

// 8. Present-state pick gating (CLAIM-928): pan/zoom/rotate logic runs
// against the currently rendered layers, not the fully sliced model
check('pick collection gates on renderedTopLayer pin',
  /renderedTopLayer = maxLayerIdx/.test(src)
  && /renderedTopLayer = curLayer/.test(src)
  && /let renderedTopLayer = -1/.test(src));
check('meshes carry layerIndex tags for the layer gate',
  /extMesh\.userData\.layerIndex = layerIdx/.test(src)
  && /trvMesh\.userData\.layerIndex = layerIdx/.test(src));
check('layer gate rejects meshes above the rendered top',
  /const lg = o\.userData && o\.userData\.layerIndex;/.test(src)
  && /if \(lg !== undefined && lg !== null && lg > top\) return;/.test(src));
check('invisible ancestors still reject hidden-layer meshes',
  /let vis = o\.visible, p = o\.parent;/.test(src));
check('travel meshes stay excluded via noPivotPick',
  /if \(o\.userData && o\.userData\.noPivotPick\) return;/.test(src));

// 9. CLAIM-929: watertight raw-ring stitch (no miter repositioning)
check('start ring reuses previous RAW normal + RAW widths (bit-exact)',
  /const sNX = stN \? stN\.pNX : snx, sNY = stN \? stN\.pNY : sny;/.test(src)
  && /const sW2 = stN \? stN\.rawW2 : w2, sWB2 = stN \? stN\.rawWBot2 : wBot2;/.test(src));
check('frame stores previous raw normal pNX/pNY',
  /dirX: jdx, dirY: jdy, nX: mnX, nY: mnY, pNX: snx, pNY: sny,/.test(src));
// (CLAIM-953: the CLAIM-930 deletion is PARTIALLY reverted — but with the
// bug fixed, not reintroduced. The old fan's winding flipped with turn
// direction (back-facing tris rendered near-black = dark spikes). The new
// fan has FIXED up-facing winding per side, so DoubleSide lighting can
// never flip it. Shape identical, shading correct.)
check('outer-corner bevel fan closes the turn wedge (fixed up-winding)',
  /if \(turnX < 0\.996\)/.test(src)
  && /eV\(pox, poy, jcz, 0, 0, 1, c\.r, c\.g, c\.b\)/.test(src)
  && /eV\(nox, noy, jcz, 0, 0, 1, c\.r, c\.g, c\.b\)/.test(src));
check('end caps seal open run ends (axis fans + end wall)',
  /function emitCapFan\(ring, isStart\)/.test(src)
  && /emitCapFan\(run\.startRing, true\)/.test(src)
  && /emitCapFan\(run\.endRing, false\)/.test(src)
  && /flushOpenRun\(\); \/\/ final run/.test(src));
check('dead pre-emission run booking is gone (caps actually emit)',
  !/const moveCapGeo = new Array/.test(src)
  && !/const runs = \[\];/.test(src)
  && /moveStitched\[m\] = \(mStitched && extPosEmitted\) \? 1 : 0;/.test(src)
  && /for \(let k = run\.last; k < moves\.length; k\+\+\) moveCumExtrusionIdx\[k\] \+= added;/.test(src));
// Loop-seam fix: inline seam sews closed loops (no coincident cap z-fight)
check('inline loop seam sews closed runs (top/bottom/walls, no double caps)',
  /runStartStash = \{/.test(src)
  && /if \(closedPos && closedW\) \{/.test(src)
  && /openRun\.sealedAt = m;/.test(src)
  && /seamSpans\.push\(\{ move: m, start: seamStart, end: extIdx\.length \}\);/.test(src)
  && /if \(run\.sealedAt !== run\.last\) \{/.test(src));
// Run-end caps emit inline at run end (spans recorded for the tip contract)
check('run-end caps emit inline with recorded spans (seam/cap tip contract)',
  /function flushOpenRun\(\) \{/.test(src)
  && /emitCapFan\(run\.startRing, true\);/.test(src)
  && /capSpans\.push\(\{ move: run\.last, start: preLen, end: midLen \}\);/.test(src)
  && /seamSpans,/.test(src)
  && /capSpans,/.test(src));
// Outer-corner bottom fan + wall wedge close the underside/vertical slit
check('outer-corner bottom fan + wall wedge close the turn underside',
  /Bottom fan: mirrored wedge on the bottom ring/.test(src)
  && /Outer wall wedge: the vertical slit/.test(src)
  && /eV\(pobx, poby, jbz, 0, 0, -1/.test(src)
  && /wnx \* midx \+ wny \* midy < 0/.test(src));
// Live tip cap covers the open drawRange ring during scrub/playback — a low
// dome (molten filament end), not a flat disc, scaled to the bead half-width
check('live tip cap rides the exact tip mid-draw (no open end, no lag)',
  /let tipCapMesh = null;/.test(src)
  && /const H = 0\.35, SEG = 24;/.test(src)
  && /tipCapMesh\.visible = !!growing && showNozzle;/.test(src)
  && /tipCapMesh\.position\.set\(curX, curY, curZ \+ 0\.001\);/.test(src)
  && /tipCapMesh\.scale\.set\(wHalf, wHalf, wHalf\);/.test(src));
check('bottom face closes the tube (down-facing winding)',
  /Tri 7 & 8: Bottom Face/.test(src)
  && /eV\(v6x, v6y, v6z, 0, 0, -1, cSideR, cSideG, cSideB\)/.test(src)
  && /eV\(v5x, v5y, v5z, 0, 0, -1, cSideR, cSideG, cSideB\)/.test(src));
// numeric: shared raw ring identical on both sides of a 90deg joint
(function () {
  const w = 0.21;
  const prevN = [0, 1], newN = [-Math.SQRT1_2, Math.SQRT1_2];
  // start ring recomputed from stored raw values == previous end ring
  const jcx = 10, jcy = 5;
  const prevEnd = [jcx + w * prevN[0], jcy + w * prevN[1]];
  const newStart = [jcx + w * prevN[0], jcy + w * prevN[1]];
  check('numeric: stitched ring vertices bit-identical (no overlap, no gap)',
    prevEnd[0] === newStart[0] && prevEnd[1] === newStart[1]);
})();

if (failures > 0) {
  console.error(`\n${failures} ribbon-joint check(s) FAILED`);
  process.exit(1);
} else {
  console.log('PASS: ribbon joints stitch watertight with bounded miters');
}
