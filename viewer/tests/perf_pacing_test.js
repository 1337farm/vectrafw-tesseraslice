// Regression test: dynamic display refresh-rate detection (60/90/120/144 Hz)
// and adaptive GPU quality tier controller (0..=3) in viewer_native.js.
//
// Run: node viewer/tests/perf_pacing_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const webRs = fs.readFileSync(
  path.join(__dirname, '..', '..', 'crates', 'vectra-layer-viz', 'src', 'web.rs'), 'utf8');
const vizRs = fs.readFileSync(
  path.join(__dirname, '..', '..', 'crates', 'vectra-layer-viz', 'src', 'viz.rs'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

function extract(name, params) {
  const re = new RegExp('function ' + name + '\\(' + params + '\\) \\{[\\s\\S]*?\\n  \\}');
  const m = js.match(re);
  check(name + ' source is extractable for eval', !!m);
  if (!m) return null;
  return new Function(m[0] + '\nreturn ' + name + ';')(); // eslint-disable-line no-new-func
}

const estimateRefreshHz = extract('estimateRefreshHz', 'deltasMs');
if (estimateRefreshHz) {
  check('fewer than 8 samples returns 0 (unmeasured)', estimateRefreshHz([11.1, 11.1, 11.1, 11.1]) === 0);
  check('steady 60 Hz (16.67 ms) snaps to 60',
    estimateRefreshHz(Array(16).fill(16.67)) === 60);
  check('steady 90 Hz (11.11 ms) snaps to 90',
    estimateRefreshHz(Array(16).fill(11.11)) === 90);
  check('steady 120 Hz (8.33 ms) snaps to 120',
    estimateRefreshHz(Array(16).fill(8.33)) === 120);
  check('steady 144 Hz (6.94 ms) snaps to 144',
    estimateRefreshHz(Array(16).fill(6.94)) === 144);
  check('90 Hz with 40% dropped 22.2 ms frames still measures 90 Hz',
    estimateRefreshHz([11.1, 22.2, 11.1, 22.2, 11.2, 11.0, 22.2, 11.1, 22.2, 11.1, 11.2, 22.2, 11.1, 11.0, 22.2]) === 90);
  check('single 4 ms jitter outlier does not spike 90 Hz',
    estimateRefreshHz([4.0, 11.1, 11.1, 11.2, 11.0, 11.1, 11.2, 11.1, 11.1, 11.0]) === 90);
  check('idle gaps (>45 ms) and duplicate ticks (<=2.5 ms) are ignored',
    estimateRefreshHz([0.5, 200, 11.1, 11.1, 11.1, 11.1, 11.1, 11.1, 11.1, 11.1, 80, NaN]) === 90);
}

const stepPerfTier = extract('stepPerfTier', 'state, frameDtMs, cpuMs, targetHz, nowMs');
if (stepPerfTier) {
  let st = { tier: 0, slowStreak: 0, fastStreak: 0, lastChangeMs: 0, upCooldownMs: 900 };
  // Steady 90 Hz stays at Tier 0.
  for (let i = 1; i <= 20; i++) st = stepPerfTier(st, 11.1, 2.0, 90, i * 11.1);
  check('steady 90 Hz stays at tier 0', st.tier === 0);

  // 3 isolated slow frames do not drop tier.
  let t = 500;
  for (let i = 0; i < 3; i++) { t += 16.7; st = stepPerfTier(st, 16.7, 3.0, 90, t); }
  check('3 slow frames do not drop tier prematurely', st.tier === 0);

  // 4th slow frame drops to tier 1 and backs off upCooldownMs.
  t += 16.7; st = stepPerfTier(st, 16.7, 3.0, 90, t);
  check('4th sustained slow frame drops 0 -> 1', st.tier === 1 && st.changed);
  check('upCooldownMs increases after step-down', st.upCooldownMs === 1350);

  // Immediately continuing slow frames wait for 250 ms cooldown, then drop 1 -> 2 -> 3 and clamp.
  for (let i = 0; i < 80; i++) { t += 16.7; st = stepPerfTier(st, 16.7, 3.0, 90, t); }
  check('sustained slow frames clamp at tier 3', st.tier === 3);

  // CPU overload (>88% of 11.1 ms) also steps down from tier 0 even if frameDt is 11.1 ms.
  let cpuSt = { tier: 0, slowStreak: 0, fastStreak: 0, lastChangeMs: 0, upCooldownMs: 900 };
  for (let i = 1; i <= 4; i++) cpuSt = stepPerfTier(cpuSt, 11.1, 10.5, 90, 100 + i * 12);
  check('sustained high CPU encode time drops tier 0 -> 1', cpuSt.tier === 1);

  // Sustained fast frames wait for cooldown + fastStreak before stepping up 1 -> 0.
  let upSt = { tier: 1, slowStreak: 0, fastStreak: 0, lastChangeMs: 1000, upCooldownMs: 900 };
  let now = 1000;
  for (let i = 0; i < 40; i++) { now += 11.1; upSt = stepPerfTier(upSt, 11.1, 2.0, 90, now); }
  check('fast frames inside cooldown do not prematurely step up', upSt.tier === 1);
  for (let i = 0; i < 60; i++) { now += 11.1; upSt = stepPerfTier(upSt, 11.1, 2.0, 90, now); }
  check('sustained fast frames past cooldown step up 1 -> 0', upSt.tier === 0);
}

// Wiring checks.
check('hud-perf readout exists in index.html', html.includes('id="hud-perf"'));
check('syncHud short-circuits identical HUD strings', /hudText === lastHudText/.test(js));
check('gestures coalesce renders via scheduleGestureRender', /function scheduleGestureRender\(\)/.test(js));
check('perf tier forwards to W.viz_set_perf_tier', /W\.viz_set_perf_tier\(next\)/.test(js));
check('probeRefreshRate is bounded or zero-rAF', /ticks < 90/.test(js) || /function probeRefreshRate\(\)\s*\{[\s\S]*?applyDetectedHz\(60\)/.test(js));
check('snapshots restore full quality before renderNow', /restoreFullQuality\(false\); renderNow\(\)/.test(js));
check('web.rs requests HighPerformance GPU adapter', webRs.includes('PowerPreference::HighPerformance'));
check('web.rs lowers desired_maximum_frame_latency to 1', webRs.includes('desired_maximum_frame_latency: 1'));
check('web.rs hooks queue.on_submitted_work_done for real GPU timing', webRs.includes('on_submitted_work_done'));
check('web.rs opportunistically requests TIMESTAMP_QUERY with fallback', webRs.includes('Features::TIMESTAMP_QUERY') && webRs.includes('Features::empty()'));
check('web.rs exposes viz_plan_gesture and viz_on_gpu_done', webRs.includes('fn viz_plan_gesture') && webRs.includes('fn viz_on_gpu_done'));
check('viewer wires JIT pre-rAF timer, onGpuDone callback, and pointerrawupdate',
  js.includes('W.viz_set_gpu_done_cb(onGpuDone)') &&
  js.includes('W.viz_plan_gesture(') &&
  js.includes('pointerrawupdate') &&
  js.includes('isGpuBusy('));
check('viz.rs discards resolved MSAA/depth on TBDR GPUs', vizRs.includes('StoreOp::Discard'));

if (failures) { console.error(failures + ' FAILURE(S)'); process.exit(1); }
console.log('perf_pacing: all checks passed');
