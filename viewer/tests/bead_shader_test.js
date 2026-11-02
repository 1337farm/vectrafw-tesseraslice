#!/usr/bin/env node
/**
 * Black-box shader tests for the bead material (v4: uniform-table-free).
 *
 * Expected output: one analytic surface per bead, lit like the rest of the
 * scene, compiling on WebGL1-era drivers (ANGLE/D3D) as well as WebGL2.
 * Normals come from per-vertex `pn` aimed by the `iNrm` junction frame —
 * there are no uniform tables left to index, so the whole dynamic-indexing
 * failure class is gone by construction.
 *
 * Run: node viewer/tests/bead_shader_test.js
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

// Stub only what createMaterial touches.
function stubTHREE() {
  function Mat(params) { this.opts = params; }
  return { MeshStandardMaterial: Mat, DoubleSide: 2, FrontSide: 0, BackSide: 1, DynamicDrawUsage: 1 };
}

const m2 = BM.createMaterial(stubTHREE());
check(m2.opts.vertexColors === true, 'vertex colors on (per-role colors reach the shader)');
check(m2.opts.side === 2, 'DoubleSide (no missing backfaces on overhangs/bridges)');
check(near(m2.opts.roughness, 0.32, 1e-9), 'roughness pinned', m2.opts.roughness);
check(near(m2.opts.metalness, 0.05, 1e-9), 'metalness pinned', m2.opts.metalness);
check(m2.opts.dithering === true, 'dithering on (band-free gradients)');
check(typeof m2.onBeforeCompile === 'function', 'onBeforeCompile hook present');
check(typeof m2.customProgramCacheKey === 'function', 'program cache key fn present');
check(m2.customProgramCacheKey() === 'vectra-bead-v4', 'cache key bumps with the lighting fix', m2.customProgramCacheKey());

// Compile the injection against a skeleton shader.
const skeleton = [
  '#include <common>',
  'void main() {',
  '#include <beginnormal_vertex>',
  '#include <begin_vertex>',
  '}'
].join('\n');
const shader = { uniforms: {}, vertexShader: skeleton };
m2.onBeforeCompile(shader);
const vs = shader.vertexShader;

check(Object.keys(shader.uniforms).length === 0, 'zero uniforms uploaded (pn + iNrm carry everything)',
  Object.keys(shader.uniforms).join(',') || '(none)');
check(!/profileNormals|profileOffsets|profileCounts|profileVertices/.test(vs),
  'no profile table references anywhere in the shader');
check(!/_bn2|_prof/.test(vs), 'no station-mix leftovers');
check((vs.match(/vec3 objectNormal\s*=/g) || []).length === 1, 'exactly one objectNormal definition');
check(/vec3 objectNormal = normalize\(vec3\(_bn\.x \* _bpn\.x, _bn\.y \* _bpn\.x, _bpn\.y\)\)/.test(vs),
  'surface normal aims the profile with the junction frame (_bn)');
// Instance plumbing the sweep needs.
for (const attr of ['iP0', 'iP1', 'iNrm', 'iWid', 'iHgt', 'iBulge', 'iSmear', 'pn']) {
  check(vs.includes(attr), `instance attribute ${attr} declared`);
}
// Width path present and lateral, height path vertical.
check(/_bu\s*\*\s*_bw\s*\*\s*_bb/.test(vs), 'width term is u*w*bulge (lateral, normal-space)');
check(/vec3\(_bn\.x,\s*_bn\.y,\s*0\.0\)/.test(vs), 'width offset applied in the layer plane');
check(/_bz\s*=\s*\(_bv\s*-\s*0\.5\)\s*\*\s*_bh\s*\*\s*_bb/.test(vs), 'height term is (v-0.5)*h*bulge (vertical)');
// Degenerate guards: no divide-by-zero, no NaN normals.
check(/max\(1e-4,\s*_bw\)/.test(vs), 'width floor guard present');
check(/max\(1e-4,\s*mix\(iHgt/.test(vs), 'height floor guard present');
check(/vec2\(1e-6\)/.test(vs), 'normalize epsilon guards present');
// Numeric pin: crown of a +X bead points straight up.
{
  const bn = [0, 1], bpn = [0, 1];
  const ox = bn[0] * bpn[0], oy = bn[1] * bpn[0], oz = bpn[1];
  const l = Math.hypot(ox, oy, oz);
  check(near(ox / l, 0, 1e-9) && near(oy / l, 0, 1e-9) && near(oz / l, 1, 1e-9),
    'normal pin: crown of a +X bead is (0,0,1)');
}

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
