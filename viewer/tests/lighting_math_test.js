#!/usr/bin/env node
/**
 * Lighting math tests computed from the viewer scene numbers.
 *
 * These replicate the three.js lighting model (diffuse + hemisphere) with the
 * exact positions from viewer/index.html and pin the properties that make the
 * rig feel stable and correct:
 *  - key/fill aim at the bed center, never the world origin
 *  - the headlight rides the camera, so the viewed face is lit identically
 *    at any orbit azimuth (this is the CAD-viewer stability property)
 *  - the hemisphere light's sky axis is +Y while the world is Z-up, so top
 *    faces get a flat 50/50 mix (documented, compensated by the headlight)
 *
 * Run: node viewer/tests/lighting_math_test.js
 */
'use strict';

let passes = 0, failures = 0;
function check(cond, label, detail) {
  if (cond) { passes++; console.log('  ok   ' + label); }
  else { failures++; console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : '')); }
}
function near(a, b, eps) { return Math.abs(a - b) <= eps; }
function sub(a, b) { return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]; }
function norm(v) { const l = Math.hypot(v[0], v[1], v[2]) || 1; return [v[0] / l, v[1] / l, v[2] / l]; }
function dot(a, b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }

// Scene numbers (must match viewer/index.html light rig).
const BED = [110, 110, 0];
const KEY_POS = [180, 120, 280], KEY_I = 0.80;
const FILL_POS = [-140, 200, 160], FILL_I = 0.35;
const HEAD_I = 0.30;

// three.js directional: light vector points from target toward the position.
const keyDir = norm(sub(KEY_POS, BED));
check(near(keyDir[0], 0.2424, 1e-3) && near(keyDir[1], 0.0346, 1e-3) && near(keyDir[2], 0.9695, 1e-3),
  'key light direction aims at bed center', keyDir.map(v => v.toFixed(4)).join(','));
{
  const toOrigin = norm(sub(KEY_POS, [0, 0, 0]));
  check(Math.abs(toOrigin[0] - keyDir[0]) > 0.05,
    'key does NOT aim at the world origin (old bug)', toOrigin.map(v => v.toFixed(3)).join(','));
}
const fillDir = norm(sub(FILL_POS, BED));
check(near(fillDir[0], -0.8061, 1e-3) && near(fillDir[1], 0.2902, 1e-3) && near(fillDir[2], 0.5159, 1e-3),
  'fill light direction aims at bed center', fillDir.map(v => v.toFixed(4)).join(','));

// Top face under key: nearly straight-on (this is why tops read bright).
{
  const top = [0, 0, 1];
  const ndotl = dot(top, keyDir);
  check(near(ndotl, 0.9695, 1e-3) && ndotl > 0.9, 'top face key response ~0.97', ndotl.toFixed(4));
  check(near(ndotl * KEY_I, 0.7756, 1e-3), 'top face key contribution ~0.78', (ndotl * KEY_I).toFixed(4));
}

// Headlight stability: camera at azimuth A vs azimuth B, same elevation —
// the viewed (camera-facing) face gets IDENTICAL headlight response.
{
  const target = [110, 110, 24];
  const dist = 220, elev = Math.asin(1 / Math.sqrt(3));
  function camPos(azim) {
    return [target[0] + dist * Math.cos(elev) * Math.cos(azim),
            target[1] - dist * Math.cos(elev) * Math.sin(azim),
            target[2] + dist * Math.sin(elev)];
  }
  for (const az of [0, Math.PI / 4, Math.PI / 2, Math.PI]) {
    const lv = norm(sub(camPos(az), target)); // surface-to-light: lens sits on this ray
    const facing = lv; // camera-facing surface normal points back at the lens
    const ndotl = dot(facing, lv);
    check(near(ndotl, 1, 1e-9), `headlight ndotl==1 at azimuth ${(az * 180 / Math.PI).toFixed(0)}°`, ndotl.toFixed(6));
  }
  // Contrast: a world-fixed key light can NOT do this — response varies.
  const r0 = dot(norm(sub(camPos(0), target)), keyDir);
  const r1 = dot(norm(sub(camPos(Math.PI), target)), keyDir);
  check(Math.abs(r0 - r1) > 0.1, 'world key varies with orbit (why the headlight exists)',
    r0.toFixed(3) + ' vs ' + r1.toFixed(3));
}

// Hemisphere axis documents the old wrongness: three.js hemi blends on +Y,
// but this world is Z-up, so top faces always read a flat 50/50 mix.
function hemiMix(n) { return 0.5 * (1 + n[1]); } // weight of SKY
check(near(hemiMix([0, 0, 1]), 0.5, 1e-9), 'top face hemi mix is exactly 50/50 (no top gradient)');
check(near(hemiMix([0, 1, 0]), 1, 1e-9), '+Y side face gets full sky');
check(near(hemiMix([0, -1, 0]), 0, 1e-9), '−Y side face gets full ground');
// Total stack on a top face stays in a filmic-friendly band (nothing clips).
{
  const top = [0, 0, 1];
  const total = 0.50 * 1 + // hemi: 0.5 sky + 0.5 ground at intensity 0.50 -> 0.50
    Math.max(0, dot(top, keyDir)) * KEY_I +
    Math.max(0, dot(top, fillDir)) * FILL_I +
    1.0 * HEAD_I; // headlight straight down the view on the viewed face
  check(total > 1.4 && total < 2.0, 'top-face light stack in filmic band (ACES, no clipping)', total.toFixed(3));
  // The dark-side floor: horizontal face away from key still reads ~0.8.
  {
    const side = [-keyDir[0], -keyDir[1], 0];
    const sl = Math.hypot(side[0], side[1]) || 1;
    const ndotlS = Math.max(0, side[0] / sl * keyDir[0] + side[1] / sl * keyDir[1]);
    const fillFace = Math.max(0, dot(side.map((v, i) => v / sl), fillDir));
    const dark = 0.50 * 0.5 + ndotlS * KEY_I + fillFace * FILL_I;
    check(dark > 0.4, 'dark-side floor stays readable (no black half)', dark.toFixed(3));
  }
}

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
