'use strict';
// HUD job badge: the header pill (AD5M · file · slice time + chevron)
// toggles the #hud-details dropdown. The only handler used to live in the
// unloaded legacy main.js, so the pill showed a click affordance that did
// nothing. Native owns it now. Static, no browser needed.
//
// Run: node viewer/tests/hud_toggle_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. The pill renders with a click affordance (title + chevron) and starts collapsed.
check('hud-header exists with expand/collapse title', /id="hud-header"[^>]*title="Click to expand/.test(html));
check('hud chevron exists', html.includes('id="btn-hud-toggle"'));
check('hud starts collapsed', /id="hud-overlay"[^>]*class="collapsed"/.test(html));
check('collapsed CSS hides details', /#hud-overlay\.collapsed #hud-details\s*\{[^}]*display:\s*none/.test(html));

// 2. Native (the only loaded script) owns the toggle — not dead main.js.
check('index loads viewer_native.js', html.includes('viewer_native.js'));
check('native wires hud-header click', /hud-header/.test(native) && native.includes("__nativeWired"));
check(
  'native toggles collapsed on hud-overlay',
  /hud-overlay/.test(native) && native.includes("classList.toggle('collapsed')")
);
check('native collapses on outside click', /__hudOutsideWired/.test(native));

// 3. The dropdown content the toggle reveals is present.
for (const id of ['hud-file-name', 'hud-slice-duration', 'hud-active-feature', 'hud-nozzle-pos']) {
  check('details contain ' + id, html.includes('id="' + id + '"'));
}

if (failures) process.exit(1);
console.log('PASS: HUD job badge toggle fenced (native owns it)');
