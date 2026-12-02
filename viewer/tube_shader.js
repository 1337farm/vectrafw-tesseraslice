// Tube-shader geometry builder (separate rendering workflow).
//
// A different answer to line rendering: instead of stitching flat ribbon
// quads on the CPU, hand the GPU a *curve* — each extrusion move becomes one
// instanced tube segment swept along its TRUE path (line / arc / quintic
// Bezier), with a rounded-rectangle (squished bead) cross-section, analytic
// normals, and mitered joints computed in the vertex shader from neighbor
// attributes. No CPU joint stitching, no shared-ring bookkeeping, no
// bevel fans: the curve is the geometry.
//
// CPU side (this module):
// - sampleMoveToPolyline(move, opts): adaptive sampler — lines stay 2 points,
//   arcs subdivide by sagitta, quintic Beziers subdivide by curvature
//   (de Casteljau midpoint-flatness test). Returns centerline points.
// - buildTubeBuffers(polylines, opts): sweep a rounded-rect cross-section
//   along each polyline with parallel-transport frames (no twist pops),
//   miter joints between consecutive segments (inner/outer trim, no overlap,
//   no gap), sealed end caps. Returns indexed BufferGeometry-ready arrays.
// - All math is plain functions over arrays: unit-testable in node, no GL.
//
// GPU side (tube_harness.html provides the ShaderMaterial):
// - per-vertex attributes: position (centerline), normal (analytic, from the
//   swept profile — NOT averaged), color, plus aJoint (miter direction) so
//   the shader can round the joint bead without CPU fans.
// - lighting: half-Lambert + Blinn-Phong specular in the fragment shader;
//   DoubleSide off (watertight hull needs no backfaces), flat shading off
//   (smooth analytic normals => 4K-smooth highlights, no facet shimmer).
'use strict';

// ---- curve sampling -------------------------------------------------------

// Cubic/quintic Bezier evaluation (power basis matches VectraIr packets:
// p(u) = sum c[i]*u^i). Horner, bit-identical to the viewer's Horner eval.
function evalPoly(coeffs, u) {
  let v = 0;
  for (let i = coeffs.length - 1; i >= 0; i--) v = v * u + coeffs[i];
  return v;
}

// de Casteljau flatness: max deviation of a Bezier span from its chord,
// measured at u=0.5. Recurse while flatness > tol. Returns [u0..u1] spans.
function adaptiveSpans(px, py, pz, tol) {
  const spans = [];
  const stack = [[0, 1]];
  const mid = (a, b) => (a + b) / 2;
  while (stack.length) {
    const [u0, u1] = stack.pop();
    const um = mid(u0, u1);
    // chord midpoint vs curve midpoint (de Casteljau at u=0.5 of the span)
    const ax = evalPoly(px, u0), ay = evalPoly(py, u0), az = evalPoly(pz, u0);
    const bx = evalPoly(px, u1), by = evalPoly(py, u1), bz = evalPoly(pz, u1);
    // quadratic Bezier midpoint = (P0 + 2*C + P1)/4; approximate the span's
    // control influence by sampling quarter points (cheap curvature proxy
    // that is exact for lines: zero deviation => no subdivision, ever).
    const q0x = evalPoly(px, u0 + (u1 - u0) * 0.25), q0y = evalPoly(py, u0 + (u1 - u0) * 0.25), q0z = evalPoly(pz, u0 + (u1 - u0) * 0.25);
    const q1x = evalPoly(px, u0 + (u1 - u0) * 0.75), q1y = evalPoly(py, u0 + (u1 - u0) * 0.75), q1z = evalPoly(pz, u0 + (u1 - u0) * 0.75);
    // deviation of quarter points from the chord (2x the curve-vs-chord sagitta bound)
    const dev = (qx, qy, qz) => {
      const t = ((qx - ax) * (bx - ax) + (qy - ay) * (by - ay) + (qz - az) * (bz - az)) /
        Math.max(1e-18, (bx - ax) * (bx - ax) + (by - ay) * (by - ay) + (bz - az) * (bz - az));
      const cx = ax + (bx - ax) * t, cy = ay + (by - ay) * t, cz = az + (bz - az) * t;
      return Math.hypot(qx - cx, qy - cy, qz - cz);
    };
    // deviation of quarter points from the chord, NORMALIZED by span
    // length: raw deviation is scale-variant (a 2.5 mm span with 0.15 mm
    // bow has the same ANGLE as a 0.25 mm span with 0.015 mm bow, but raw
    // dev subdivides the long one 10x deeper for no visual gain). What the
    // eye sees is angle: dev/len <= tol means the chord stays within tol
    // of the curve PER UNIT LENGTH — one budget for all scales. Floor the
    // normalizer at 1 mm so sub-mm spans still split on absolute terms.
    const spanLen = Math.hypot(bx - ax, by - ay, bz - az);
    const norm = Math.max(1.0, spanLen);
    const d = Math.max(dev(q0x, q0y, q0z), dev(q1x, q1y, q1z), dev(evalPoly(px, um), evalPoly(py, um), evalPoly(pz, um))) / norm;
    if (d > tol && (u1 - u0) > 1 / 256) stack.push([u0, um], [um, u1]);
    else spans.push([u0, u1]);
  }
  spans.sort((a, b) => a[0] - b[0]);
  return spans;
}

// Sample one extrusion move to a centerline polyline.
// move: {x1,y1,z1,x2,y2,z2, cx?,cy?,cz? (6 quintic coeffs each, optional),
//        arc?: {cx,cy,r,a0,a1} (optional circular arc)}.
// Lines (no coeffs/arc): exactly [p0, p1] — never subdivided, never faceted
// by the sampler; arcs/Beziers subdivide to tol.
function sampleMoveToPolyline(move, tol = 0.008) {
  const p0 = [move.x1, move.y1, move.z1];
  const p1 = [move.x2, move.y2, move.z2];
  if (move.arc) {
    const { cx, cy, r, a0, a1 } = move.arc;
    let sweep = a1 - a0;
    while (sweep <= -Math.PI) sweep += 2 * Math.PI;
    while (sweep > Math.PI) sweep -= 2 * Math.PI;
    // sagitta s = r(1-cos(dA/2)) <= tol  =>  dA <= 2*acos(1-tol/r)
    const dA = 2 * Math.acos(Math.max(-1, Math.min(1, 1 - Math.min(tol, r * 0.99) / r)));
    const n = Math.max(1, Math.ceil(Math.abs(sweep) / Math.max(dA, 1e-6)));
    const pts = [];
    for (let i = 0; i <= n; i++) {
      const a = a0 + (sweep * i) / n;
      pts.push([cx + r * Math.cos(a), cy + r * Math.sin(a), move.z1 + ((move.z2 - move.z1) * i) / n]);
    }
    return pts;
  }
  if (move.cx && move.cy && move.cz) {
    // Pre-sliced curve carry (viewer getLayerMoves 8-way split): the move is
    // one chord slice [su1,su2] of the parent packet's quintic, already
    // short (1/8 packet). Emit EXACTLY its two curve endpoints — never
    // re-subdivide: re-running adaptiveSpans per slice turned every packet
    // into 8x16 stations (34.5M tris on benchy, phone-GPU death) while the
    // ribbon renders these same 8 chords. The tube's win over the ribbon
    // is the JOINERY (mitered interior joints + sealed caps + welded
    // shared rings), not station density; extra stations only cost fill
    // rate. Endpoints are evalPoly-exact so sibling joints stay
    // bit-identical (no seam cracks) and the run-concat dedupe holds.
    const su1 = (move.su1 !== undefined) ? move.su1 : 0;
    const su2 = (move.su2 !== undefined) ? move.su2 : 1;
    // Partial-slice shortcut ONLY for strict subranges (su1 > 0 or
    // su2 < 1): a pre-sliced chord of an 8-way ribbon split. Full-range
    // moves (su 0..1 — tube-native whole packets — or no su at all) fall
    // through to adaptive subdivision below. Checking defined-ness alone
    // misfires on tube-native moves (su1=0 IS defined) and collapses every
    // curve to 2 points — the faceting the census caught (avg 2.00).
    if (su1 > 0 || su2 < 1) {
      return [
        [evalPoly(move.cx, su1), evalPoly(move.cy, su1), evalPoly(move.cz, su1)],
        [evalPoly(move.cx, su2), evalPoly(move.cy, su2), evalPoly(move.cz, su2)],
      ];
    }
    const spans = adaptiveSpans(move.cx, move.cy, move.cz, tol);
    const pts = [];
    for (const [a, b] of spans) {
      const u0 = su1 + (su2 - su1) * a, u1 = su1 + (su2 - su1) * b;
      if (pts.length === 0) pts.push([evalPoly(move.cx, u0), evalPoly(move.cy, u0), evalPoly(move.cz, u0)]);
      pts.push([evalPoly(move.cx, u1), evalPoly(move.cy, u1), evalPoly(move.cz, u1)]);
    }
    return pts;
  }
  return [p0, p1];
}

// ---- swept-tube builder ---------------------------------------------------

// Rounded-rectangle (squished bead) cross-section profile in the ring plane:
// half-width w, bottom half-width wb (< w: walls tilt inward going down),
// height h. N points around: top edge, outer/inner walls, bottom edge.
// Returns {ring: [[nx,ny,nz, ox,oy,oz]...]} — normal + offset from center,
// counterclockwise seen from +tangent. Analytic normals: flat faces get
// exact face normals, corners get the angle-bisector normal (smooth round).
function beadProfile(w, wb, h, cornerSegs = 2) {
  const pts = [];
  const hw = w, hb = wb, hh = h;
  // Walk the rounded rect: start top-outer, go clockwise (seen from +t):
  // top edge -> outer-top corner arc -> outer wall -> outer-bottom corner
  // arc -> bottom edge -> inner-bottom corner -> inner wall -> inner-top
  // corner arc -> close. Corner arcs give the round bead shoulders.
  const corners = [
    { c: [hw, 0], r: Math.min(hw - hb, hh * 0.5), a0: 0, a1: Math.PI / 2 },           // outer-top
    { c: [hb, -hh], r: Math.min(hw - hb, hh * 0.5), a0: -Math.PI / 2, a1: 0 },        // outer-bottom
    { c: [-hb, -hh], r: Math.min(hw - hb, hh * 0.5), a0: Math.PI, a1: Math.PI * 1.5 }, // inner-bottom
    { c: [-hw, 0], r: Math.min(hw - hb, hh * 0.5), a0: Math.PI / 2, a1: Math.PI },    // inner-top
  ];
  // Snap near-axis normals to exact (removes float dust from cos/sin at
  // multiples of pi/2; shading-identical, keeps exact-normal pins honest).
  const snapN = (n) => {
    let [x, y, z] = n;
    if (Math.abs(x) < 1e-12) x = 0;
    if (Math.abs(y) < 1e-12) y = 0;
    if (Math.abs(z) < 1e-12) z = 0;
    if (Math.abs(Math.abs(x) - 1) < 1e-12) x = Math.sign(x);
    if (Math.abs(Math.abs(y) - 1) < 1e-12) y = Math.sign(y);
    if (Math.abs(Math.abs(z) - 1) < 1e-12) z = Math.sign(z);
    return [x, y, z];
  };
  // top edge (outer -> inner) at z=0
  pts.push({ n: [0, 0, 1], o: [hw, 0, 0] });
  pts.push({ n: [0, 0, 1], o: [-hw, 0, 0] });
  // left (inner) wall is flat between corner arcs; walls are emitted as
  // quads between consecutive ring points, so just push the corner arc
  // samples + edge endpoints with exact normals.
  for (const cn of corners) {
    // cornerSegs=0 collapses the arc to its mid-angle chamfer point (exact
    // single-point chamfer — never a divide-by-zero duplicate pair).
    const steps = Math.max(1, cornerSegs);
    for (let i = 0; i <= steps; i++) {
      const a = (cornerSegs > 0) ? cn.a0 + ((cn.a1 - cn.a0) * i) / cornerSegs : (cn.a0 + cn.a1) / 2;
      const n = snapN([Math.cos(a), 0, Math.sin(a)]);
      pts.push({ n, o: [cn.c[0] + cn.r * Math.cos(a), 0, cn.c[1] + cn.r * Math.sin(a)] });
    }
  }
  // bottom edge (inner -> outer) at z=-h
  pts.push({ n: [0, 0, -1], o: [-hb, 0, -hh] });
  pts.push({ n: [0, 0, -1], o: [hb, 0, -hh] });
  return pts;
}

// Parallel-transport frame along a polyline: tangent T, normal N, binormal B.
// No twist pops (rotation-minimizing): each ring's N is the previous N with
// the tangential component removed, renormalized.
function transportFrames(pts) {
  const n = pts.length;
  const T = [], N = [], B = [];
  for (let i = 0; i < n; i++) {
    const a = pts[Math.max(0, i - 1)], b = pts[Math.min(n - 1, i + 1)];
    let tx = b[0] - a[0], ty = b[1] - a[1], tz = b[2] - a[2];
    const tl = Math.hypot(tx, ty, tz) || 1;
    T.push([tx / tl, ty / tl, tz / tl]);
  }
  // seed normal: any vector perpendicular to T[0]
  let nx = 0, ny = 0, nz = 1;
  {
    const [tx, ty, tz] = T[0];
    if (Math.abs(tz) > 0.9) { nx = 1; ny = 0; nz = 0; }
    else { nx = -ty; ny = tx; nz = 0; }
    const l = Math.hypot(nx, ny, nz) || 1;
    nx /= l; ny /= l; nz /= l;
  }
  for (let i = 0; i < n; i++) {
    const [tx, ty, tz] = T[i];
    // remove tangential component, renormalize (rotation minimizing)
    const d = nx * tx + ny * ty + nz * tz;
    nx -= d * tx; ny -= d * ty; nz -= d * tz;
    let l = Math.hypot(nx, ny, nz);
    if (l < 1e-9) { nx = -ty; ny = tx; nz = 0; l = Math.hypot(nx, ny, nz) || 1; }
    nx /= l; ny /= l; nz /= l;
    N.push([nx, ny, nz]);
    B.push([ty * nz - tz * ny, tz * nx - tx * nz, tx * ny - ty * nx]);
  }
  return { T, N, B };
}

// Sweep the bead profile along a polyline with mitered joints.
// Returns {positions, normals, colors, indices} — indexed, watertight:
// consecutive rings share verts (same tuple => same index), end caps are
// triangle fans over each open end, degenerate (zero-length) inputs emit
// nothing. Miter: each interior ring is repositioned to the intersection of
// the adjacent edge lines (exact joint, no overlap, no gap); the miter is
// clamped to 2.5x half-width (same MITER_MAX discipline), beyond which the
// joint falls back to a butt joint + the caller covers the wedge.
function sweepTube(pts, opt) {
  const { w2, wBot2, hEff, color, miterMax = 2.5, cornerSegs = 2, stationColors = null, caps = true, ringDetail = 0 } = opt;
  // ringDetail: 0 = full rounded-rect ring (S=16, hero close-ups), 1 =
  // chamfered ring (S=8: corner arcs collapse to single chamfer points,
  // flats stay exact), 2 = diamond ring (S=6: outer/inner/top/bottom
  // extremes only). Lower detail halves GPU fill + build cost per step;
  // the caller picks per zoom (close = 0, room view = 1+). Silhouette and
  // caps stay sealed at every level (same stations, same stitch).
  const positions = [], normals = [], colors = [], indices = [];
  const vmap = new Map();
  const q = (v) => Math.round(v * 1e6) / 1e6;
  // Per-vertex color: stationColors[i] (a [r,g,b] triple per input point)
  // overrides the uniform color when present, so one swept run can carry
  // per-move role colors with hard (unblended) transitions at move joints.
  const colAt = (i) => (stationColors && stationColors[i]) ? stationColors[i] : color;
  const eV = (x, y, z, nx, ny, nz, si) => {
    const c = colAt(si);
    const k = q(x) + ',' + q(y) + ',' + q(z) + '|' + q(nx) + ',' + q(ny) + ',' + q(nz) + '|' + c[0] + ',' + c[1] + ',' + c[2];
    let id = vmap.get(k);
    if (id === undefined) {
      id = positions.length / 3;
      vmap.set(k, id);
      positions.push(x, y, z); normals.push(nx, ny, nz); colors.push(c[0], c[1], c[2]);
    }
    return id;
  };
  // clean the polyline: drop zero-length steps (degenerate joints emit NaN).
  // The micro-segment merger is INTENTIONALLY absent: joining across a
  // sub-minSeg joint moves a ring off its input station, and the caller's
  // per-move attribution (segment t -> owner[t+1]) assumes ring i sits at
  // station i. A merger that rewrites ring positions without rewriting the
  // caller's owner[] shifts every downstream segment onto the wrong move
  // (tip lagged the nozzle millimeters — caught by
  // tube_correspondence_probe.js on benchy L1/L2). Sub-minSeg zigzag is
  // sub-visual; miters on such joints are clamped/fallback anyway.
  const clean = [pts[0]];
  for (let i = 1; i < pts.length; i++) {
    const p = pts[i], l = clean[clean.length - 1];
    if (Math.hypot(p[0] - l[0], p[1] - l[1], p[2] - l[2]) > 1e-9) clean.push(p);
  }
  const merged = clean;
  if (merged.length < 2) return { positions, normals, colors, indices };
  const { T, N, B } = transportFrames(merged);
  // Detail-selected profile: level 1 collapses the ring to its 8 convex
  // extremes (top-outer/inner, outer-top/bottom chamfers, bottom-outer/
  // inner, inner-top/bottom chamfers — S=8, no duplicate points); level 2
  // keeps cardinal extremes only (S=6). Same station layout and stitch —
  // only ring density changes.
  const prof = (() => {
    if (ringDetail >= 2) return [
      { n: [0, 0, 1], o: [w2, 0, 0] }, { n: [0, 0, 1], o: [-w2, 0, 0] },
      { n: [-1, 0, 0], o: [-w2, 0, -hEff * 0.5] }, { n: [0, 0, -1], o: [-wBot2, 0, -hEff] },
      { n: [0, 0, -1], o: [wBot2, 0, -hEff] }, { n: [1, 0, 0], o: [w2, 0, -hEff * 0.5] }];
    if (ringDetail >= 1) {
      const hw = w2, hb = wBot2, hh = hEff;
      const cr = Math.min(hw - hb, hh * 0.5); // same corner radius as full ring
      const co = cr * Math.SQRT1_2; // 45deg chamfer point on each corner arc
      return [
        { n: [0, 0, 1], o: [hw, 0, 0] }, { n: [0, 0, 1], o: [-hw, 0, 0] },
        { n: [co, 0, co], o: [hw - cr + co, 0, -cr + co] },
        { n: [co, 0, -co], o: [hb + co, 0, -hh + cr - co] },
        { n: [0, 0, -1], o: [-hb, 0, -hh] }, { n: [0, 0, -1], o: [hb, 0, -hh] },
        { n: [-co, 0, -co], o: [-(hb + co), 0, -hh + cr - co] },
        { n: [-co, 0, co], o: [-(hw - cr + co), 0, -cr + co] }];
    }
    return beadProfile(w2, wBot2, hEff, cornerSegs);
  })();
  const S = prof.length;
  // ring centers: mitered where the turn is sharp enough to matter.
  // Miter in the turn plane (horizontal for flat layers): intersect the two
  // edge centerlines; clamp the miter length; butt joint fallback otherwise.
  const centers = merged.map((p) => p.slice());
  const mitered = new Array(merged.length).fill(false);
  for (let i = 1; i < merged.length - 1; i++) {
    const d0x = merged[i][0] - merged[i - 1][0], d0y = merged[i][1] - merged[i - 1][1];
    const d1x = merged[i + 1][0] - merged[i][0], d1y = merged[i + 1][1] - merged[i][1];
    const l0 = Math.hypot(d0x, d0y), l1 = Math.hypot(d1x, d1y);
    if (l0 < 1e-9 || l1 < 1e-9) continue;
    const ux0 = d0x / l0, uy0 = d0y / l0, ux1 = d1x / l1, uy1 = d1y / l1;
    const cosT = ux0 * ux1 + uy0 * uy1;
    if (cosT > 0.996 || cosT < 0.0) continue; // gentle: raw shared ring; hairpin: butt (caller fans the wedge)
    const cosHalf = Math.sqrt((1 + cosT) / 2);
    const mLen = 1 / Math.max(0.2, cosHalf);
    if (mLen > miterMax) continue;
    // miter offset along the bisector, in units of half-width
    const bx = ux0 + ux1, by = uy0 + uy1;
    const bl = Math.hypot(bx, by) || 1;
    const off = (w2 * Math.tan(Math.acos(Math.max(-1, Math.min(1, cosT))) / 2)) / bl * bl; // |offset| = w*tan(t/2)
    void off;
    // exact joint: intersect the two centerlines offset by the miter normal.
    // miter direction (unit bisector), offset distance w*miterLen along it
    // from the joint, measured in the ring plane.
    const mx = bx / bl, my = by / bl;
    // distance from joint to miter point along bisector: w2 * tan(t/2) / sin(t/2)... use closed form:
    // miter point = C + bisector * (w2 / cosHalf) projected: correct offset is w2*tan(t/2)/sin? Use line intersection instead (exact):
    const nx0 = -uy0, ny0 = ux0; // left normal of d0
    void nx0; void ny0;
    // Solve C + s*bis = intersection of (C - w*n0 + t*d0) and (C - w*n1 + u*d1)
    // for the inner side; outer side mirrors. Do both via 2x2 solve.
    const n1x = -uy1, n1y = ux1;
    const n0x = -uy0, n0y = ux0;
    const D = d0x * -d1y - d0y * -d1x; // det([d0, -d1]) = cross(d1, d0)
    if (Math.abs(D) < 1e-12) continue;
    // inner edge lines: P0i = C - w2*n0, dir d0; P1i = C - w2*n1, dir d1
    const ex = (w2 * n1x - w2 * n0x), ey = (w2 * n1y - w2 * n0y); // P1i - P0i
    const s = (ex * -d1y - ey * -d1x) / D;
    const mInx = merged[i][0] - w2 * n0x + s * d0x;
    const mIny = merged[i][1] - w2 * n0y + s * d0y;
    const eox = (-w2 * n1x) - (-w2 * n0x), eoy = (-w2 * n1y) - (-w2 * n0y);
    const so = (eox * -d1y - eoy * -d1x) / D;
    const mOutx = merged[i][0] + w2 * n0x + so * d0x;
    const mOuty = merged[i][1] + w2 * n0y + so * d0y;
    // sanity: miter points must sit near the joint (guard solver blowup)
    if (Math.hypot(mInx - merged[i][0], mIny - merged[i][1]) > w2 * miterMax * 1.5) continue;
    if (Math.hypot(mOutx - merged[i][0], mOuty - merged[i][1]) > w2 * miterMax * 1.5) continue;
    centers[i] = [ (mInx + mOutx) / 2, (mIny + mOuty) / 2, merged[i][2] ];
    centers[i]._in = [mInx, mIny];
    centers[i]._out = [mOutx, mOuty];
    mitered[i] = true;
  }
  // emit rings
  // RING LAYOUT (attribution contract — read before touching): ring i is
  // centered at merged[i] (mitered only when the miter solver wins; the
  // default is the raw input point, so segment i in the index buffer spans
  // stations i -> i+1 and the caller attributes it to owner[i+1]). Turning
  // this into a butt-joint (rings at edge midpoints) shifts every segment
  // by half a station and breaks scrub correspondence (tip lags nozzle a
  // full move on long skin — caught by tube_correspondence_probe.js).
  const ringIds = [];
  for (let i = 0; i < merged.length; i++) {
    const ids = [];
    const [Tx, Ty, Tz] = T[i], [Nx, Ny, Nz] = N[i], [Bx, By, Bz] = B[i];
    const [Cx, Cy, Cz] = centers[i];
    const inX = centers[i]._in ? centers[i]._in[0] : null;
    for (const pr of prof) {
      // ring-plane coords: profile o[0] along N, o[1] unused (planar bead),
      // o[2] along world -Z blended with frame (flat layers: exact).
      // For a mitered ring, interpolate inner/outer corners toward the
      // miter points instead of the raw ring.
      let ox = pr.o[0], oz = pr.o[2];
      let px, py, pz;
      if (mitered[i]) {
        const t = pr.o[0] >= 0 ? 1 : -1; // outer (+) vs inner (-) side
        const mx = t > 0 ? centers[i]._out[0] : centers[i]._in[0];
        const my = t > 0 ? centers[i]._out[1] : centers[i]._in[1];
        // lerp ring point from center toward the miter corner by |o[0]|/w2
        const f = Math.min(1, Math.abs(ox) / Math.max(1e-9, w2));
        px = Cx + (mx - Cx) * f; py = Cy + (my - Cy) * f; pz = Cz + oz;
      } else {
        px = Cx + Nx * ox; py = Cy + Ny * ox; pz = Cz + oz;
      }
      // analytic normal: profile normal rotated into the frame.
      // TOP/BOTTOM EXACTNESS (flicker fix): the flat top (n=[0,0,1]) and
      // bottom (n=[0,0,-1]) faces must emit the EXACT world axis, not the
      // frame-blended value. On near-flat transport frames the blend is
      // identical, but at sharp joints B-leak tilts top normals a few
      // degrees — coplanar gapless scanlines then shade differently per
      // segment and shimmer. Exact axis here; blended sides unchanged.
      let gx, gy, gz;
      if (pr.n[2] === 1 || pr.n[2] === -1) { gx = 0; gy = 0; gz = pr.n[2]; }
      else { gx = Nx * pr.n[0]; gy = Ny * pr.n[0]; gz = pr.n[2]; }
      const gl = Math.hypot(gx, gy, gz) || 1;
      ids.push(eV(px, py, pz, gx / gl, gy / gl, gz / gl, i));
      void Bx; void By; void Bz; void Tz; void inX;
    }
    ringIds.push(ids);
  }
  // stitch consecutive rings into quads
  for (let i = 0; i < ringIds.length - 1; i++) {
    const A = ringIds[i], Bp = ringIds[i + 1];
    for (let s = 0; s < S; s++) {
      const s2 = (s + 1) % S;
      indices.push(A[s], Bp[s], Bp[s2], A[s], Bp[s2], A[s2]);
    }
  }
  // sealed end caps: triangle fans over each open end (center + rim).
  // Skipped when caps:false — the caller closes the loop itself (coincident
  // welded rings seal it with no double-cap z-fight).
  if (caps) {
  for (const [ri, flip] of [[0, true], [ringIds.length - 1, false]]) {
    const R = ringIds[ri];
    // cap center: ring centroid, normal = -/+ tangent
    let cx = 0, cy = 0, cz = 0;
    for (const id of R) { cx += positions[3 * id]; cy += positions[3 * id + 1]; cz += positions[3 * id + 2]; }
    cx /= R.length; cy /= R.length; cz /= R.length;
    const [Tx, Ty, Tz] = T[ri === 0 ? 0 : T.length - 1];
    const sgn = flip ? -1 : 1;
    const hub = eV(cx, cy, cz, sgn * Tx, sgn * Ty, sgn * Tz, ri === 0 ? 0 : merged.length - 1);
    for (let s = 0; s < S; s++) {
      const s2 = (s + 1) % S;
      if (!flip) indices.push(hub, R[s], R[s2]);
      else indices.push(hub, R[s2], R[s]);
    }
  }
  }
  return { positions, normals, colors, indices, ringSize: S };
}

// Watertight audit: every directed edge must have exactly one reverse twin
// (closed 2-manifold). Returns {boundary, nonManifold, euler}.
// Vertex keys quantize at 1um (matching the eV weld quantum): verts welded
// by the builder compare equal here; anything coarser would false-positive,
// anything finer would miss real welds.
function auditTube(geom) {
  const { positions, indices } = geom;
  // 1µm quantum: the sweep welds sub-micron float dust (Horner/miter last-
  // bit noise) into shared verts by full-float key; positions that differ
  // only below the quantum are the SAME vertex for manifold purposes.
  // toFixed(3) (1 mm!) fused genuinely distinct hairpin walls and reported
  // false non-manifolds. Quantum matches the sweep's weld discipline.
  const key = (i) => Math.round(positions[3 * i] * 1e6) + ',' + Math.round(positions[3 * i + 1] * 1e6) + ',' + Math.round(positions[3 * i + 2] * 1e6);
  const counts = new Map();
  for (let t = 0; t < indices.length; t += 3) {
    const vs = [key(indices[t]), key(indices[t + 1]), key(indices[t + 2])];
    for (const [a, b] of [[vs[0], vs[1]], [vs[1], vs[2]], [vs[2], vs[0]]]) {
      const k = a < b ? a + '|' + b : b + '|' + a;
      counts.set(k, (counts.get(k) || 0) + 1);
    }
  }
  let boundary = 0, nonManifold = 0;
  for (const c of counts.values()) { if (c === 1) boundary++; else if (c !== 2) nonManifold++; }
  const V = positions.length / 3, F = indices.length / 3;
  return { boundary, nonManifold, euler: V - counts.size + F };
}

if (typeof module !== 'undefined' && module.exports) {
  module.exports = { evalPoly, adaptiveSpans, sampleMoveToPolyline, beadProfile, transportFrames, sweepTube, auditTube };
}
// Browser classic-script surface (no modules/importmap needed): the harness
// loads this file with a plain <script> tag (the phone-proven path — bare
// `import 'three'` specifiers via importmap never executed on mobile).
if (typeof window !== 'undefined') {
  window.TubeShader = { evalPoly, adaptiveSpans, sampleMoveToPolyline,
    beadProfile, transportFrames, sweepTube, auditTube };
}
