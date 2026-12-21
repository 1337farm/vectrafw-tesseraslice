// Regression test: the header build stamp renders in the viewer's LOCAL
// timezone, not UTC (CLAIM-1153). /api/version ships commit UTC as
// "YYYY-MM-DD HH:MM UTC"; fmtBuildLocal re-renders it as local wall-clock
// + numeric offset. Unparseable stamps fall through verbatim (never break
// the 3D boot).
//
// Run: node viewer/tests/build_localtime_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// 1. The stamp path formats via fmtBuildLocal, not raw built_utc.
check('stamp renders via fmtBuildLocal(v.built_utc)',
  /fmtBuildLocal\(v\.built_utc\)/.test(js));
check('fmtBuildLocal helper ships in viewer_native.js', /function fmtBuildLocal\(utcStr\)/.test(js));

// 2. Functional: extract fmtBuildLocal and verify local rendering.
const m = js.match(/function fmtBuildLocal\(utcStr\) \{[\s\S]*?\n  \}/);
check('fmtBuildLocal source is extractable for eval', !!m);
if (m) {
  const fmtBuildLocal = new Function(m[0] + '\nreturn fmtBuildLocal;')();
  const d = new Date(Date.UTC(2026, 11, 13, 23, 37)); // server UTC stamp
  const offMin = -d.getTimezoneOffset();
  const sign = offMin >= 0 ? '+' : '-';
  const aa = Math.abs(offMin);
  const pad = (n) => String(n).padStart(2, '0');
  const h24 = d.getHours(), ap = h24 < 12 ? 'AM' : 'PM';
  let h12 = h24 % 12; if (h12 === 0) h12 = 12;
  const want = d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()) + ' ' +
    h12 + ':' + pad(d.getMinutes()) + ' ' + ap +
    ' ' + sign + pad(Math.floor(aa / 60)) + ':' + pad(aa % 60);
  const got = fmtBuildLocal('2026-12-13 23:37 UTC');
  check('UTC stamp renders as local 12-hour wall-clock + offset (' + got + ')', got === want);
  check('stamp carries AM/PM', / (AM|PM) /.test(got));
  const hm = / (\d{1,2}):(\d{2}) (AM|PM) /.exec(got);
  check('stamp hour is 12-hour (1-12)', !!hm && +hm[1] >= 1 && +hm[1] <= 12);
  check('AM/PM matches local hour', !!hm && ((d.getHours() < 12 ? 'AM' : 'PM') === hm[3]));
  check('no 24-hour hour leaks into the stamp', !/ ([2-9]\d):\d{2} /.test(got));
  check('no UTC suffix leaks into the stamp', got.indexOf('UTC') === -1 && got.indexOf('Z') === -1);
  const dIso = new Date(Date.UTC(2026, 11, 21, 2, 33, 13));
  const offIso = -dIso.getTimezoneOffset(), aaIso = Math.abs(offIso);
  const h24Iso = dIso.getHours(), apIso = h24Iso < 12 ? 'AM' : 'PM';
  let h12Iso = h24Iso % 12; if (h12Iso === 0) h12Iso = 12;
  const wantIso = dIso.getFullYear() + '-' + pad(dIso.getMonth() + 1) + '-' + pad(dIso.getDate()) + ' ' +
    h12Iso + ':' + pad(dIso.getMinutes()) + ' ' + apIso +
    ' ' + (offIso >= 0 ? '+' : '-') + pad(Math.floor(aaIso / 60)) + ':' + pad(aaIso % 60);
  const gotIso = fmtBuildLocal('2026-12-21T02:33:13Z');
  check('ISO-8601 UTC stamp renders as local 12-hour wall-clock + offset (' + gotIso + ')', gotIso === wantIso);
  // Fallback: unparseable stamps pass through verbatim (never blank the boot).
  check('unknown stamp passes through', fmtBuildLocal('unknown') === 'unknown');
  check('garbage stamp passes through', fmtBuildLocal('not a date') === 'not a date');
  check('empty stamp passes through', fmtBuildLocal('') === '');
}

if (failures) { console.error('FAILURES: ' + failures); process.exit(1); }
console.log('build_localtime: all checks passed');
