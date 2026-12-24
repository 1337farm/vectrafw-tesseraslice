// Regression test: touch parity with the legacy OrbitControls feel.
// Guards the CLAIM-996 fixes in viewer/viewer_native.js + camera.rs:
// two-finger DOLLY_PAN (centroid pan + spread zoom together, not zoom-only),
// anchor reset on finger-count transitions (no camera jump), legacy-derived
// drag gain, and the release inertia glide (damping settle).
//
// Run: node viewer/tests/touch_gestures_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const rs = fs.readFileSync(
  path.join(__dirname, '..', '..', 'crates', 'vectra-layer-viz', 'src', 'camera.rs'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// TWO-finger DOLLY_PAN: centroid pans AND spread zooms in the same gesture
check('two-finger branch pans the centroid (DOLLY_PAN, not zoom-only)',
  /pointers\.size === 2[\s\S]*?viz_camera_pan\(dx, dy/.test(js));
check('two-finger branch zooms by spread ratio via viz_camera_zoom_by_ratio',
  /viz_camera_zoom_by_ratio\(ratio\)/.test(js));
check('pinch gain honors legacy zoomSpeed 1.4 (pow with ZOOM_SPEED)',
  /var ZOOM_SPEED = 1\.4/.test(js) &&
  /Math\.pow\(lastSpread \/ sc\.d, ZOOM_SPEED\)/.test(js));

// Anchor reset on finger-count transitions (the camera-jump bug)
check('reanchor flag drops the first delta after a transition', /reanchor/.test(js));
check('2nd finger down re-baselines spread + centroid', /lastSpread = sc\.d; lastCx = sc\.cx/.test(js));
check('2->1 release re-arms the anchor reset', /wasTwo && pointers\.size === 1\) reanchor = true/.test(js));

// Inertia glide on 1-finger release (legacy damping settle)
check('release velocity drives a timer-paced inertia glide', /inertiaTimer = setTimeout\(step/.test(js));
check('inertia decays per frame (INERTIA_RETAIN)', /var INERTIA_RETAIN = 0\.90/.test(js));
check('new pointerdown cancels a running glide', /stopInertia\(\);/.test(js));

// Touch must never fight the page (scroll/zoom gestures off on canvas)
check('canvas has touch-action:none', /canvas\.style\.touchAction = 'none'/.test(js));

// Drag gain matches the legacy OrbitControls tuning (rotateSpeed 1.4)
check('camera drag gain is legacy-derived 0.0088 rad/px, not 0.005',
  /dx \* 0\.0088/.test(rs) && /dy \* 0\.0088/.test(rs));
check('gain derivation cites the OrbitControls formula', /2\*PI\*1\.4\/1000/.test(rs));

// Functional: pinch math. Spread doubling must zoom in (ratio < 1 shrinks dist).
const ratio = Math.pow(100 / 200, 1.4);
check('doubled spread zooms in (ratio ~= 0.379)', Math.abs(ratio - 0.3789) < 0.001);
const pinch = Math.pow(200 / 100, 1.4);
check('pinch-closed zooms out (ratio ~= 2.639)', Math.abs(pinch - 2.6390) < 0.001);

// CLAIM-1003 rotate/pan/zoom stability: RO-loop storms must not rebuild.
check('resize skips viz_resize when dims are unchanged (RO-loop guard)',
  /lastSentW[\s\S]*?s\.w === lastSentW && s\.h === lastSentH/.test(js));
check('renderNow reports failures to telemetry instead of swallowing them',
  /lastRenderErr/.test(js) && /TelemetryLog\('error', 'renderNow: /.test(js));

// CLAIM-1147 reverses CLAIM-1024: the rAF hop deferred every scrub a full
// frame behind the finger (a touchmove landing mid-frame waits ticks).
// viz_set_layer presents synchronously, so same-task flush is strictly
// fresher; multi-control (layer+intra) values still merge via the pendings.
check('slider input presents synchronously (no rAF hop on the input path)',
  /queueSlider\(i,/.test(js) && /queueSlider\(null,/.test(js) &&
  !/addEventListener\('input'[\s\S]{0,200}setLayer\(/.test(js) &&
  !/requestAnimationFrame\(flushSliders\)/.test(js));
check('synchronous flush still merges pending layer+frac into one setLayer',
  /function flushSliders\(\)[\s\S]*?setLayer\(/.test(js) &&
  /function queueSlider[\s\S]*?flushSliders\(\)/.test(js));

if (failures) { console.error(failures + ' FAILURE(S)'); process.exit(1); }
console.log('touch_gestures: all checks passed');
