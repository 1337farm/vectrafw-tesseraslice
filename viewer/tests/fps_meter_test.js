'use strict';
// FPS meter pins: counts every presented frame (renderNow + rAF tick), idles to infinity.
const fs = require('fs'), path = require('path');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
let failures = 0;
function check(n, c) { if (c) console.log('ok   - ' + n); else { console.error('FAIL - ' + n); failures++; } }
check('renderNow records a frame on every present', /syncHud\(W\.viz_render_now\(\)\);\s*recordFrame\(\);/.test(native));
check('rAF tick records a frame', /syncHud\(hud\);\s*recordFrame\(\);/.test(native));
check('sliding-window FPS meter + idle threshold defined', native.includes('FPS_WINDOW_MS') && native.includes('FPS_IDLE_MS'));
check('idle shows infinity label', native.includes("\\u221E FPS (Idle)"));
check('label refreshed on a timer independent of rendering', /setInterval\(updateFpsLabel, \d+\)/.test(native) && native.includes("startFpsLabel();"));
check('old per-tick 1/dt FPS removed', !native.includes('1 / Math.max(1e-3, dt)'));
// Behavioural check of the window math.
const vm = require('vm');
const src = native.match(/var FPS_WINDOW_MS[\s\S]*?function updateFpsLabel\(\) \{[\s\S]*?\n  \}/)[0];
let now = 0; const el = { textContent: '' };
const box = { performance: { now: () => now }, $: () => el };
vm.runInNewContext(src + '\nthis.rec=recordFrame;this.upd=updateFpsLabel;', box);
for (let i = 0; i < 31; i++) { now = i * 33; box.rec(); }
now = 1000; box.upd();
check('30 frames/s reads ~30 FPS + avg ms while active', el.textContent === '30 FPS \u00B7 33.0ms');
now = 2500; box.upd();
check('no frames for >500 ms reads infinity idle', el.textContent === '\u221E FPS (Idle)');
if (failures) process.exit(1);
console.log('PASS: fps meter counts all renders and idles to infinity');
