'use strict';
// CLAIM-1012: shots review round 2 — clickable Shot button, whole-frame
// delete, drag-to-draw regions, unified single-image/single-input annotate UI.
// Static, no browser needed.
//
// Run: node viewer/tests/shots_review_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const serve = fs.readFileSync(path.join(__dirname, '..', '..', 'tools', 'serve.py'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. Shot button is clickable: inside the pointer-events:auto pill.
check('shot button inside #viewport-height-tabs (hit scope)',
  html.indexOf('id="btn-shot-snapshot"') > html.indexOf('id="viewport-height-tabs"'));
check('script ref cache-busted', /viewer_native\.js\?v=\d+/.test(html));

// 2. Whole-frame delete: route + handler + view-page form.
check('POST /shots/delete route exists', serve.includes('"/shots/delete"'));
check('delete handler sanitizes, removes image + sidecar, 303s to gallery',
  serve.includes('_handle_shots_delete') && serve.includes('sanitize_shot') &&
  serve.includes('os.remove(p)') && serve.includes('SHOTS_NOTES_DIR') &&
  serve.includes('"Location", "/shots/"'));
check('view page has a Delete-this-frame form with confirm',
  serve.includes('/shots/delete') && serve.includes('Delete this frame') &&
  serve.includes('Delete this frame and its marks?'));
check('delete negatives fenced (400 missing img, 404 unknown shot)',
  /missing img/.test(serve) && /unknown shot/.test(serve));

// 3. Drag-to-draw: rectbox endpoint + draw-mode UI on the view page.
check('annotate handles kind=rectbox', serve.includes('kind == "rectbox"'));
check('rectbox corners are ordered and clamped to the frame',
  /x0, x1 = min\(x0, x1\), max\(x0, x1\)/.test(serve) && /zip\(qx, \(w, h, w, h\)\)/.test(serve));
check('degenerate drags redirect without saving',
  /x1 - x0 < 2 or y1 - y0 < 2/.test(serve));
check('bad rectbox coords are a 400', serve.includes('bad rectbox coords'));
check('view page posts rectbox corners via hidden draw form',
  serve.includes('value=rectbox') && serve.includes('id=draw-form'));
check('draw script uses pointer events and posts natural px via the page scale',
  serve.includes('pointerdown') && serve.includes('pointermove') &&
  serve.includes('pointerup') &&
  serve.includes('data-s=') && serve.includes('draw-x0'));
check('tiny drags are ignored, not saved as dots',
  /<6\|\|Math\.abs\(q\[1\]-sy\)<6/.test(serve));
check('draw-armed picture disables touch scrolling', serve.includes('touch-action:none'));

// 4. Unified annotate UI: exactly one picture, one text box, mode radios.
check('no second picture copy (input type=image gone)', !serve.includes('type=image'));
check('no two-pin corner selects (from-two-pins form gone)', !serve.includes('Draw a region from two pins'));
check('no separate draw-arm checkbox or draw-label box',
  !serve.includes('id=draw-arm') && !serve.includes('id=draw-label'));
check('single comment box + Save-note button', serve.includes('id=cmt-text') && serve.includes('id=cmt-save'));
check('pin/region/note mode radios present',
  serve.includes('id=mode-pin') && serve.includes('id=mode-region') && serve.includes('id=mode-note'));
check('hidden pin + rectbox + note forms carry the single text',
  serve.includes('id=pin-form') && serve.includes('id=note-form') &&
  serve.includes('pin-text') && serve.includes('note-text'));
check('tap in pin mode posts display px, drag in region mode posts natural px',
  serve.includes('id=pin-x') && serve.includes('Math.round(q[0])') &&
  serve.includes('Math.round(Math.min(sx,q[0])/s)'));
check('pin tap resolves on pointerup, not click (compat-mouse independent)',
  serve.includes('pointerup",pup') && !serve.includes('pic.addEventListener("click"'));
check('pin pointerdown does not preventDefault (no suppressed tap)',
  !/mode\(\)!=="region"\)\{[\s\S]{0,60}e\.preventDefault/.test(serve));
check('note mode ignores picture clicks', /mode\(\)==="note"\)return/.test(serve));

// 5. No remote URLs anywhere in the added shots surface.
check('no remote http(s) URL in shots handlers or annotate script',
  !/https?:\/\//.test(
    (serve.match(/_handle_shots_delete[\s\S]*?self\.wfile\.write\(raw\)/) || [''])[0] +
    (serve.match(/Add a mark[\s\S]*?note-form.*?submit\(\);\}'/) || [''])[0]));

if (failures) process.exit(1);
console.log('PASS: shots review round 2 fenced (CLAIM-1012)');
