#!/usr/bin/env node
/**
 * Black-box geometry tests for the instanced bead template.
 *
 * Expected output: every extrusion chord renders as a closed tube swept
 * between two profile rings — full width, no gaps, no missing backfaces.
 * These tests pin the template invariants that guarantee it, directly from
 * the module that ships to the browser (no mocks of the math itself).
 *
 * Run: node viewer/tests/bead_geometry_test.js
 */
'use strict';

const path = require('path');
const BM = require(path.join(__dirname, '..', 'bead_material.js'));

let passes = 0, failures = 0;
function check(cond, label, detail) {
  if (cond) { passes++; console.log('  ok   ' + label); }
  else { failures++; console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : '')); }
}
function near(a, b, eps) { return Math.abs(a - b) <= eps; }

// --- Profile definitions: closed, symmetric, v in [0,1], u in [-1,1] ---
check(BM.PROFILE_COUNT === 7, 'seven profiles', BM.PROFILE_COUNT);
check(BM.PROFILE_DEFS.length === 7, 'seven profile defs');
for (let p = 0; p < BM.PROFILE_COUNT; p++) {
  const pts = BM.PROFILE_DEFS[p];
  const n = pts.length;
  check(n >= 9 && n <= 11, `profile ${p} has 9-11 points`, n);
  // bottom edge closed: first/last points sit on the bed plane at u=∓1
  check(near(pts[0][1], 0, 1e-9) && near(pts[n - 1][1], 0, 1e-9),
    `profile ${p} bottom edge closed on v=0`);
  check(near(pts[0][0], -1, 1e-9) && near(pts[n - 1][0], 1, 1e-9),
    `profile ${p} spans u=-1..1`);
  // symmetry: mirror points share v, negate u
  let sym = true;
  for (let k = 0; k < n; k++) {
    const m = pts[n - 1 - k];
    if (!near(pts[k][0], -m[0], 1e-9) || !near(pts[k][1], m[1], 1e-9)) { sym = false; break; }
  }
  check(sym, `profile ${p} symmetric about u=0`);
  // v stays in bed..nozzle range
  let range = true;
  for (const [u, v] of pts) {
    if (!(u >= -1 - 1e-9 && u <= 1 + 1e-9 && v >= -1e-9 && v <= 1 + 1e-9)) { range = false; break; }
  }
  check(range, `profile ${p} lives in u=[-1,1] v=[0,1]`);
  // apex exists (top center at max v)
  let vmax = -1;
  for (const [, v] of pts) vmax = Math.max(vmax, v);
  check(vmax > 0.4 && vmax <= 1.0, `profile ${p} has a real crown`, vmax.toFixed(3));
}

// --- Template buffers: exact strip topology, valid indices, unit normals ---
for (let p = 0; p < BM.PROFILE_COUNT; p++) {
  const d = BM.PROFILE_DATA[p];
  const n = BM.PROFILE_DEFS[p].length;
  check(d.position.length === n * 2 * 3, `profile ${p} position floats`, d.position.length);
  check(d.pn.length === n * 2 * 2, `profile ${p} normal floats`, d.pn.length);
  check(d.index.length === (n - 1) * 2 * 3, `profile ${p} index count`, d.index.length);
  // ring stations: station 0 has y=0, station 1 has y=1; x=u, z=v
  let stations = true;
  for (let st = 0; st < 2; st++) {
    for (let k = 0; k < n; k++) {
      const vi = st * n + k;
      // Float32 storage: compare with tolerance, not bit equality.
      if (!near(d.position[vi * 3], BM.PROFILE_DEFS[p][k][0], 1e-6) ||
          d.position[vi * 3 + 1] !== st ||
          !near(d.position[vi * 3 + 2], BM.PROFILE_DEFS[p][k][1], 1e-6)) { stations = false; break; }
    }
    if (!stations) break;
  }
  check(stations, `profile ${p} rings carry (u, station, v)`);
  // strip winding: quad k -> tris (a,b,c),(a,c,d) with a=k,b=k+1,c=n+k+1,d=n+k
  let winding = true;
  for (let k = 0; k < n - 1; k++) {
    const a = k, b = k + 1, c = n + k + 1, dd = n + k;
    const o = k * 6;
    if (!(d.index[o] === a && d.index[o + 1] === b && d.index[o + 2] === c &&
          d.index[o + 3] === a && d.index[o + 4] === c && d.index[o + 5] === dd)) {
      winding = false; break;
    }
  }
  check(winding, `profile ${p} strip winding is a consistent quad strip`);
  // indices in range, normals unit length and finite
  let idxOk = true, nrmOk = true;
  for (const ix of d.index) { if (!(ix >= 0 && ix < n * 2)) { idxOk = false; break; } }
  for (let i = 0; i < d.pn.length; i += 2) {
    const nx = d.pn[i], ny = d.pn[i + 1];
    if (!Number.isFinite(nx) || !Number.isFinite(ny) ||
        !near(Math.hypot(nx, ny), 1, 1e-6)) { nrmOk = false; break; }
  }
  check(idxOk, `profile ${p} indices in range`);
  check(nrmOk, `profile ${p} template normals are unit length`);
}

// --- createGeometry: instance layout matches bead_physics output ---
{
  // Minimal THREE stub: only what createGeometry touches.
  function BufAttr(arr, size) { this.array = arr; this.itemSize = size; }
  const T = {
    BufferAttribute: BufAttr,
    InstancedBufferAttribute: function (arr, size) { this.array = arr; this.itemSize = size; },
    InstancedBufferGeometry: function () {
      this.attrs = {};
      this.setAttribute = (k, v) => { this.attrs[k] = v; };
      this.getAttribute = (k) => this.attrs[k];
      this.setIndex = (v) => { this.index = v; };
      this.getIndex = () => this.index;
    },
    DynamicDrawUsage: 1
  };
  T.InstancedBufferAttribute.prototype.setUsage = function () { return this; };
  const g = BM.createGeometry(T, 4);
  check(g.attrs.position.itemSize === 3 && g.attrs.pn.itemSize === 2, 'template attrs sized');
  const sizes = { iP0: 3, iP1: 3, iNrm: 4, iWid: 4, iHgt: 2, iBulge: 2, iSmear: 2, iProf: 1 };
  let layout = true;
  for (const [k, s] of Object.entries(sizes)) {
    if (!g.attrs[k] || g.attrs[k].itemSize !== s || g.attrs[k].array.length !== 4 * s) { layout = false; break; }
  }
  check(layout, 'instance attrs sized for capacity (iP0/1:3 iNrm/iWid:4 iHgt/iBulge/iSmear:2 iProf:1)');
  check(g.attrs.color.itemSize === 3 && g.attrs.color.array.length === 12, 'instance color sized');
  check(g.instanceCount === 0, 'fresh geometry draws nothing');
  check(g.userData.capacity === 4, 'capacity recorded');
}

// --- CPU mirror of the shader sweep: full width, real height, no collapse ---
{
  // transformed = bp + n*(u*w*bb + bs); bz = (v-0.5)*h*bb - 0.5*h
  const sweep = (u, v, w, bb, bs, h) => ({
    lateral: u * w * bb + bs,
    zoff: (v - 0.5) * h * bb - 0.5 * h
  });
  const w = 0.21, bb = 1.0, h = 0.2;
  const L = sweep(-1, 0, w, bb, 0, h), R = sweep(1, 0, w, bb, 0, h);
  check(near(R.lateral - L.lateral, 2 * w, 1e-9), 'bead spans full width 2w', (R.lateral - L.lateral).toFixed(4));
  check(near(L.lateral, -w, 1e-9) && near(R.lateral, w, 1e-9), 'width symmetric about centerline');
  const B = sweep(0, 0, w, bb, 0, h), T = sweep(0, 1, w, bb, 0, h);
  check(B.zoff < 0 && T.zoff <= 0, 'bead hangs at/below path plane (sits on layer below)');
  check(near(T.zoff - B.zoff, h * bb, 1e-9), 'bead height is h*bulge', (T.zoff - B.zoff).toFixed(4));
  // degenerate guard: zero width input must still be exactly zero, never NaN
  const Z = sweep(1, 0.5, 0, 1.0, 0, 0.2);
  check(Z.lateral === 0 && Number.isFinite(Z.zoff), 'zero width degrades to a line, not NaN');
}

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
