'use strict';
// CLAIM-1005: vp-full must fill the screen by stretch (top/right/bottom/left)
// — never by vh units alone (phone URL-bar drift) — and the native entry must
// always offer a way back to the split layout (tab buttons + Escape).
// Static, no browser needed.
//
// Run: node viewer/tests/viewport_modes_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. Extract the .vp-full CSS block and require stretch positioning.
const m = html.match(/#viewport-container\.vp-full\s*\{([^}]*)\}/);
check('vp-full CSS block exists', !!m);
const css = m ? m[1] : '';
for (const prop of ['top: 0', 'right: 0', 'bottom: 0', 'left: 0']) {
  check('vp-full pins ' + prop, css.includes(prop));
}
check('vp-full has no 100vh/100dvh height (stretch owns the box)', !/height:\s*100v/.test(css));
check('vp-full clears max-height', /max-height:\s*none/.test(css));
check('vp-full disables height transition (no mid-transition race)', /transition:\s*none/.test(css));

// 2. Body scroll lock exists in CSS and is toggled from JS.
check('body.vp-full-open scroll lock in CSS', html.includes('body.vp-full-open'));
check('native toggles vp-full-open on the body', native.includes('vp-full-open'));

// 3. Escape always exits vp-full back to normal (native owns it; the legacy
// main.js path is unloaded in production).
check('native handles Escape to leave vp-full', /Escape/.test(native) && native.includes("'btn-vp-normal'"));
check(
  'native mode switch is a single function (one source of truth)',
  (native.match(/setViewportMode/g) || []).length >= 3 // def + tab clicks + Escape
);

// 4. Resize converges past the 250ms CSS transition (old code synced once at
// 60ms = mid-transition stale canvas).
check('native re-syncs past the transition (>=300ms trailing sync)', /setTimeout\(syncViewportSize,\s*3\d\d\)/.test(native));
check('native converges on transitionend', native.includes('transitionend'));
check('no lone 60ms mid-transition sync remains', !/},\s*60\)/.test(native));

if (failures) process.exit(1);
console.log('PASS: vp-full height + return-to-split fenced (CLAIM-1005)');
