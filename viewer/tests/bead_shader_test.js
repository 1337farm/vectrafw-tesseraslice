#!/usr/bin/env node
/**
 * Black-box shader tests for the bead material.
 *
 * Expected output: one analytic surface per bead, lit like the rest of the
 * scene, compiling on WebGL1-era drivers (ANGLE/D3D) as well as WebGL2.
 * These tests compile the injected GLSL with a stubbed THREE and pin the
 * rules that keep it portable: constant-only uniform indexing, a single
 * objectNormal definition, DoubleSide so backfaces never punch holes.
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

// Stub only what createMaterial touches.
function stubTHREE() {
  function Mat(params) { this.params = params; }
  return {
    MeshStandardMaterial: Mat,
    DoubleSide: 2, FrontSide: 0, BackSide: 1,
    DynamicDrawUsage: 1
  };
}

const T = stubTHREE();
const mat = BM.createMaterial(T);
check(mat.params.vertexColors === true, 'vertex colors on (per-role colors reach the shader)');
check(mat.params.side === 2, 'DoubleSide (no missing backfaces on overhangs/bridges)');
check(near(mat.params.roughness, 0.32, 1e-9), 'roughness pinned', mat.params.roughness);
check(near(mat.params.metalness, 0.05, 1e-9), 'metalness pinned', mat.params.metalness);
check(mat.params.dithering === true, 'dithering on (band-free gradients)');
check(typeof mat.onBeforeCompile === 'function', 'onBeforeCompile hook present');
check(typeof mat.customProgramCacheKey === 'function', 'program cache key fn present');
check(mat.customProgramCacheKey() === 'vectra-bead-v3', 'cache key bumps on shader change');
function near(a, b, eps) { return Math.abs(a - b) <= eps; }

// Compile the injection against a skeleton shader.
const skeleton = [
  '#include <common>',
  'void main() {',
  '#include <beginnormal_vertex>',
  '#include <begin_vertex>',
  '}'
].join('\n');
const shader = { vertexShader: skeleton, uniforms: {} };
mat.onBeforeCompile(shader);
const vs = shader.vertexShader;

check(shader.uniforms.profileNormals &&
  shader.uniforms.profileNormals.value instanceof Float32Array,
  'profile normal table uploaded as Float32Array');
{
  let total = 0;
  for (const pts of BM.PROFILE_DEFS) total += pts.length;
  check(shader.uniforms.profileNormals.value.length === total * 2,
    'normal table covers all profiles', shader.uniforms.profileNormals.value.length);
  check(!('profileVertices' in shader.uniforms) && !('profileCounts' in shader.uniforms) &&
    !('profileOffsets' in shader.uniforms),
    'no stale profile uniform arrays (dead uploads removed)');
}

// Single objectNormal definition (the old duplicate-declaration broke ANGLE).
{
  const defs = vs.match(/vec3 objectNormal\s*=/g) || [];
  check(defs.length === 1, 'exactly one objectNormal definition', defs.length);
  check(!/vec3 objectNormal;/.test(vs), 'no stray objectNormal declaration');
}

// WebGL1 portability: every profileNormals[...] index is an integer literal.
{
  const uses = [...vs.matchAll(/profileNormals\[([^\]]+)\]/g)].map(m => m[1]);
  check(uses.length > 0, 'shader reads the normal table', uses.length);
  check(uses.every(ix => /^\d+$/.test(ix)), 'all normal-table indices are literals', uses.slice(0, 4).join(','));
}

// Profile selection: 7 literal branches + wall fallback, driven by iProf.
{
  let branches = 0;
  for (let p = 0; p < 7; p++) {
    if (vs.includes('_prof == ' + p)) branches++;
  }
  check(branches === 7, 'if-chain covers all 7 profiles', branches);
  check(/else\s*\{\s*_bn2\s*=/.test(vs), 'fallback branch pins unknown profiles to wall');
  check(vs.includes('attribute float iProf;'), 'iProf attribute declared');
}

// Instance plumbing the sweep needs.
for (const attr of ['iP0', 'iP1', 'iNrm', 'iWid', 'iHgt', 'iBulge', 'iSmear', 'pn']) {
  check(vs.includes('attribute ') && vs.includes(attr), `instance attribute ${attr} declared`);
}
// Width path present and lateral (normal-space), height path vertical.
check(/_bu\s*\*\s*_bw\s*\*\s*_bb/.test(vs), 'width term is u*w*bulge (lateral, normal-space)');
check(/vec3\(_bn\.x,\s*_bn\.y,\s*0\.0\)/.test(vs), 'width offset applied in the layer plane');
check(/_bz\s*=\s*\(_bv\s*-\s*0\.5\)\s*\*\s*_bh\s*\*\s*_bb/.test(vs), 'height term is (v-0.5)*h*bulge (vertical)');
// Degenerate guards: no divide-by-zero, no NaN normals.
check(/max\(1e-4,\s*_bw\)/.test(vs), 'width floor guard present');
check(/max\(1e-4,\s*mix\(iHgt/.test(vs), 'height floor guard present');
check(/vec2\(1e-6\)/.test(vs), 'normalize epsilon guards present');

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
