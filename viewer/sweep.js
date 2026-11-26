// Tube-sweep core (CLAIM-931/932): ONE continuous watertight hull per bead.
//
// Replaces the box-per-move + stitch-frame pipeline. A bead is sampled along
// its true curve with parallel-transport frames; consecutive rings share
// vertices bit-exactly (same ring object referenced by both adjacent quad
// strips), so there are no joints to stitch, no miters, no fans — the hull
// is watertight by construction.
//
// Pure module: no DOM, no three.js import. The harness (sweep_harness.html)
// and the production path (main.js buildLayerVolumetricMesh) import this
// identical file — math cannot fork.
//
// Ring convention (matches tessera-render tube.rs where applicable):
// ring vertex i sits at angle -PI/2 + 2*PI*i/sides, so vertex 0 is exactly
// at the layer bottom (profile -1, deepest groove); top (+1) exact on
// even counts. Ring 0 of segment k+1 IS ring 1 of segment k (shared object).
'use strict';

/** Horner evaluation of a power-basis quintic (matches viewer + Rust). */
function horner6(c, u) {
  return ((((c[5] * u + c[4]) * u + c[3]) * u + c[2]) * u + c[1]) * u + c[0];
}

/** First derivative of a power-basis quintic (analytic tangent, exact). */
function horner6d1(c, u) {
  return c[1] + 2 * c[2] * u + 3 * c[3] * u * u + 4 * c[4] * u * u * u + 5 * c[5] * u * u * u * u;
}

/**
 * Sample a quintic bead centerline with curvature-adaptive steps.
 * Sagitta bound: no chord deviates more than maxSagitta from the curve.
 * Returns { points: [[x,y,z]...], tangents: [[x,y,z]...] } with the raw
 * endpoints preserved exactly (u=0 and u=1 always present).
 */
function sampleQuinticAdaptive(cx, cy, cz, maxSagitta) {
  const P = (u) => [horner6(cx, u), horner6(cy, u), horner6(cz, u)];
  const T = (u) => {
    const t = [horner6d1(cx, u), horner6d1(cy, u), horner6d1(cz, u)];
    const l = Math.hypot(t[0], t[1], t[2]) || 1;
    return [t[0] / l, t[1] / l, t[2] / l];
  };
  // Recursive bisection on sagitta, depth-capped (2^10 spans max).
  const us = [0, 1];
  const dev = (u0, u1) => {
    const um = 0.5 * (u0 + u1);
    const [mx, my, mz] = P(um);
    const [ax, ay, az] = P(u0);
    const [bx, by, bz] = P(u1);
    const dx = bx - ax, dy = by - ay, dz = bz - az;
    const l2 = dx * dx + dy * dy + dz * dz;
    if (l2 < 1e-18) return Math.hypot(mx - ax, my - ay, mz - az);
    let t = ((mx - ax) * dx + (my - ay) * dy + (mz - az) * dz) / l2;
    t = Math.max(0, Math.min(1, t));
    return Math.hypot(mx - ax - t * dx, my - ay - t * dy, mz - az - t * dz);
  };
  const stack = [[0, 1]];
  let guard = 0;
  while (stack.length && guard++ < 4096) {
    const [u0, u1] = stack.pop();
    if (u1 - u0 < 1 / 1024) continue;
    if (dev(u0, u1) <= maxSagitta) continue;
    const um = 0.5 * (u0 + u1);
    us.push(um);
    stack.push([u0, um], [um, u1]);
  }
  us.sort((a, b) => a - b);
  return { points: us.map(P), tangents: us.map(T), us };
}

/**
 * Parallel-transport frames along a centerline.
 * tangents: unit tangents. Returns { normals, binormals } with no twist pops:
 * each normal is the previous normal minus its tangent component,
 * renormalized; fallback reference when tangent is near-vertical.
 */
function parallelTransportFrames(tangents) {
  const n = tangents.length;
  const normals = new Array(n);
  const binormals = new Array(n);
  // Initial normal: perpendicular to first tangent.
  let ref = Math.abs(tangents[0][2]) > 0.9 ? [1, 0, 0] : [0, 0, 1];
  let nv = sub(ref, scale(tangents[0], dot(ref, tangents[0])));
  let nl = Math.hypot(nv[0], nv[1], nv[2]);
  if (nl < 1e-9) { nv = [1, 0, 0]; nl = 1; }
  nv = scale(nv, 1 / nl);
  for (let i = 0; i < n; i++) {
    if (i > 0) {
      // Transport: strip the tangent component of the previous normal.
      nv = sub(nv, scale(tangents[i], dot(nv, tangents[i])));
      const l = Math.hypot(nv[0], nv[1], nv[2]);
      if (l < 1e-9) {
        // Degenerate (reversal): pick any perpendicular.
        const t = tangents[i];
        nv = Math.abs(t[2]) > 0.9 ? [1, 0, 0] : [0, 0, 1];
        nv = sub(nv, scale(t, dot(nv, t)));
        const l2 = Math.hypot(nv[0], nv[1], nv[2]) || 1;
        nv = scale(nv, 1 / l2);
      } else {
        nv = scale(nv, 1 / l);
      }
    }
    normals[i] = nv.slice();
    const b = cross(tangents[i], nv);
    const bl = Math.hypot(b[0], b[1], b[2]) || 1;
    binormals[i] = scale(b, 1 / bl);
  }
  return { normals, binormals };
}

function dot(a, b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }
function sub(a, b) { return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]; }
function scale(a, s) { return [a[0] * s, a[1] * s, a[2] * s]; }
function cross(a, b) {
  return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
}

/**
 * Sweep an elliptical tube along the sampled centerline.
 * widths[i], heights[i]: full extrusion width / layer height per station.
 * sides: ring vertex count (>= 3).
 * capStart/capEnd: fan caps only at true run ends (never at joints —
 *   there are no joints: one strip per bead).
 * Returns { positions, normals, indices, rings } where rings[r] is the
 * array of vertex indices of ring r (ring r+1's start IS ring r's end —
 * shared, bit-exact, watertight by construction).
 */
function sweepTube(points, widths, heights, sides, capStart, capEnd) {
  if (sides < 3) throw new Error('tube needs at least 3 sides');
  if (points.length < 2) throw new Error('need at least 2 stations');
  const tangents = points.map((_, i) => {
    const a = points[Math.max(0, i - 1)], b = points[Math.min(points.length - 1, i + 1)];
    const t = sub(b, a);
    const l = Math.hypot(t[0], t[1], t[2]) || 1;
    return scale(t, 1 / l);
  });
  const { normals, binormals } = parallelTransportFrames(tangents);
  const positions = [], normalsOut = [], indices = [], rings = [];
  const nR = points.length;
  for (let r = 0; r < nR; r++) {
    const ring = [];
    const w2 = widths[r] / 2, h2 = heights[r] / 2;
    for (let i = 0; i < sides; i++) {
      const theta = -Math.PI / 2 + 2 * Math.PI * i / sides;
      const cn = Math.cos(theta), sn = Math.sin(theta);
      // lateral (normal dir) scaled by width, vertical-ish (binormal) by height
      const px = points[r][0] + normals[r][0] * cn * w2 + binormals[r][0] * sn * h2;
      const py = points[r][1] + normals[r][1] * cn * w2 + binormals[r][1] * sn * h2;
      const pz = points[r][2] + normals[r][2] * cn * w2 + binormals[r][2] * sn * h2;
      ring.push(positions.length / 3);
      positions.push(px, py, pz);
      // analytic outward normal (ellipse-corrected)
      const nx = normals[r][0] * cn / Math.max(1e-9, w2) + binormals[r][0] * sn / Math.max(1e-9, h2);
      const ny = normals[r][1] * cn / Math.max(1e-9, w2) + binormals[r][1] * sn / Math.max(1e-9, h2);
      const nz = normals[r][2] * cn / Math.max(1e-9, w2) + binormals[r][2] * sn / Math.max(1e-9, h2);
      const nl = Math.hypot(nx, ny, nz) || 1;
      normalsOut.push(nx / nl, ny / nl, nz / nl);
    }
    rings.push(ring);
  }
  // Side quads between consecutive rings (shared vertices — watertight).
  for (let r = 0; r < nR - 1; r++) {
    for (let i = 0; i < sides; i++) {
      const j = (i + 1) % sides;
      const a = rings[r][i], b = rings[r][j], c = rings[r + 1][j], d = rings[r + 1][i];
      indices.push(a, b, c, a, c, d);
    }
  }
  // End caps: fans to axis centers, ONLY at true run ends.
  if (capStart) {
    const c = positions.length / 3;
    const p0 = points[0];
    positions.push(p0[0], p0[1], p0[2]);
    const t = tangents[0];
    normalsOut.push(-t[0], -t[1], -t[2]);
    for (let i = 0; i < sides; i++) {
      const j = (i + 1) % sides;
      indices.push(c, rings[0][j], rings[0][i]);
    }
  }
  if (capEnd) {
    const c = positions.length / 3;
    const pN = points[nR - 1];
    positions.push(pN[0], pN[1], pN[2]);
    const t = tangents[nR - 1];
    normalsOut.push(t[0], t[1], t[2]);
    for (let i = 0; i < sides; i++) {
      const j = (i + 1) % sides;
      indices.push(c, rings[nR - 1][i], rings[nR - 1][j]);
    }
  }
  return { positions, normals: normalsOut, indices, rings };
}

/**
 * Watertight audit of a swept hull: every edge shared by exactly 2
 * triangles (closed manifold), Euler characteristic chi = V - E + F = 2
 * (topological sphere: tube + 2 caps), no NaN, no degenerate triangles.
 * Returns { closed, chi, verts, faces, edges, degenerate, nan }.
 */
function auditHull(positions, indices) {
  const V = positions.length / 3;
  const F = indices.length / 3;
  let nan = 0;
  for (const v of positions) if (!Number.isFinite(v)) nan++;
  const edgeCount = new Map();
  let degenerate = 0;
  for (let f = 0; f < F; f++) {
    const a = indices[3 * f], b = indices[3 * f + 1], c = indices[3 * f + 2];
    const ax = positions[3 * a], ay = positions[3 * a + 1], az = positions[3 * a + 2];
    const bx = positions[3 * b], by = positions[3 * b + 1], bz = positions[3 * b + 2];
    const cx = positions[3 * c], cy = positions[3 * c + 1], cz = positions[3 * c + 2];
    const ux = bx - ax, uy = by - ay, uz = bz - az;
    const vx = cx - ax, vy = cy - ay, vz = cz - az;
    const nx = uy * vz - uz * vy, ny = uz * vx - ux * vz, nz = ux * vy - uy * vx;
    if (Math.hypot(nx, ny, nz) < 1e-18) degenerate++;
    for (const [p, q] of [[a, b], [b, c], [c, a]]) {
      const key = p < q ? p * 100000000 + q : q * 100000000 + p;
      edgeCount.set(key, (edgeCount.get(key) || 0) + 1);
    }
  }
  let boundary = 0, nonmanifold = 0;
  for (const n of edgeCount.values()) {
    if (n === 1) boundary++;
    else if (n !== 2) nonmanifold++;
  }
  const E = edgeCount.size;
  return {
    closed: boundary === 0 && nonmanifold === 0 && nan === 0,
    chi: V - E + F,
    verts: V, faces: F, edges: E,
    boundaryEdges: boundary, nonmanifoldEdges: nonmanifold,
    degenerate, nan,
  };
}

// Node (tests) + browser (plain script tag, no modules in main.js) export.
if (typeof module !== 'undefined' && module.exports) {
  module.exports = { horner6, horner6d1, sampleQuinticAdaptive, parallelTransportFrames, sweepTube, auditHull };
}
if (typeof window !== 'undefined') {
  window.Sweep = { horner6, horner6d1, sampleQuinticAdaptive, parallelTransportFrames, sweepTube, auditHull };
}
