// Regression test: native viewer failures show a SHORT badge label and reveal
// the full error only on tap (CLAIM-990). The long diagnosis strings must not
// sit in the badge by default, every native failure path routes through
// showError (which also paints #paf-dot red), and a later successful model
// load clears the error state.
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
check('tapping the badge toggles short/full text',
  /addEventListener\('click'/.test(js) && /errorExpanded \? lastErrorFull : lastErrorShort/.test(js));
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
check('successful model load clears the error state (dot + flag)',
  /booted = true;\s*\n\s*clearError\(\);/.test(js) &&
  /function clearError[\s\S]*?__statusError = false[\s\S]*?paf-dot/.test(js));

if (failures) { console.error(failures + ' FAIL(s)'); process.exit(1); }
console.log('PASS: tappable error badge (short label, full text on tap, red dot, cleared on load)');
