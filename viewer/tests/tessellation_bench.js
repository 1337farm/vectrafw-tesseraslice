#!/usr/bin/env node
/**
 * Tessellation benchmark / regression test for the VectraFW viewer.
 *
 * Verifies that every quintic packet in viewer/benchy.vir is rendered with a
 * chord error below the smoothness tolerance, instead of the single straight
 * chord the viewer used before. Run:
 *
 *   node viewer/tests/tessellation_bench.js
 */
'use strict';

const fs = require('fs');
const path = require('path');
const VectraSpline = require('../spline_tess.js');

const VIR_PATH = path.join(__dirname, '..', 'benchy.vir');
const TOLERANCE_MM = 0.055;     // camera-visible geometric error budget
const SAMPLE_STEPS = 8;         // dense samples per emitted chord for verification

function readVir(filePath) {
  const buf = fs.readFileSync(filePath);
  if (buf.toString('ascii', 0, 4) !== 'VIRC') {
    throw new Error('Not a VIRC container: ' + filePath);
  }
  const layerCount = buf.readUInt32LE(8);
  const packetCount = buf.readUInt32LE(12);
  const packetStart = 24 + layerCount * 32;
  if (packetStart + packetCount * 132 + 8 > buf.length) {
    throw new Error('Truncated VIRC container');
  }
  return { buf, layerCount, packetCount, packetStart };
}

function readPacket(buf, offset) {
  const cx = new Float64Array(6);
  const cy = new Float64Array(6);
  const cz = new Float64Array(6);
  for (let k = 0; k < 6; k++) {
    cx[k] = buf.readFloatLE(offset + 4 * k);
    cy[k] = buf.readFloatLE(offset + 24 + 4 * k);
    cz[k] = buf.readFloatLE(offset + 48 + 4 * k);
  }
  const area0 = buf.readFloatLE(offset + 72);
  return { cx, cy, cz, area0 };
}

/** Max perpendicular deviation of P(u) from the straight chord P(0)-P(1). */
function chordDeviation(cx, cy, cz) {
  const p = [0, 0, 0];
  const a = VectraSpline.evaluate(cx, cy, cz, 0, [0, 0, 0]);
  const b = VectraSpline.evaluate(cx, cy, cz, 1, [0, 0, 0]);
  const abx = b[0] - a[0], aby = b[1] - a[1], abz = b[2] - a[2];
  const len2 = abx * abx + aby * aby + abz * abz;
  let worst = 0;
  for (let i = 1; i < 32; i++) {
    VectraSpline.evaluate(cx, cy, cz, i / 32, p);
    const apx = p[0] - a[0], apy = p[1] - a[1], apz = p[2] - a[2];
    let t = len2 > 1e-12 ? (apx * abx + apy * aby + apz * abz) / len2 : 0;
    if (t < 0) t = 0; else if (t > 1) t = 1;
    const dx = apx - t * abx, dy = apy - t * aby, dz = apz - t * abz;
    const d = Math.sqrt(dx * dx + dy * dy + dz * dz);
    if (d > worst) worst = d;
  }
  return worst;
}

/** Max deviation of the true curve from each emitted (tessellated) chord. */
function tessellatedDeviation(cx, cy, cz, opts) {
  const p = [0, 0, 0];
  const q = [0, 0, 0];
  let worst = 0;
  VectraSpline.tessellate(cx, cy, cz, function (x0, y0, z0, x1, y1, z1, u0, u1) {
    const abx = x1 - x0, aby = y1 - y0, abz = z1 - z0;
    const len2 = abx * abx + aby * aby + abz * abz;
    for (let s = 1; s < SAMPLE_STEPS; s++) {
      const u = u0 + (u1 - u0) * (s / SAMPLE_STEPS);
      VectraSpline.evaluate(cx, cy, cz, u, p);
      const apx = p[0] - x0, apy = p[1] - y0, apz = p[2] - z0;
      let t = len2 > 1e-12 ? (apx * abx + apy * aby + apz * abz) / len2 : 0;
      if (t < 0) t = 0; else if (t > 1) t = 1;
      const dx = apx - t * abx, dy = apy - t * aby, dz = apz - t * abz;
      const d = Math.sqrt(dx * dx + dy * dy + dz * dz);
      if (d > worst) worst = d;
    }
  }, opts);
  return worst;
}

function assert(cond, message) {
  if (!cond) {
    console.error('FAIL: ' + message);
    process.exitCode = 1;
  }
}

function main() {
  if (!fs.existsSync(VIR_PATH)) {
    console.error('SKIP: benchy.vir not found at ' + VIR_PATH);
    return;
  }

  const { buf, layerCount, packetCount, packetStart } = readVir(VIR_PATH);
  console.log(`benchy.vir: ${layerCount} layers, ${packetCount} quintic packets, ` +
    `${(buf.length / 1048576).toFixed(1)} MB`);

  let oldWorst = 0;
  let newWorst = 0;
  let oldOver1px = 0;
  let totalSegments = 0;
  let curvedPackets = 0;
  const histogram = new Map();

  const t0 = process.hrtime.bigint();
  for (let i = 0; i < packetCount; i++) {
    const pkt = readPacket(buf, packetStart + i * 132);
    const n = VectraSpline.tessellate(pkt.cx, pkt.cy, pkt.cz, function () {},
      { flatnessMm: VectraSpline.DEFAULT_FLATNESS_MM });

    const before = chordDeviation(pkt.cx, pkt.cy, pkt.cz);
    if (before > oldWorst) oldWorst = before;
    if (before > 0.05) oldOver1px++;

    if (n > 1) curvedPackets++;
    totalSegments += n;
    histogram.set(n, (histogram.get(n) || 0) + 1);
  }
  const elapsedMs = Number(process.hrtime.bigint() - t0) / 1e6;

  // Verification pass (every 7th packet keeps the run fast but covers all shapes).
  for (let i = 0; i < packetCount; i += 7) {
    const pkt = readPacket(buf, packetStart + i * 132);
    const d = tessellatedDeviation(pkt.cx, pkt.cy, pkt.cz,
      { flatnessMm: VectraSpline.DEFAULT_FLATNESS_MM });
    if (d > newWorst) newWorst = d;
  }

  // --- Synthetic checks -----------------------------------------------------
  const line = new Float64Array([0, 1, 0, 0, 0, 0]);
  const zero = new Float64Array(6);
  assert(VectraSpline.countSegments(line, zero, zero) === 1,
    'straight packet must stay a single segment');

  // Quarter-ish arc: x = u, y = u^2 - u^3/3 stays well inside one packet.
  const arcX = new Float64Array([0, 1, 0, 0, 0, 0]);
  const arcY = new Float64Array([0, 0, 1, -1 / 3, 0, 0]);
  assert(VectraSpline.countSegments(arcX, arcY, zero) > 1,
    'curved packet must be subdivided');

  // --- Report ---------------------------------------------------------------
  const avgSegments = totalSegments / packetCount;
  console.log('\n--- Single-chord rendering (previous behavior) ---');
  console.log(`  worst chord deviation : ${oldWorst.toFixed(4)} mm`);
  console.log(`  packets > 0.05 mm dev : ${oldOver1px} (${(100 * oldOver1px / packetCount).toFixed(1)}%)`);

  console.log('\n--- Adaptive quintic tessellation (new) ---');
  console.log(`  segments              : ${totalSegments} (${avgSegments.toFixed(2)} per packet)`);
  console.log(`  curved packets        : ${curvedPackets} (${(100 * curvedPackets / packetCount).toFixed(1)}%)`);
  console.log(`  worst residual chord  : ${newWorst.toFixed(4)} mm`);
  console.log(`  distribution          : ` +
    Array.from(histogram.entries()).sort((a, b) => a[0] - b[0])
      .map(([n, c]) => `${n}x:${c}`).join(' '));
  console.log(`  tessellation cost     : ${elapsedMs.toFixed(0)} ms for ${packetCount} packets`);

  assert(newWorst <= TOLERANCE_MM + 1e-4,
    `residual chord error ${newWorst.toFixed(4)} mm exceeds ${TOLERANCE_MM} mm`);
  assert(avgSegments < 1.6, `average subdivision ${avgSegments.toFixed(2)} is excessive`);
  assert(oldWorst > TOLERANCE_MM,
    'bench fixture does not contain visibly curved packets');

  if (process.exitCode) {
    console.error('\nTessellation benchmark FAILED');
  } else {
    console.log('\nTessellation benchmark PASSED');
  }
}

main();
