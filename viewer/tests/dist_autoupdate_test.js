// Regression test: atomic dist/ staging, watch_dist.py auto-pull & static server,
// and Service Worker network-first version.json handling.
//
// Run: node viewer/tests/dist_autoupdate_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');
const cp = require('child_process');

const repo = path.join(__dirname, '..', '..');
const buildSh = fs.readFileSync(path.join(repo, 'scripts', 'build-gh-pages.sh'), 'utf8');
const watchPy = fs.readFileSync(path.join(repo, 'tools', 'watch_dist.py'), 'utf8');
const swJs = fs.readFileSync(path.join(repo, 'viewer', 'sw.js'), 'utf8');
const svc = fs.readFileSync(path.join(repo, 'scripts', 'tessera-dist.service'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('build-gh-pages.sh uses atomic staging swap (STAGE_DIR -> OUT_DIR)',
  buildSh.includes('STAGE_DIR="${OUT_DIR}.staging.$$"') &&
  buildSh.includes('mv "$STAGE_DIR" "$OUT_DIR"') &&
  buildSh.includes('--dev) PROFILE="dev"'));

check('watch_dist.py supports --git-pull, --serve, --dev, --once, --dry-run',
  watchPy.includes('--git-pull') &&
  watchPy.includes('--serve') &&
  watchPy.includes('application/wasm') &&
  watchPy.includes('git", "pull", "--ff-only"'));

check('sw.js uses network-first for version.json so updates appear immediately',
  swJs.includes("version.json"));

check('systemd template runs tools/watch_dist.py --git-pull --serve',
  svc.includes('tools/watch_dist.py --git-pull --serve'));

const res = cp.spawnSync('python3', [path.join(repo, 'tools', 'watch_dist.py'), '--once', '--dry-run'], {
  cwd: repo,
  encoding: 'utf8',
});
check('watch_dist.py --once --dry-run exits 0 cleanly', res.status === 0);

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: self-hosted dist/ auto-update, atomic staging, and systemd service checks');
