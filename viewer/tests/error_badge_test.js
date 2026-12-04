// Regression test: native viewer failures show a SHORT badge label and open a
// popup overlay with the full error text + Copy button on tap (CLAIM-990/991).
// The long diagnosis strings must not sit in the badge by default, every
// native failure path routes through showError (which also paints #paf-dot
// red), and a later successful model load clears the error state.
//
// Run: node viewer/tests/error_badge_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('showError(short, full) helper exists',
  /function showError\(shortMsg, fullMsg\)/.test(js));
check('badge shows the short label, full text kept for tap',
  /el\.textContent = lastErrorShort/.test(js) && /el\.title = lastErrorFull/.test(js));
check('tapping the badge opens the overlay popup (not inline text swap)',
  /addEventListener\('click', openErrorOverlay/.test(js) &&
  /function openErrorOverlay[\s\S]*?display'\]?\)? = 'flex'|style\.display = 'flex'/.test(js));
check('overlay card carries the full error text',
  /errorOverlayBody\.textContent = lastErrorFull/.test(js));
check('overlay has Copy button with clipboard + textarea fallback',
  /navigator\.clipboard[\s\S]*?writeText/.test(js) && /execCommand\('copy'\)/.test(js));
check('tapping outside the card or Close dismisses the overlay',
  /e\.target === ov/.test(js) && /closeErrorOverlay\(\)/.test(js));
check('showError paints #paf-dot red + sets __statusError',
  /function showError[\s\S]*?__statusError = true[\s\S]*?paf-dot[\s\S]*?#ff5555/.test(js));
check('boot failure routes through showError (short label, no inline long text)',
  /bootFailed[\s\S]*?showError\('Renderer failed/.test(js));
check('model-fetch failure routes through showError',
  /showError\('Model fetch failed/.test(js));
check('file-picker load failure routes through showError',
  /showError\('Load failed/.test(js));
check('slice failure routes through showError and no longer alert()s',
  /showError\('Slice failed/.test(js) && !/alert\('Slice failed/.test(js));
check('successful model load clears the error state (dot + flag + overlay)',
  /booted = true;\s*\n\s*clearError\(\);/.test(js) &&
  /function clearError[\s\S]*?__statusError = false[\s\S]*?paf-dot/.test(js));
check('remedy flag button is copy-only (no new-tab open) with the literal flags address',
  /INSECURE_FLAG_PAGE = 'chrome:\/\/flags\/#unsafely-treat-insecure-origin-as-secure'/.test(js) &&
  /copyTextWithFeedback\(INSECURE_FLAG_PAGE, copyFlag\)/.test(js) &&
  !/window\.open\(INSECURE_FLAG_PAGE/.test(js) &&
  /Copy flag page address/.test(js));
check('remedy offers a site-address copy using location.origin',
  /Copy site address/.test(js) && /window\.location[\s\S]*?\.origin/.test(js));
check('remedy steps are a numbered list inside the single shared scroll body',
  /createElement\('ol'\)/.test(js) &&
  /createElement\('li'\)/.test(js) &&
  /body\.appendChild\(remedy\)/.test(js) &&
  !/card\.appendChild\(remedy\)/.test(js));
check('remedy section shows only for insecure-context errors',
  /not a secure context\/i\.test\(String\(lastErrorFull\)\)/.test(js) &&
  /errorRemedy[\s\S]*?display/.test(js));

if (failures) { console.error(failures + ' FAIL(s)'); process.exit(1); }
console.log('PASS: tappable error badge (short label, popup overlay, copy button, red dot, cleared on load)');
