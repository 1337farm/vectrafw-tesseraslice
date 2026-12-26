#!/usr/bin/env node
// Regression test: slow 1-second touch drag must NEVER drop into visually
// degraded Tier 2 (no GTAO / no macro normals) or Tier 3 (0.68x 1x-MSAA)
// ("the wrong version") on mobile/desktop GPUs.
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const repo = path.resolve(__dirname, '..', '..');
const js = fs.readFileSync(path.join(repo, 'viewer', 'viewer_native.js'), 'utf8');

// Harness that executes viewer_native.js's real pointerdown / pointermove /
// pointerup / recordPerfSample / scheduleGestureRender / setPerfTier logic
// over a simulated 1-second slow touch drag on a 120 Hz mobile device.
function runSlowTouchDragScenario({ gpuMs, dragMs = 1000, stepMs = 50, detectedHz = 120, renderMode = false }) {
  let now = 1000;
  let nextTimerId = 1;
  const timers = new Map();
  let nextRafId = 1;
  const rafs = new Map();
  const listeners = {};
  const tierHistory = [];
  let currentTier = 0;
  let gpuDoneCb = null;
  let submitSeq = 0;

  const canvas = {
    style: {},
    width: 1080,
    height: 1080,
    setPointerCapture() {},
    getBoundingClientRect() { return { left: 0, top: 0, width: 360, height: 360 }; },
    addEventListener(type, fn) { (listeners[type] ||= []).push(fn); },
  };

  const sandbox = {
    console,
    Math,
    JSON,
    Number,
    String,
    Array,
    Map,
    Set,
    Date,
    RegExp,
    Error,
    isFinite,
    parseFloat,
    parseInt,
    performance: { now: () => now },
    setTimeout(fn, delay) {
      const id = nextTimerId++;
      timers.set(id, { at: now + Math.max(0, delay || 0), fn });
      return id;
    },
    clearTimeout(id) { timers.delete(id); },
    setInterval() { return 0; },
    clearInterval() {},
    requestAnimationFrame(fn) {
      const id = nextRafId++;
      rafs.set(id, { at: now + 1000 / detectedHz, fn });
      return id;
    },
    cancelAnimationFrame(id) { rafs.delete(id); },
    window: {
      addEventListener() {},
      devicePixelRatio: 3,
      innerWidth: 360,
      innerHeight: 800,
    },
    document: {
      hidden: false,
      addEventListener() {},
      getElementById(id) {
        if (id === 'native-canvas') return canvas;
        if (id === 'btn-mode-render') return { classList: { contains: (c) => c === 'active' && !!renderMode } };
        return null;
      },
      querySelectorAll() { return []; },
    },
    navigator: { gpu: {} },
    URLSearchParams,
    location: { search: '' },
  };
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  const mockW = {
    viz_set_perf_tier(t) {
      currentTier = t;
      tierHistory.push({ t: Math.round(now - 1000), tier: t });
    },
    viz_camera_drag() {},
    viz_mark_next_gesture() {},
    viz_plan_gesture() { return 0; },
    viz_anchor_vsync() {},
    viz_render_now() {
      submitSeq += 1;
      const seq = submitSeq;
      // Simulate GPU completing `gpuMs` later
      sandbox.setTimeout(() => {
        if (gpuDoneCb) gpuDoneCb(seq);
      }, gpuMs);
      return 'L160/160';
    },
    viz_on_gpu_done(seq) {
      return JSON.stringify({ matched: 1, bucket: 1, gpu: gpuMs, flush: 0, hud: '' });
    },
    viz_set_gpu_done_cb(cb) { gpuDoneCb = cb; },
  };
  gpuDoneCb = (seq) => {
    // Call internal onGpuDone if needed via mock
  };

  // Wire onGpuDone properly by exposing it too
  const instrumented2 = js.replace(
    /\}\)\(\);\s*$/,
    `
    globalThis.__testHooks = {
      initMock(mockW, mockCanvas) {
        W = mockW;
        canvas = mockCanvas;
        ready = true;
        detectedHz = ${detectedHz};
        wireGestures();
      },
      fireGpuDone(seq) { onGpuDone(seq); },
      getTier() { return perfState.tier; },
    };
  })();`
  );
  vm.runInNewContext(instrumented2, sandbox);
  gpuDoneCb = (seq) => sandbox.__testHooks.fireGpuDone(seq);
  sandbox.__testHooks.initMock(mockW, canvas);

  function advanceTo(targetTime) {
    while (true) {
      let nextAt = Infinity;
      let kind = null;
      let id = null;
      for (const [tid, t] of timers) {
        if (t.at <= targetTime && t.at < nextAt) { nextAt = t.at; kind = 'timer'; id = tid; }
      }
      for (const [rid, r] of rafs) {
        if (r.at <= targetTime && r.at < nextAt) { nextAt = r.at; kind = 'raf'; id = rid; }
      }
      if (!kind) break;
      now = nextAt;
      if (kind === 'timer') {
        const entry = timers.get(id);
        timers.delete(id);
        entry.fn();
      } else {
        const entry = rafs.get(id);
        rafs.delete(id);
        entry.fn(now);
      }
    }
    now = targetTime;
  }

  function dispatch(type, ev) {
    for (const fn of (listeners[type] || [])) fn(ev);
  }

  // 1. Touch start
  dispatch('pointerdown', { type: 'pointerdown', pointerId: 1, clientX: 180, clientY: 180, button: 0, shiftKey: false });

  // 2. Slow 1-second touch drag (2 px every stepMs)
  const steps = Math.floor(dragMs / stepMs);
  let maxTierSeen = 0;
  for (let i = 1; i <= steps; i++) {
    advanceTo(1000 + i * stepMs);
    dispatch('pointermove', {
      type: 'pointermove',
      pointerId: 1,
      clientX: 180 + i * 2,
      clientY: 180 + i,
      button: 0,
      shiftKey: false,
    });
    const t = sandbox.__testHooks.getTier();
    if (t > maxTierSeen) maxTierSeen = t;
  }

  // 3. Touch up + 250 ms settle
  dispatch('pointerup', { type: 'pointerup', pointerId: 1, clientX: 180 + steps * 2, clientY: 180 + steps, button: 0, shiftKey: false });
  advanceTo(1000 + dragMs + 250);
  const settledTier = sandbox.__testHooks.getTier();

  return { maxTierSeen, settledTier, tierHistory, renders: submitSeq };
}

let failures = 0;
function check(name, cond, detail) {
  if (cond) console.log('ok   -', name);
  else { failures++; console.error('FAIL -', name, detail || ''); }
}

// 1. Slicer view: fast GPU stays pure Full Tier 0; slow GPUs may step to Tier 1
// (full-res 4x MSAA) but never drop to visually degraded Tier 2/3, and settle
// back to Tier 0 after release.
for (const cfg of [
  { label: 'Slicer fast GPU (10ms) slow 1s drag @ 120Hz', gpuMs: 10, stepMs: 50, detectedHz: 120, renderMode: false },
  { label: 'Slicer mobile GPU (28ms) slow 1s drag @ 120Hz', gpuMs: 28, stepMs: 50, detectedHz: 120, renderMode: false },
  { label: 'Slicer heavy mobile GPU (45ms) slow 1s drag @ 120Hz', gpuMs: 45, stepMs: 55, detectedHz: 120, renderMode: false },
]) {
  const res = runSlowTouchDragScenario(cfg);
  check(`${cfg.label}: actually rendered frames (${res.renders})`, res.renders >= 10, `(renders=${res.renders})`);
  check(
    `${cfg.label}: never drops to degraded Tier 2/3`,
    res.maxTierSeen <= 1,
    `(maxTierSeen=${res.maxTierSeen}, history=${JSON.stringify(res.tierHistory)})`
  );
  check(
    `${cfg.label}: settles back to Tier 0 after release`,
    res.settledTier === 0,
    `(settledTier=${res.settledTier})`
  );
}

// 2. Render view: caps automatic degradation at Tier 1 (never drops to Tier 2/3)
for (const cfg of [
  { label: 'Render fast GPU (10ms) slow 1s drag @ 120Hz', gpuMs: 10, stepMs: 50, detectedHz: 120, renderMode: true },
  { label: 'Render mobile GPU (28ms) slow 1s drag @ 120Hz', gpuMs: 28, stepMs: 50, detectedHz: 120, renderMode: true },
  { label: 'Render heavy mobile GPU (45ms) slow 1s drag @ 120Hz', gpuMs: 45, stepMs: 55, detectedHz: 120, renderMode: true },
]) {
  const res = runSlowTouchDragScenario(cfg);
  check(`${cfg.label}: actually rendered frames (${res.renders})`, res.renders >= 10, `(renders=${res.renders})`);
  check(
    `${cfg.label}: never drops to degraded Tier 2/3`,
    res.maxTierSeen <= 1,
    `(maxTierSeen=${res.maxTierSeen}, history=${JSON.stringify(res.tierHistory)})`
  );
  check(
    `${cfg.label}: settles back to Tier 0 after release`,
    res.settledTier === 0,
    `(settledTier=${res.settledTier})`
  );
}

if (failures) {
  console.error(failures + ' FAILURE(S)');
  process.exit(1);
}
console.log('touch_drag_shading: all checks passed');
