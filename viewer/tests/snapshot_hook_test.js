'use strict';
// CLAIM-1010: viewer one-click snapshot into the /shots/ review server.
// Static, no browser needed.
//
// Run: node viewer/tests/snapshot_hook_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const serve = fs.readFileSync(path.join(__dirname, '..', '..', 'tools', 'serve.py'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. Snapshot button exists in the viewport topbar (after the height tabs).
check('snapshot button exists in index.html', html.includes('id="btn-shot-snapshot"'));
check('snapshot button lives inside #viewport-topbar',
  /id="viewport-topbar"[\s\S]*id="btn-shot-snapshot"/.test(html));
// CLAIM-1012: the topbar is pointer-events:none; only the tabs pill (and the
// HUD) re-enable hits. A Shot button parked outside the pill renders but is
// unclickable — clicks fall through to the canvas with no error.
check('snapshot button lives inside #viewport-height-tabs (clickable hit scope)',
  /id="viewport-height-tabs"[\s\S]*id="btn-shot-snapshot"[\s\S]*<\/div>\s*<\/div>/.test(html) &&
  html.indexOf('id="btn-shot-snapshot"') > html.indexOf('id="viewport-height-tabs"'));
check('mode switch toggles exactly the 3 height ids (Shot never takes active)',
  /'btn-vp-min', 'btn-vp-normal', 'btn-vp-full'/.test(native) &&
  !/modes\s*=\s*\{[^}]*btn-shot-snapshot/.test(native));
check('script ref is cache-busted so a stale cached bundle cannot strand the button unwired',
  /viewer_native\.js\?v=\d+/.test(html));
check('snapshot button documents the /shots/ target', /btn-shot-snapshot[\s\S]{0,200}\/shots\//.test(html));

// 2. Native wires it exactly once, on boot like every other wirer.
check('native defines wireSnapshot', native.includes('function wireSnapshot()'));
check('native calls wireSnapshot on DOMContentLoaded',
  /DOMContentLoaded[\s\S]*wireSnapshot\(\)/.test(native));
check('wireSnapshot is idempotent (nativeWired guard)',
  /btn-shot-snapshot[\s\S]*__nativeWired/.test(native));

// 3. Capture happens in the same task as the render: renderNow() first,
// then canvas.toBlob — the WebGPU drawing buffer is only valid until the
// task yields, so any await/fetch between them would blank the shot.
check('snapshot renders before capture', /renderNow\(\)[\s\S]*canvas\.toBlob/.test(native));
check('snapshot uploads field "shot" to /shots/upload',
  native.includes("'/shots/upload'") && native.includes("fd.append('shot'"));
check('snapshot asks for JSON and opens the saved frame in /shots/view',
  native.includes('application/json') && native.includes("'/shots/view?img='"));
check('snapshot guards wasm-not-ready and missing canvas',
  native.includes('wasm not ready') && native.includes('no canvas'));

// 4. Server: fetch() callers get {"img": name}; HTML form posts keep 303.
check('serve.py upload has an application/json branch',
  serve.includes('application/json') && /_json\(200, \{"img": cand\}\)/.test(serve));
check('serve.py keeps the 303 redirect for HTML forms',
  /_handle_shots_upload[\s\S]*_shots_redirect\(cand\)/.test(serve));

// 5. CLAIM-1011: every outcome is visible on screen (the first hook failed
// silently, which read as "broken").
check('native builds a shot-toast status element',
  native.includes("id = 'shot-toast'") || native.includes('id="shot-toast"') || native.includes("'shot-toast'"));
check('snapshot shows capturing/uploading progress',
  native.includes('Capturing frame') && native.includes('Uploading snapshot'));
check('saved toast names the frame and links View/annotate + gallery',
  native.includes('Snapshot saved') && native.includes('View / annotate') && native.includes('All shots'));
check('snapshot ignores double-clicks while busy and re-enables after',
  native.includes('__shotBusy') && native.includes('shotDone'));
check('upload errors name the remedy (serve.py / 404 / unreachable)',
  native.includes('tools/serve.py') && native.includes('still running'));
var snapFn = (native.match(/function wireSnapshot[\s\S]*?\n  \}\n/) || [''])[0];
check('snapshot uploader body extracted', !!snapFn);
check('snapshot stays in viewer (no window.open auto-popup; toast links open on tap)',
  !!snapFn && !/window\.open\(/.test(snapFn));
check('no remote http(s) URL in the snapshot path', !!snapFn && !/https?:\/\//.test(snapFn));

// 6. CLAIM-1017: the saved frame name/id is one tap to copy (viewer side).
// The button uses a data-attribute hook (no #id): it stays invisible to
// the dom_refs gate, which only tracks getElementById/querySelector('#')/$().
check('saved toast carries a Copy-name button (data-attribute hook)',
  native.includes('data-copy-name'));
check('copy button is wired via an attribute selector, not an #id lookup',
  /querySelector\('\[data-copy-name\]'\)/.test(native) &&
  !/\$\('shot-copy'\)/.test(native) && !/getElementById\('shot-copy'\)/.test(native));
check('copy uses the clipboard API with a textarea+execCommand fallback',
  native.includes('navigator.clipboard') && native.includes('writeText') &&
  native.includes("execCommand('copy')"));
check('copy failure keeps the name on screen with a long-press hint',
  /long-press the name/.test(native));
check('copy tap does not dismiss the toast (stopPropagation)',
  /data-copy-name[\s\S]{0,400}stopPropagation/.test(native));
check('copy success echoes the copied name', /Copied: /.test(native));

// 7. CLAIM-1015: full-page snapshot (DOM + 3D surface), canvas-only fallback.
check('native defines a pageComposite capturer', native.includes('function pageComposite('));
check('composite serializes the DOM via foreignObject (inline style travels)',
  native.includes('foreignObject') && native.includes('XMLSerializer'));
check('composite carries live input values into the clone',
  /querySelectorAll\('input\[type=text\], textarea'\)/.test(native));
check('composite paints the live WebGL surface over its DOM rect',
  /drawImage\(canvas, r\.left/.test(native));
check('composite hides the toast during capture and restores after',
  /toast\.style\.display = 'none'/.test(native));
check('composite is DPR-capped and size-guarded', /Math\.min\(window\.devicePixelRatio/.test(native) && /> 6000/.test(native));
check('Shot tries full page first, falls back to canvas-only',
  /pageComposite\(function \(pageBlob\)/.test(native) && native.includes('canvas-only fallback'));
check('both paths share one uploader with a -page suffix for composites',
  native.includes('function doUpload(blob, suffix)') && native.includes("'-page'"));
check('composite failure is telemetered, not silent',
  /page composite failed/.test(native));

// 8. CLAIM-1022: the upload-success toast crashed with
// "ReferenceError: toast is not defined" (the pageComposite local is out
// of scope in the fetch .then chain) and telemetered as an upload
// failure. The copy-button wiring must go through shotToastEl().
check('no bare toast identifier outside its declaration (scope-crash fence)',
  !/= toast\.querySelector/.test(native));
check('copy-button wiring uses the toast element getter',
  native.includes("shotToastEl().querySelector('[data-copy-name]')"));
check('only one toast local exists (the pageComposite capture-hide)',
  (native.match(/var toast = /g) || []).length === 1);

// 9. CLAIM-1025: WebGPU drawing-buffer capture. The click-task renderNow
// has composited away by the time img.onload / the fallback runs, so each
// capture site must re-render in the SAME task as the readback — else the
// 3D rect uploads black.
check('page composite re-renders same-task before drawImage(canvas)',
  /renderNow\(\)[\s\S]{0,400}drawImage\(canvas/.test(native));
check('canvas-only fallback re-renders same-task before toBlob',
  /canvas-only fallback[\s\S]{0,400}renderNow\(\)[\s\S]{0,200}canvas\.toBlob/.test(native));

// 10. CLAIM-1028: overlays above the 3D surface were missing from snapshots.
check('composite clone hides its webgl canvas (transparent hole for 3D)',
  /clone\.querySelector\('#webgl-canvas'\)[\s\S]{0,200}visibility/.test(native));
check('composite paints the canvas bitmap before the DOM raster (overlays on top)',
  /drawImage\(canvas[\s\S]{0,200}g\.drawImage\(img/.test(native));

// 11. CLAIM-1030: the canvas fills #viewport-container 100% and the
// container paints opaque #090b10 — without clearing it in the clone the
// DOM raster buries the 3D bitmap under a near-black rect (black 3D area
// in snapshots) even with the canvas hidden.
check('composite clears the viewport-container background in the clone (transparent hole)',
  /clone\.querySelector\('#viewport-container'\)[\s\S]{0,200}transparent/.test(native));

// 12. CLAIM-1117: CLAIM-1030 was not enough — the DOM raster still paints
// the BODY background (#0c0e14) across the whole page, including over the
// 3D rect, reburying the bitmap. Every painting ancestor (html/body/app
// shell) must go transparent, and the 2D canvas pre-fills the live page
// color so margins match while the 3D rect stays a true hole.
check('composite clears html/body/app-container backgrounds in the clone (true hole)',
  /clone\.style\.setProperty\('background', 'transparent'/.test(native) &&
  /clone\.querySelector\('body'\)[\s\S]{0,200}transparent/.test(native) &&
  /clone\.querySelector\('#app-container'\)[\s\S]{0,200}transparent/.test(native));
check('composite pre-fills the live page color before the bitmap (margins match)',
  /getComputedStyle\(document\.body\)\.backgroundColor[\s\S]{0,200}fillRect/.test(native));
check('bitmap still paints before the DOM raster (overlays stay on top)',
  /fillRect[\s\S]{0,2000}drawImage\(canvas[\s\S]{0,200}g\.drawImage\(img/.test(native));

if (failures) process.exit(1);
console.log('PASS: viewer snapshot hook into /shots/ fenced (CLAIM-1010/1015/1017)');
