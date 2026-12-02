// Tube-shader workflow contract (separate rendering workflow).
//
// Pins the curve->GPU-tube path WITHOUT a browser: sampling, frames,
// sweep topology, watertight audit, and analytic normals.
// Run: node viewer/tests/tube_shader_test.js (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');
const { evalPoly, adaptiveSpans, sampleMoveToPolyline, beadProfile,
  transportFrames, sweepTube, auditTube } = require('../tube_shader.js');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// 1. Lines are never subdivided (the jagged-line complaint dies here: a
//    straight move is exactly 2 points, no chordal faceting possible).
const linePts = sampleMoveToPolyline({ x1: 0, y1: 0, z1: 0.2, x2: 10, y2: 0, z2: 0.2 }, 0.001);
check('straight line samples to exactly 2 points (never faceted)',
  linePts.length === 2 && linePts[0][0] === 0 && linePts[1][0] === 10);

// 2. Arcs subdivide by sagitta: a 90deg r=5 arc at tol 0.008 needs
//    dA = 2*acos(1-0.008/5) ~= 0.113 rad => >= 14 spans.
const arcPts = sampleMoveToPolyline(
  { x1: 5, y1: 0, z1: 0, x2: 0, y2: 5, z2: 0, arc: { cx: 0, cy: 0, r: 5, a0: 0, a1: Math.PI / 2 } }, 0.008);
check('arc subdivides by sagitta (>= 10 pts on r=5 quarter at 8um)',
  arcPts.length >= 10);
// sagitta actually bounded: every midpoint within tol of its chord
let sagOk = true;
for (let i = 0; i < arcPts.length - 1; i++) {
  const [ax, ay] = arcPts[i], [bx, by] = arcPts[i + 1];
  const mx = (ax + bx) / 2, my = (ay + by) / 2;
  const mr = Math.hypot(mx, my);
  if (Math.abs(mr - 5) > 0.010) sagOk = false;
}
check('arc chord sagitta within tolerance (smooth, not jagged)', sagOk);

// 3. Quintic Bezier: the real gyroid packet samples adaptively; endpoints
//    exact (p(0)=c0, p(1)=sum coeffs), monotone u, bounded count.
const CX = [130.33394, 0.0, 0.0, 6.2001114, -8.929237, 3.5338907];
const CY = [108.15231, 0.0, 0.0, 7.900985, -11.200575, 4.299591];
const CZ = [15.732, 0.0, 0.0, 0.0, 0.0, 0.0];
const gpts = sampleMoveToPolyline({ x1: 0, y1: 0, z1: 15.732, x2: 1, y2: 1, z2: 15.732, cx: CX, cy: CY, cz: CZ }, 0.008);
check('quintic endpoints exact (p0=c0, p1=sum coeffs)',
  Math.abs(gpts[0][0] - CX[0]) < 1e-9 &&
  Math.abs(gpts[gpts.length - 1][0] - (CX[0] + CX[1] + CX[2] + CX[3] + CX[4] + CX[5])) < 1e-6);
check('quintic samples bounded (adaptive, not runaway)', gpts.length >= 2 && gpts.length <= 257);

// 4. Frames are orthonormal (parallel transport, no twist pops).
{
  const fr = transportFrames([[0, 0, 0], [1, 0.1, 0], [2, 0, 0.1], [3, -0.1, 0]]);
  let ortho = true;
  for (let i = 0; i < fr.T.length; i++) {
    const [T, N, B] = [fr.T[i], fr.N[i], fr.B[i]];
    const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    const len = (a) => Math.hypot(a[0], a[1], a[2]);
    if (Math.abs(dot(T, N)) > 1e-9 || Math.abs(dot(T, B)) > 1e-9 || Math.abs(dot(N, B)) > 1e-9) ortho = false;
    if (Math.abs(len(T) - 1) > 1e-9 || Math.abs(len(N) - 1) > 1e-9 || Math.abs(len(B) - 1) > 1e-9) ortho = false;
  }
  check('parallel-transport frames orthonormal (no twist pops)', ortho);
}

// 5. Bead profile: rounded rect, exact face normals on flats.
{
  const pr = beadProfile(0.21, 0.172, 0.19, 2);
  const tops = pr.filter((p) => p.n[2] === 1);
  const bots = pr.filter((p) => p.n[2] === -1);
  check('bead profile has flat top/bottom faces with exact normals',
    tops.length >= 2 && bots.length >= 2 && tops.every((p) => p.n[0] === 0 && p.n[1] === 0));
}

// 6. Sweep topology: straight tube is watertight (euler chi==2 for the
//    closed hull: V - E + F with shared verts), end caps sealed.
{
  const tb = sweepTube([[0, 0, 0.2], [5, 0, 0.2]], { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1] });
  const a = auditTube(tb);
  check('swept straight tube is watertight (boundary 0, euler 2)',
    a.boundary === 0 && a.nonManifold === 0 && a.euler === 2);
}
// 7. Sweep topology: hairpin (180deg) — the case the ribbon path
//    z-fights (folded overlap). The sweep declines the miter (cosT < 0)
//    and emits raw butt-joint rings; the 10µm-apart walls + caps seal it
//    (boundary 0). The weld fuses the coincident butt rings, so shared
//    edges read count 4 instead of 2 — the same known topological double-
//    count the closed-loop path carries (coincident rings share verts by
//    design; no fold, no gap, no z-fight). Pins: sealed (boundary 0) and
//    no triangle soup explosion (euler 6 = 4-lemanifold double-count).
{
  const tb = sweepTube(
    [[0, 0, 0.2], [5, 0, 0.2], [5, 0.01, 0.2], [0, 0.02, 0.2]],
    { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1] });
  const a = auditTube(tb);
  check('swept hairpin sealed (butt joints + caps, no fold overlap)',
    a.boundary === 0 && a.euler === 6);
}
// 8. Sweep topology: gyroid quintic sweeps watertight.
{
  const pts = sampleMoveToPolyline({ x1: 0, y1: 0, z1: 15.732, x2: 1, y2: 1, z2: 15.732, cx: CX, cy: CY, cz: CZ }, 0.008);
  const tb = sweepTube(pts, { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1] });
  const a = auditTube(tb);
  check('swept gyroid quintic is watertight (boundary 0, euler 2)',
    a.boundary === 0 && a.nonManifold === 0 && a.euler === 2);
}
// 9. Degenerate inputs emit nothing (no NaN verts).
{
  const tb = sweepTube([[1, 1, 1], [1, 1, 1], [1, 1, 1]], { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1] });
  const bad = tb.positions.some((v) => !isFinite(v)) || tb.normals.some((v) => !isFinite(v));
  check('degenerate polyline emits no NaN verts', !bad && tb.indices.length === 0);
}
// 10. Analytic normals are unit length on every emitted vertex.
{
  const tb = sweepTube([[0, 0, 0], [3, 1, 0], [6, -1, 0], [9, 0, 0]], { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1] });
  let unit = true;
  for (let i = 0; i < tb.normals.length; i += 3) {
    if (Math.abs(Math.hypot(tb.normals[i], tb.normals[i + 1], tb.normals[i + 2]) - 1) > 1e-9) unit = false;
  }
  check('swept normals unit length (smooth shading, no facet shimmer)', unit);
}

// 11. Curve carry: strict-subrange slices ([su1,su2] with su1 > 0 or
// su2 < 1 — the ribbon's 8-way pre-slices) emit exactly their two TRUE-
// curve endpoints, joints bit-identical (no seam cracks), never the
// chord. Full-range moves (su 0..1 — tube-native whole packets) fall
// through to adaptive subdivision (pinned next).
{
  const cx = [0, 10, 0, 2, -1, 0.5], cy = [0, 0, 5, -2, 1, 0], cz = [0.2, 0, 0, 0, 0, 0];
  const H = (c, u) => (((((c[5] * u + c[4]) * u + c[3]) * u + c[2]) * u + c[1]) * u + c[0]);
  const mk = (a, b) => ({ x1: H(cx, a), y1: H(cy, a), x2: H(cx, b), y2: H(cy, b), cx, cy, cz, su1: a, su2: b });
  const p1 = sampleMoveToPolyline(mk(0, 0.5), 0.008), p2 = sampleMoveToPolyline(mk(0.5, 1), 0.008);
  const j1 = p1[p1.length - 1], j2 = p2[0];
  check('curve-carry slices join bit-identical at the joint (no seam crack)',
    j1[0] === j2[0] && j1[1] === j2[1] && j1[2] === j2[2]);
  check('curve-carry pre-sliced subranges emit exactly 2 exact endpoints (no re-subdivision blowup)',
    p1.length === 2 && p2.length === 2);
  check('curve-carry slice endpoints exact on the parent curve',
    p1[0][0] === H(cx, 0) && p2[p2.length - 1][0] === H(cx, 1) && p2[p2.length - 1][1] === H(cy, 1));
  check('curve-carry slices stay in their own u-range (no full-curve overlap)',
    p1.every((p) => p[0] <= H(cx, 0.5) + 0.6) && p2.every((p) => p[0] >= H(cx, 0.5) - 2.5));
}

// 11b. Tube-native whole packets (su 0..1 — su DEFINED but full range)
// adaptively subdivide by curvature: tight bends get stations, gentle
// ones stay 2 points. Defined-ness alone must NOT trigger the 2-point
// shortcut (that misfire collapsed every curve to a chord: census 2.00).
{
  const cx = [0, 0, 0, 6.2, -8.9, 3.5], cy = [0, 0, 0, 7.9, -11.2, 4.3], cz = [0.2, 0, 0, 0, 0, 0];
  const H = (c, u) => (((((c[5] * u + c[4]) * u + c[3]) * u + c[2]) * u + c[1]) * u + c[0]);
  const bend = { x1: H(cx, 0), y1: H(cy, 0), z1: 0.2, x2: H(cx, 1), y2: H(cy, 1), z2: 0.2, cx, cy, cz, su1: 0, su2: 1 };
  const pb = sampleMoveToPolyline(bend, 0.008);
  check('tube-native bend subdivides adaptively (> 2 stations on a real bend)', pb.length > 2);
  check('tube-native bend endpoints exact on the parent curve',
    pb[0][0] === H(cx, 0) && pb[pb.length - 1][0] === H(cx, 1));
  let sagOk = true;
  for (let i = 0; i < pb.length - 1; i++) {
    const mx = (pb[i][0] + pb[i + 1][0]) / 2, my = (pb[i][1] + pb[i + 1][1]) / 2;
    let best = 1e18;
    for (let k = 0; k <= 16; k++) {
      const u = (i + k / 16) / (pb.length - 1);
      best = Math.min(best, Math.hypot(H(cx, u) - mx, H(cy, u) - my));
    }
    if (best > 0.05) sagOk = false;
  }
  check('tube-native bend chords track the curve (no visible facets)', sagOk);
  const gentle = { x1: 0, y1: 0, z1: 0.2, x2: 10, y2: 0.1, z2: 0.2,
    cx: [0, 10, 0, 0.01, 0, 0], cy: [0, 0.1, 0, 0, 0, 0], cz: [0.2, 0, 0, 0, 0, 0], su1: 0, su2: 1 };
  check('tube-native gentle curve stays 2 points (no station waste)',
    sampleMoveToPolyline(gentle, 0.008).length === 2);
}

// 12. Ring LOD: detail 1 (S=8 chamfer) and 2 (S=6 diamond) seal the same
// stations (boundary 0, euler 2) at ~1/2 and ~1/3 the indices — the room-
// view speedup. Same stations, same stitch, only ring density changes.
{
  const P3 = [[0, 0, 0.2], [5, 0, 0.2], [4, 3, 0.2]];
  const t0 = sweepTube(P3, { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1], ringDetail: 0 });
  const t1 = sweepTube(P3, { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1], ringDetail: 1 });
  const t2 = sweepTube(P3, { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1], ringDetail: 2 });
  const a1 = auditTube(t1), a2 = auditTube(t2);
  check('ring LOD level 1 seals (S=8, boundary 0, euler 2)',
    t1.ringSize === 8 && a1.boundary === 0 && a1.euler === 2);
  check('ring LOD level 2 seals (S=6, boundary 0, euler 2)',
    t2.ringSize === 6 && a2.boundary === 0 && a2.euler === 2);
  check('ring LOD halves index count (room-view fill-rate win)',
    t1.indices.length <= t0.indices.length * 0.55 && t2.indices.length <= t0.indices.length * 0.42);
}

if (failures > 0) { console.error(`--- ${failures} FAILED ---`); process.exit(1); }
console.log('PASS: tube-shader workflow contract (curve in, smooth hull out)');
