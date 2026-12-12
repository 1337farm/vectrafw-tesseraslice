// Regression test: viewer stage lines render in the LOCAL timezone, not UTC
// (CLAIM-1141). stage3d used new Date().toISOString(), so the log read in
// UTC (trailing Z) while the user sits in another zone.
//
// Run: node viewer/tests/stage_localtime_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// 1. stage3d no longer stamps UTC.
const stageBody = (js.match(/function stage3d\([\s\S]*?\n  \}/) || [''])[0];
check('stage3d stamps via fmtLocal3d, not toISOString',
  /fmtLocal3d\(new Date\(\)\)/.test(stageBody) && !/toISOString/.test(stageBody));
check('fmtLocal3d helper ships in viewer_native.js', /function fmtLocal3d\(d\)/.test(js));

// 2. Functional: extract fmtLocal3d and verify it round-trips local fields.
const m = js.match(/function fmtLocal3d\(d\) \{[\s\S]*?\n  \}/);
check('fmtLocal3d source is extractable for eval', !!m);
if (m) {
  const fmtLocal3d = new Function(m[0] + '\nreturn fmtLocal3d;')();
  const d = new Date(2026, 11, 12, 16, 32, 39, 123); // local wall clock
  const s = fmtLocal3d(d);
  const offMin = -d.getTimezoneOffset();
  const sign = offMin >= 0 ? '+' : '-';
  const aa = Math.abs(offMin);
  const pad = (n) => String(n).padStart(2, '0');
  const want = '2026-12-12 16:32:39.123 ' + sign + pad(Math.floor(aa / 60)) + ':' + pad(aa % 60);
  check('formatter emits local wall-clock + numeric offset (' + s + ')', s === want);
  check('no UTC Z suffix leaks in', s.indexOf('Z') === -1 && s.indexOf('T') === -1);
  // A second zone-independent probe: fields always mirror the Date's getters.
  const now = new Date();
  const s2 = fmtLocal3d(now);
  check('live stamp mirrors local getters',
    s2.indexOf(now.getFullYear() + '-' + pad(now.getMonth() + 1) + '-' + pad(now.getDate())) === 0);
}

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('stage_localtime: all checks passed');
