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
const legacy = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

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

// 4. Resize converges by polling until the box is stable (CLAIM-1009:
// full->split stranded the canvas when every fixed sample landed
// mid-transition). Fixed-delay-only sync is gone; converge polls.
check('mode switch converges via poll-until-stable (convergeViewportSize)',
  native.includes('convergeViewportSize') && /setViewportMode[\s\S]*convergeViewportSize/.test(native));
check('converge polls on a timer until the box stops changing',
  /stable\s*<\s*2/.test(native) && /setTimeout\(step,\s*\d+\)/.test(native));
check('converge forces a post-class reflow before the first read',
  /void container\.offset(Width|Height)/.test(native));
check('mode switch resets the RO-dedup so it cannot shadow the new box',
  /lastSentW\s*=\s*0/.test(native));
check('no lone fixed-delay sync remains', !/setTimeout\(syncViewportSize,\s*\d+\)/.test(native));
check('native converges on transitionend', native.includes('transitionend'));
check('no lone 60ms mid-transition sync remains', !/},\s*60\)/.test(native));

// 5. CLAIM-1013: full->split on phones wedged at a stale size. The phone's
// client.log showed RO-loop bursts: sizeCanvas rewrote canvas.width/height on
// EVERY call (clearing the GL buffer each time) and converge reconfigured
// the wgpu surface up to 15x per transition; the mobile GPU never settled.
// Fix = write/send only on change + cover URL-bar dvh drift afterwards.
check('sizeCanvas only rewrites the backing store when the box changed',
  /canvas\.width !== pw \|\| canvas\.height !== ph/.test(native));
check('converge routes every step through the deduped send (no repaint storm)',
  /sendViewportSize\(s\);/.test(native)
  && /s\.w === lastSentW && s\.h === lastSentH\) return/.test(native));
check('no unconditional sendViewportSize in the converge step',
  !/stable \+= 1;\s*\}\s*sendViewportSize\(s\);/.test(native));
check('URL-bar dvh drift re-syncs via visualViewport',
  native.includes('visualViewport'));
check('mode switch schedules one guaranteed late sync past URL-bar settle',
  /vpLateTimer = setTimeout/.test(native) && /, 1200\)/.test(native));

// 6. CLAIM-1019: full->split STILL wedged with the button showing the new
// mode. Root cause: every send path stamped lastSentW/H BEFORE the wasm
// viz_resize call inside a swallowed try/catch, so one transient throw
// shadowed the new box on all later paths forever (surface kept the old
// size while the button showed split). Fix: sendViewportSize owns the
// dedup and stamps ONLY on success; failures are telemetered so the next
// converge poll / RO fire / late timer retries the live box.
check('sendViewportSize dedups itself against lastSentW/H',
  /function sendViewportSize[\s\S]*?s\.w === lastSentW && s\.h === lastSentH\) return/.test(native));
check('sendViewportSize stamps lastSentW/H only after viz_resize succeeds',
  /W\.viz_resize\(s\.w, s\.h\);\s*\n\s*lastSentW = s\.w; lastSentH = s\.h;/.test(native));
check('sendViewportSize telemeters viz_resize failures (no silent swallow)',
  native.includes('viz_resize failed'));
check('no send path stamps lastSent before the wasm call (wedge pattern gone)',
  !/lastSentW = s\.w; lastSentH = s\.h;\s*\n\s*sendViewportSize\(s\);/.test(native));
check('RO observer delegates to sendViewportSize (single resize owner)',
  /var sz = function \(\) \{\s*\n(?:.*\n)*?.*sendViewportSize\(s\);\s*\n\s*\};/.test(native)
  && !/var sz = function[\s\S]{0,400}W\.viz_resize/.test(native));

// 7. CLAIM-1111: the legacy/WebGL fallback driver (LAN + phones, no
// navigator.gpu) had the same return-to-split wedge the native path already
// fixed: rAF + 150ms syncs both sample the 250ms transition mid-flight, so a
// dropped final RO delivery stranded the renderer at a near-fullscreen size
// while the tabs showed split. Fix = native parity: converge poll +
// guaranteed late sync + body scroll lock in setViewportHeightMode.
check('legacy converges via poll-until-stable (convergeViewportHeightSize)',
  legacy.includes('convergeViewportHeightSize') && /setViewportHeightMode[\s\S]*convergeViewportHeightSize/.test(legacy));
check('legacy converge polls on a timer until the box stops changing',
  /stable < 2 && guard < 15/.test(legacy));
check('legacy mode switch schedules one guaranteed late sync',
  /vpLateTimer = setTimeout/.test(legacy) && /, 1200\)/.test(legacy));
check('legacy locks body scroll while vp-full owns the screen',
  /classList\.toggle\('vp-full-open', mode === 'full'\)/.test(legacy));

if (failures) process.exit(1);
console.log('PASS: vp-full height + return-to-split fenced (CLAIM-1005/1009/1013/1019/1111)');
