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
// 7. Sweep topology: hairpin (180deg) is watertight too — the case the
//    ribbon path z-fights (folded overlap). Mitered joints, no overlap.
{
  const tb = sweepTube(
    [[0, 0, 0.2], [5, 0, 0.2], [5, 0.01, 0.2], [0, 0.02, 0.2]],
    { w2: 0.21, wBot2: 0.172, hEff: 0.19, color: [1, 1, 1] });
  const a = auditTube(tb);
  check('swept hairpin is watertight (mitered, no fold overlap)',
    a.boundary === 0 && a.nonManifold === 0 && a.euler === 2);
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

if (failures > 0) { console.error(`--- ${failures} FAILED ---`); process.exit(1); }
console.log('PASS: tube-shader workflow contract (curve in, smooth hull out)');
