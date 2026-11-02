#!/usr/bin/env node
/**
 * Unit tests for the bead physics + GPU geometry modules.
 *
 * These assert the physical direction of every effect (not exact constants):
 * faster moves lay thinner beads, slow moves squish wider, corners bulge,
 * over-speed under-extrudes, ooze decays with travel distance, and adjacent
 * instances share a watertight junction.
 *
 * Run: node viewer/tests/bead_physics_test.js
 */
'use strict';

const path = require('path');
const BP = require(path.join(__dirname, '..', 'bead_physics.js'));
const BM = require(path.join(__dirname, '..', 'bead_material.js'));

const MACHINE = BP.resolveMachine();

let failures = 0;
function check(cond, label, detail) {
  if (cond) {
    console.log('  ok   ' + label);
  } else {
    failures++;
    console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : ''));
  }
}
function near(a, b, eps) { return Math.abs(a - b) <= eps; }

function seg(x1, y1, x2, y2, opts) {
  const len = Math.hypot(x2 - x1, y2 - y1);
  const m = {
    x1: x1, y1: y1, z1: 0.2,
    x2: x2, y2: y2, z2: 0.2,
    f: 3000,
    isExtrude: true,
    role: 'outerWall',
    nominalWidthMm: 0.42,
    nominalHeightMm: 0.20,
    durationS: len / 50,
    nozzleTemp: 215,
    partFanPwm: 128
  };
  return Object.assign(m, opts || {});
}

function bufferSet(n) {
  return {
    p0: new Float32Array(n * 3),
    p1: new Float32Array(n * 3),
    nrm: new Float32Array(n * 4),
    wid: new Float32Array(n * 4),
    hgt: new Float32Array(n * 2),
    bulge: new Float32Array(n * 2),
    smear: new Float32Array(n * 2),
    instOf: new Int32Array(n),
    offsets: new Int32Array(n),
    moveOf: new Int32Array(n)
  };
}

function run(moves, opts) {
  const out = bufferSet(moves.length);
  const res = BP.computeLayer(moves, MACHINE, Object.assign({
    physics: true, squish: true, ringing: true
  }, opts || {}), out);
  return { out, res };
}

function straightRun(count, speed) {
  const moves = [];
  for (let i = 0; i < count; i++) {
    const len = 0.4;
    moves.push(seg(i * len, 0, (i + 1) * len, 0, {
      durationS: len / speed,
      f: speed * 60
    }));
  }
  return moves;
}

console.log('bead physics');
{
  // --- nominal dimensions are reproduced exactly with all effects off
  const { out, res } = run(straightRun(8, 50), { physics: false, squish: false, ringing: false });
  check(res.count === 8, '8 visible extrusion instances', res.count);
  const w = out.wid[2 * 4];           // start half-width of instance 2
  const h = out.hgt[2 * 2];
  check(near(w, 0.21, 1e-4), 'nominal half-width = 0.21 mm', w.toFixed(5));
  check(near(h, 0.20, 1e-4), 'nominal height = 0.20 mm', h.toFixed(5));
  check(out.bulge[2 * 2] === 1 && out.smear[2 * 2] === 0, 'no blobs/ringing when physics is off');
}

{
  // --- squish: slow moves spread wider and flatter (area preserved)
  const slow = run(straightRun(4, 15), { physics: false, squish: true, ringing: false });
  const fast = run(straightRun(4, 180), { physics: false, squish: true, ringing: false });
  const ws = slow.out.wid[1 * 4];
  const wf = fast.out.wid[1 * 4];
  const hs = slow.out.hgt[1 * 2];
  const hf = fast.out.hgt[1 * 2];
  check(ws > wf, 'slow bead is wider than fast bead', ws.toFixed(4) + ' vs ' + wf.toFixed(4));
  check(near(hs, 0.20, 1e-4) && near(hf, 0.20, 1e-4),
    'squish widens without thinning the layer (no inter-layer gap)',
    hs.toFixed(4) + ' / ' + hf.toFixed(4));
}

{
  // --- over-speed: the hotend flow limit thins the bead
  const fast = straightRun(4, 500).map(m => Object.assign(m, {
    nominalWidthMm: 0.9, nominalHeightMm: 0.4
  }));
  const { out, res } = run(fast, { physics: true, squish: false, ringing: false });
  const areaNom = 0.9 * 0.4;
  const areaAct = out.wid[1 * 4] * 2 * out.hgt[1 * 2];
  check(res.count === 4, 'fast bead instances emitted');
  check(areaAct < areaNom * 0.35, 'volumetric flow limit under-extrudes',
    areaAct.toFixed(4) + ' vs ' + areaNom.toFixed(4));
}

{
  // --- corner bulge: the junction at a 90-degree turn is fatter than a straight junction
  const straight = run(straightRun(6, 40), { physics: true, squish: false, ringing: false });
  const midStraight = straight.out.wid[3 * 4];  // start junction of instance 3

  const corner = [
    seg(0, 0, 2, 0),
    seg(2, 0, 2, 2),
    seg(2, 2, 0, 2)
  ];
  const cr = run(corner, { physics: true, squish: false, ringing: false });
  // Instance 1 starts at the 90-degree corner.
  const midCorner = cr.out.wid[1 * 4];
  check(cr.res.count === 3, 'corner run emitted');
  check(midCorner > midStraight * 1.05, 'corner junction bulges wider',
    midCorner.toFixed(4) + ' vs ' + midStraight.toFixed(4));
  check(cr.out.bulge[1 * 2] > straight.out.bulge[3 * 2], 'corner pressure bulge > straight',
    cr.out.bulge[1 * 2].toFixed(3) + ' vs ' + straight.out.bulge[3 * 2].toFixed(3));
}

{
  // --- watertight junctions: adjacent instances share position, width, height
  const { out, res } = run(straightRun(6, 40), { physics: true, squish: true, ringing: true });
  let maxPos = 0, maxW = 0, maxH = 0, maxB = 0;
  for (let i = 0; i + 1 < res.count; i++) {
    for (let a = 0; a < 3; a++) {
      maxPos = Math.max(maxPos, Math.abs(out.p1[i * 3 + a] - out.p0[(i + 1) * 3 + a]));
    }
    maxW = Math.max(maxW,
      Math.abs(out.wid[i * 4 + 2] - out.wid[(i + 1) * 4 + 0]),
      Math.abs(out.wid[i * 4 + 3] - out.wid[(i + 1) * 4 + 1]));
    maxH = Math.max(maxH, Math.abs(out.hgt[i * 2 + 1] - out.hgt[(i + 1) * 2 + 0]));
    maxB = Math.max(maxB, Math.abs(out.bulge[i * 2 + 1] - out.bulge[(i + 1) * 2 + 0]));
  }
  check(maxPos < 1e-6, 'shared junction positions match', maxPos);
  check(maxW < 1e-6, 'shared junction half-widths match', maxW);
  check(maxH < 1e-6, 'shared junction heights match', maxH);
  check(maxB < 1e-6, 'shared junction bulges match', maxB);
}

{
  // --- seam: the first junction of a run has a pressure blob
  const { out } = run(straightRun(8, 40), { physics: true, squish: false, ringing: false });
  check(out.bulge[0] > out.bulge[7 * 2], 'run start blob > mid-run bulge',
    out.bulge[0].toFixed(3) + ' vs ' + out.bulge[14].toFixed(3));
}

{
  // --- ringing is bounded, oscillates, and decays
  const amp = BP.ringingAmplitude(1.0, 80, MACHINE);
  check(amp > 0 && amp < 0.06, 'ringing amplitude is physical (mm)', amp.toFixed(4));
  check(BP.ringingAmplitude(0.05, 80, MACHINE) < amp, 'small turns ring less');

  const moves = straightRun(24, 80);
  const { out, res } = run(moves, { physics: true, squish: false, ringing: true });
  let any = false, maxAbs = 0;
  for (let i = 0; i < res.count; i++) {
    const s = out.smear[i * 2];
    if (Math.abs(s) > 1e-5) any = true;
    maxAbs = Math.max(maxAbs, Math.abs(s), Math.abs(out.smear[i * 2 + 1]));
  }
  check(!any, 'straight runs do not ring (no corners)');
  check(maxAbs < 0.06, 'ringing stays below 0.06 mm', maxAbs.toFixed(5));
}

{
  // --- ooze model
  const short = BP.travelOoze({ nozzleTemp: 215 }, 2, MACHINE);
  const long = BP.travelOoze({ nozzleTemp: 215 }, 20, MACHINE);
  const cold = BP.travelOoze({ nozzleTemp: 160 }, 2, MACHINE);
  const hot = BP.travelOoze({ nozzleTemp: 230 }, 2, MACHINE);
  check(short > long, 'ooze decays with travel distance', short.toFixed(3) + ' vs ' + long.toFixed(3));
  check(cold === 0, 'no ooze below the onset temperature');
  check(hot >= short, 'hotter nozzle oozes at least as much');
}

{
  // --- output sanity + instance map
  const moves = straightRun(12, 60);
  moves[4].role = 'travel';
  moves[4].isExtrude = false;
  moves[4].nominalWidthMm = 0;
  const { out, res } = run(moves, {});
  let ok = true;
  for (let i = 0; i < res.count * 3; i++) {
    if (!Number.isFinite(out.p0[i]) || !Number.isFinite(out.p1[i])) ok = false;
  }
  for (let i = 0; i < res.count * 4; i++) {
    if (!Number.isFinite(out.wid[i]) || !Number.isFinite(out.nrm[i])) ok = false;
  }
  check(ok, 'no NaN/Inf in instance buffers');
  check(res.instOf[4] === -1, 'hidden travel has no instance');
  let monotonic = true;
  for (let i = 1; i < moves.length; i++) {
    if (res.offsets[i] < res.offsets[i - 1]) monotonic = false;
  }
  check(monotonic, 'progressive offsets are monotonic');
  check(res.count === 11, 'travel removed from instance count', res.count);
}

console.log('\nbead geometry');
{
  check(BM.PROFILE_POINTS === 11, '11-point rounded profile');
  check(BM.TRIANGLES === 20, '20 triangles per bead instance');
  check(BM.BYTES_PER_INSTANCE === 87, 'instance payload is 87 bytes', BM.BYTES_PER_INSTANCE);

  const profileNormals = BM.PROFILE.map((p, i) => BM.PROFILE[i]);
  check(profileNormals.length === 11, 'profile table present');
}

if (failures) {
  console.error('\n' + failures + ' bead physics check(s) FAILED');
  process.exitCode = 1;
} else {
  console.log('\nAll bead physics checks PASSED');
}
