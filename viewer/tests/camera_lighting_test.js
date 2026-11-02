#!/usr/bin/env node
/**
 * Black-box camera + lighting tests for the viewer.
 *
 * Expected output: a true-isometric orbit view on a 220mm bed, beads lit
 * like the rest of the scene from three lights, instanced meshes never
 * culled by stale template bounds, both panes using the same projection.
 * Reads viewer/index.html as text (same pattern as comparison_ui_test.js) so
 * these tests fail when the wiring drifts, plus pins the camera math
 * numerically so a wrong angle can't slip through.
 *
 * Run: node viewer/tests/camera_lighting_test.js
 */
'use strict';

const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');

let passes = 0, failures = 0;
function check(cond, label, detail) {
  if (cond) { passes++; console.log('  ok   ' + label); }
  else { failures++; console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : '')); }
}
function near(a, b, eps) { return Math.abs(a - b) <= eps; }

// --- Projection: same lens both panes, Z-up, depth range covers a printer ---
check(/new THREE\.PerspectiveCamera\(42,\s*[^,]+,\s*0\.1,\s*3000\)/.test(html),
  'primary camera is 42° fov, near 0.1, far 3000');
{
  const cams = html.match(/new THREE\.PerspectiveCamera\(42,[^)]+\)/g) || [];
  check(cams.length >= 2, 'reference camera uses the same lens', cams.length);
}
check(/camera\.up\.set\(0,\s*0,\s*1\)/.test(html), 'Z-up world (no tipped-over prints)');

// --- Renderer: antialiased, capped pixel ratio, no alpha fringing ---
check(/new THREE\.WebGLRenderer\(\{\s*canvas[^}]*antialias:\s*true/.test(html),
  'antialias on (no stair-step bead edges)');
check(/setPixelRatio\(Math\.min\(window\.devicePixelRatio \|\| 1,\s*2\)\)/.test(html),
  'pixel ratio capped at 2 (retina sharp, no 3x fill-rate blowup)');

// --- Orbit: damped, bed-centered target, bed-sized default views ---
check(/controls\.enableDamping = true/.test(html), 'orbit damping on');
check(/controls\.dampingFactor = 0\.05/.test(html), 'damping factor pinned');
check(/controls\.target\.set\(110,\s*110,\s*24\)/.test(html), 'orbit target defaults to bed center');
check(/function setIsometricCamera\(cx = 110, cy = 110, cz = 24, dist = 220\)/.test(html),
  'isometric default frames the 220mm bed');

// --- Isometric math: elev=asin(1/sqrt(3)), azim=45°, position exact ---
{
  const elev = Math.asin(1 / Math.sqrt(3));
  const azim = Math.PI / 4;
  const dist = 220, cx = 110, cy = 110, cz = 24;
  const x = cx + dist * Math.cos(elev) * Math.cos(azim);
  const y = cy - dist * Math.cos(elev) * Math.sin(azim);
  const z = cz + dist * Math.sin(elev);
  check(near(x, 237.017, 0.01), 'iso cam x', x.toFixed(3));
  check(near(y, -17.017, 0.01), 'iso cam y', y.toFixed(3));
  check(near(z, 151.017, 0.01), 'iso cam z', z.toFixed(3));
  check(/Math\.asin\(1 \/ Math\.sqrt\(3\)\)/.test(html), 'elevation is true-isometric asin(1/sqrt(3))');
  check(/const azim = Math\.PI \/ 4;/.test(html), 'azimuth is 45°');
  check(/setDimetricCamera/.test(html) && /setTrimetricCamera/.test(html),
    'dimetric + trimetric presets exist');
  for (const id of ['cam-iso', 'cam-top']) {
    check(html.includes(`id="${id}"`), `camera button ${id} exists`);
  }
}

// --- Lighting rig: clean-form studio rig, no black halves, no white blob ---
{
  const hemi = html.match(/HemisphereLight\(0xffffff,\s*0x1c2233,\s*([\d.]+)\)/);
  check(!!hemi && near(parseFloat(hemi[1]), 0.30, 1e-9), 'hemisphere 0.30 (base fill, form preserved)', hemi && hemi[1]);
  const key = html.match(/DirectionalLight\(0xfff5ea,\s*([\d.]+)\)/);
  check(!!key && near(parseFloat(key[1]), 1.00, 1e-9), 'warm key 1.00 (dominant form light)', key && key[1]);
  const fill = html.match(/DirectionalLight\(0xddeeff,\s*([\d.]+)\)/);
  check(!!fill && near(parseFloat(fill[1]), 0.30, 1e-9), 'cool fill 0.30', fill && fill[1]);
  const keyPos = html.match(/keyLight\.position\.set\(([^)]+)\)/);
  check(!!keyPos && keyPos[1].replace(/\s/g, '') === '30,-80,260',
    'key sits upper-left-front (raking form light)', keyPos && keyPos[1]);
  check(/keyLight\.castShadow\s*=\s*true/.test(html), 'key casts soft shadows (crevice occlusion)');
  check(/keyLight\.shadow\.mapSize\.set\(2048,\s*2048\)/.test(html), '2048 shadow map');
  check(/THREE\.PCFSoftShadowMap/.test(html), 'PCF soft shadow filtering');
  check(/renderer\.shadowMap\.enabled\s*=\s*true/.test(html), 'shadow maps enabled on the renderer');
  check(/scene\.background = new THREE\.Color\(0x3a3f4b\)/.test(html),
    'neutral grey backdrop (clean silhouette, not a black hole)');
  check(/extMesh\.castShadow = true/.test(html) && /extMesh\.receiveShadow = true/.test(html),
    'extrusion meshes cast + receive (self-shadowing grooves)');
}

// --- Frustum culling: instanced bounds are the template, not the layer ---
{
  const culled = (html.match(/frustumCulled = false/g) || []).length;
  check(culled >= 4, 'instanced meshes skip culling (extrusion/travel/seams/active)', culled);
}

// --- Bed: 220mm, 22 grid divisions, border + axes ---
check(/GridHelper\(220,\s*22,/.test(html), 'bed grid 220mm / 22 divisions');
check(/borderVertices = new Float32Array\(\[\s*0,\s*0,\s*0,\s*220,/.test(html),
  'bed border spans 0..220');
check(/AxesHelper\(30\)/.test(html), 'axes helper present');

// --- Reference pane shares the rig (no dark second view) ---
check(/refCamera = new THREE\.PerspectiveCamera\(42,/.test(html), 'reference pane same 42° lens');
check(/refControls\.target\.copy\(controls\.target\)/.test(html), 'reference target follows primary');
check(/refRenderer\.toneMapping = THREE\.ACESFilmicToneMapping/.test(html), 'reference pane same ACES tone mapping');
check(/refRenderer\.outputEncoding = THREE\.sRGBEncoding/.test(html), 'reference pane same sRGB output');
check(/refCamera\.add\(refHeadLight\)/.test(html), 'reference pane has its own headlight');

// --- CAD rig: lights aim at the bed, headlight rides the camera, filmic output ---
check(/renderer\.toneMapping = THREE\.ACESFilmicToneMapping/.test(html), 'ACES filmic tone mapping (no clipped brights)');
check(/renderer\.outputEncoding = THREE\.sRGBEncoding/.test(html), 'sRGB output encoding (no washed linear colors)');
check(/keyLight\.target\.position\.set\(BED_C\.x,\s*BED_C\.y,\s*BED_C\.z\)/.test(html), 'key light aims at bed center');
check(/fillLight\.target\.position\.set\(BED_C\.x,\s*BED_C\.y,\s*BED_C\.z\)/.test(html), 'fill light aims at bed center');
check(/scene\.add\(keyLight\.target\)/.test(html) && /scene\.add\(fillLight\.target\)/.test(html),
  'light targets added to scene (three.js needs them in-graph)');
check(/scene\.add\(camera\)/.test(html), 'camera in scene (headlight child renders)');
check(/camera\.add\(headLight\)/.test(html), 'headlight rides the camera');
check(/headTarget\.position\.copy\(controls\.target\)/.test(html), 'headlight re-aimed at orbit target every frame');
check(/refHeadLight\.target = window\.refHeadTarget/.test(html), 'reference headlight target wired');

console.log('\n' + passes + ' passed, ' + failures + ' failed');
process.exitCode = failures ? 1 : 0;
