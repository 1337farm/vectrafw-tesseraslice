// Regression test: tap-to-pivot picking ported from the legacy viewer.
// Guards the CLAIM-998/2 port in camera.rs + viz.rs + web.rs +
// viewer/viewer_native.js: mat4_inverse (f64 adjugate, relative
// singularity gate), bead-only raycast pick (chrome skipped, depth-scaled
// tolerance), viz_pick / viz_camera_set_target bindings, and the tap
// detector (<8px walk, <400ms hold, pointerup-only, 2nd finger cancels).
//
// Run: node viewer/tests/pick_tap_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const cam = fs.readFileSync(
  path.join(__dirname, '..', '..', 'crates', 'vectra-layer-viz', 'src', 'camera.rs'), 'utf8');
const viz = fs.readFileSync(
  path.join(__dirname, '..', '..', 'crates', 'vectra-layer-viz', 'src', 'viz.rs'), 'utf8');
const web = fs.readFileSync(
  path.join(__dirname, '..', '..', 'crates', 'vectra-layer-viz', 'src', 'web.rs'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// mat4_inverse: f64 adjugate with a scale-relative singularity gate
check('mat4_inverse exists and returns Option<Mat4>',
  /pub fn mat4_inverse\(m: &Mat4\) -> Option<Mat4>/.test(cam));
check('cofactors accumulate in f64 (far-plane scale needs it)',
  /\[0\.0f64; 16\]/.test(cam));
check('singularity gate is scale-relative (det vs scale^4), not absolute',
  /1e-12 \* scale\.powi\(4\)/.test(cam));
check('no second transpose: output layout matches the cofactor table',
  /inv\[row \* 4 \+ col\]/.test(cam));
check('inverse pins: identity, view-proj round-trip, singular',
  /inverse_of_identity_is_identity/.test(cam) &&
  /inverse_round_trips_view_proj/.test(cam) &&
  /singular_matrices_have_no_inverse/.test(cam));

// pick: beads only, depth-scaled tolerance, NDC unproject
check('pick unprojects near/far NDC corners to a world ray',
  /unproject\(0\.0\)/.test(viz) && /unproject\(1\.0\)/.test(viz));
check('pick skips chrome: only line types 1..=12 are pickable',
  /!\(1\.\.=12\)\.contains\(&i\.line_type\)/.test(viz));
check('pick tolerance is max(0.6mm, 0.2% of ray depth)',
  /\(0\.6f32\)\.max\(0\.002 \* t\)/.test(viz));
check('pick pins: bead hit, furniture/plate miss, empty miss',
  /pick_hits_bead_midpoint_projected_to_ndc/.test(viz) &&
  /pick_ignores_furniture_and_plate/.test(viz) &&
  /pick_empty_layer_panel_misses/.test(viz));

// web bindings: slot-faithful rebuild + target set
check('viz_pick binding rebuilds the slot panel (viewport + tint)',
  /pub fn viz_pick\(slot: u32, ndc_x: f32, ndc_y: f32\) -> String/.test(web) &&
  /slot_viewport\(app, slot as usize\)/.test(web) &&
  /slot_tint\(app, slot as usize\)/.test(web));
check('viz_pick returns "x,y,z" or "null", never throws',
  /\{:\.3\},\{:\.3\},\{:\.3\}/.test(web) && /"null"\.to_string\(\)/.test(web));
check('viz_camera_set_target binding guards non-finite input',
  /pub fn viz_camera_set_target\(x: f32, y: f32, z: f32\)/.test(web) &&
  /is_finite\(\)/.test(web));

// JS tap detector: arm / walk-off / cancel / fire
check('first finger arms a tap candidate with position + timestamp',
  /tapCand = \{ id: e\.pointerId, x: e\.clientX, y: e\.clientY, t: performance\.now\(\) \};/.test(js));
check('second finger cancels the tap (tapMulti flag)',
  /tapMulti = true; tapCand = null;/.test(js));
check('>8px walk turns the gesture into a drag, not a tap',
  /Math\.abs\(e\.clientX - tapCand\.x\) > 8/.test(js));
check('tap fires on pointerup only (cancel never pivots)',
  /e\.type === 'pointerup'/.test(js));
check('tap requires a quick hold (<400ms)',
  /tapDt < 400/.test(js));
check('tap maps client coords to NDC against the canvas rect',
  /\(tapX - rect\.left\) \/ rect\.width\) \* 2 - 1/.test(js) &&
  /-\(\(\(tapY - rect\.top\) \/ rect\.height\) \* 2 - 1\)/.test(js));
check('tap raycasts slot 0 and retargets + presents on a hit',
  /W\.viz_pick\(0, nx, ny\)/.test(js) &&
  /W\.viz_camera_set_target\(parseFloat\(c\[0\]\), parseFloat\(c\[1\]\), parseFloat\(c\[2\]\)\)/.test(js) &&
  /hit !== 'null'\)/.test(js));

// Functional: NDC mapping. Phone portrait 390x844, center tap -> (0, 0).
function ndc(px, py, w, h) { return [(px / w) * 2 - 1, -(((py / h)) * 2 - 1)]; }
var c0 = ndc(195, 422, 390, 844);
check('center tap maps to NDC origin', Math.abs(c0[0]) < 1e-9 && Math.abs(c0[1]) < 1e-9);
var tl = ndc(0, 0, 390, 844);
check('top-left maps to (-1, +1)', Math.abs(tl[0] + 1) < 1e-9 && Math.abs(tl[1] - 1) < 1e-9);
// Functional: pick tolerance at typical orbit distance (t = 300mm).
function tol(t) { return Math.max(0.6, 0.002 * t); }
check('tolerance is 0.6mm at/below 300mm depth', Math.abs(tol(300) - 0.6) < 1e-9 && Math.abs(tol(100) - 0.6) < 1e-9);
check('tolerance scales past 300mm (0.002*t)', Math.abs(tol(1000) - 2.0) < 1e-9);

if (failures) { console.error(failures + ' FAILURE(S)'); process.exit(1); }
console.log('pick_tap: all checks passed');
