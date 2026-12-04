// Regression test (CLAIM-1002): the rAF playback loop must forward raw dt
// to viz_tick — Rust owns speed scaling (viz_set_speed -> app.speed).
// Forwarding dt*speed here squares the setting (2x plays at 4x).
//
// Run: node viewer/tests/playback_speed_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const src = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

function fail(msg) { console.error('FAIL: ' + msg); process.exit(1); }

// The tick loop must call viz_tick with the raw frame delta.
if (!/W\.viz_tick\(\s*dt\s*\)/.test(src)) {
  fail('tick must call W.viz_tick(dt) with the raw frame delta');
}
// No client-side pre-scaling of dt by the speed setting.
const scaled = src.match(/viz_tick\([^)]*speed[^)]*\)/g) || [];
if (scaled.length > 0) {
  fail('viz_tick must not pre-scale dt by speed (Rust viz_set_speed owns it): ' + scaled.join('; '));
}
// Speed must still reach Rust through the dedicated setter.
if (!/viz_set_speed\(speed\)/.test(src)) {
  fail('speed setting must still flow to Rust via viz_set_speed');
}
console.log('PASS: viz_tick receives raw dt; speed owned by Rust');
