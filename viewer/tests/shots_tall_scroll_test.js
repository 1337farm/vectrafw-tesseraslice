'use strict';
// CLAIM-1118: tall-frame view page traps touch scroll on the photo.
// 20906.jpg (1080x2376 portrait) left touch users with no scroll origin:
// #shot-frame carried touch-action:none plus an unconditional draw-armed
// class, while the page itself is locked (overflow:hidden by design).
// The frame/img base is now pan-y pinch-zoom (vertical scrolls reach the
// grid scroller) with a Lock toggle restoring none for annotation; coarse
// pointers start locked, fine pointers stay unlocked.
//
// Live: spawns the real server, fetches the view page for a tall portrait
// scratch frame, and asserts the served cascade + markup + script parse.
// Run: node viewer/tests/shots_tall_scroll_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_tall_scroll.png';
// Tall portrait scratch frame (120x960) mirroring 20906.jpg's orientation.
function writeScratchPngTo(name) {
  var fs = require('fs'), zlib = require('zlib');
  var W = 120, H = 960, rowLen = 1 + W * 3, raw = Buffer.alloc(H * rowLen);
  var seed = 0x51ab3f29, i, y;
  for (i = 0; i < raw.length; i++) {
    seed = (seed * 1103515245 + 12345) & 0x7fffffff;
    raw[i] = (seed >> 16) & 0xff;
  }
  for (y = 0; y < H; y++) raw[y * rowLen] = 0;
  var T = [];
  for (i = 0; i < 256; i++) {
    var c = i, k;
    for (k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    T[i] = c >>> 0;
  }
  function crc32(buf) {
    var cd = 0xffffffff, j;
    for (j = 0; j < buf.length; j++) cd = T[(cd ^ buf[j]) & 0xff] ^ (cd >>> 8);
    return (cd ^ 0xffffffff) >>> 0;
  }
  function chunk(type, data) {
    var len = Buffer.alloc(4); len.writeUInt32BE(data.length, 0);
    var body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
    var crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(body), 0);
    return Buffer.concat([len, body, crc]);
  }
  var ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(W, 0); ihdr.writeUInt32BE(H, 4);
  ihdr[8] = 8; ihdr[9] = 2;
  var png = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(raw)),
    chunk('IEND', Buffer.alloc(0))
  ]);
  fs.writeFileSync(path.join(IMG_DIR, name), png);
}
function removeScratchPng() {
  var fs = require('fs');
  try {
    if (fs.existsSync(path.join(IMG_DIR, IMG))) fs.unlinkSync(path.join(IMG_DIR, IMG));
    var sc = path.join(NOTES_DIR, IMG + '.json');
    if (fs.existsSync(sc)) fs.unlinkSync(sc);
  } catch (e) { /* best effort */ }
}
var PORT = 18247;

var REQ_TIMEOUT_MS = 5000;
var _srvErrTail = [];
function _rememberStderr(chunk) {
  var parts = String(chunk).split('\n');
  for (var _i = 0; _i < parts.length; _i++) _srvErrTail.push(parts[_i]);
  while (_srvErrTail.length > 20) _srvErrTail.shift();
}
function httpGet(p) {
  return new Promise(function (resolve, reject) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: p }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b }); });
    });
    req.setTimeout(REQ_TIMEOUT_MS, function () {
      req.destroy(new Error('httpGet timeout after ' + REQ_TIMEOUT_MS +
        'ms: GET ' + p + ' (port ' + PORT + ')'));
    });
    req.on('error', reject);
  });
}
function scriptBlocks(html) {
  var out = [], pos = 0;
  while (true) {
    var a = html.indexOf('<script>', pos);
    if (a < 0) break;
    var b = html.indexOf('</script>', a);
    if (b < 0) break;
    out.push(html.slice(a + 8, b));
    pos = b + 9;
  }
  return out;
}
function styleText(html) {
  var m = html.match(/<style>([\s\S]*?)<\/style>/);
  return m ? m[1] : '';
}
// Final winning declarations for an exact selector (later rule wins).
function resolveDecls(css, exactSel) {
  var props = {};
  var re = /([^{}]+)\{([^{}]*)\}/g, m;
  while ((m = re.exec(css))) {
    var sels = m[1].split(','), hit = false;
    for (var i = 0; i < sels.length; i++) {
      if (sels[i].trim() === exactSel) { hit = true; break; }
    }
    if (!hit) continue;
    var decls = m[2].split(';');
    for (var j = 0; j < decls.length; j++) {
      var d = decls[j], c = d.indexOf(':');
      if (c < 0) continue;
      props[d.slice(0, c).trim()] = d.slice(c + 1).trim();
    }
  }
  return props;
}

var failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

async function main() {
  var proc = cp.spawn('python3', [SERVE, '--port', String(PORT)], { cwd: REPO });
  if (proc.stderr) proc.stderr.on('data', _rememberStderr);
  var ready = false;
  try {
    var t0 = Date.now();
    while (Date.now() - t0 < 15000) {
      try {
        var h = await httpGet('/shots/');
        if (h.status === 200) { ready = true; break; }
      } catch (e) { /* not up yet */ }
      await new Promise(function (r) { setTimeout(r, 200); });
    }
    check('review server answers on temp port', ready);
    if (!ready) throw new Error('server never came up: ' + _srvErrTail.join('\n'));
    writeScratchPngTo(IMG);
    var view = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    check('tall-frame view 200', view.status === 200);
    var css = styleText(view.text);

    // Base frame/img allow vertical touch scroll (the fix); draw-armed
    // restores none; marks keep none for precise drag/resize.
    check('base frame pans vertically (scroll reaches the grid)',
      resolveDecls(css, '#shot-frame')['touch-action'] === 'pan-y pinch-zoom');
    check('base frame image pans vertically',
      resolveDecls(css, '#shot-frame img')['touch-action'] === 'pan-y pinch-zoom');
    check('draw-armed frame still disables touch scroll',
      resolveDecls(css, '#shot-frame.draw-armed')['touch-action'] === 'none');
    check('draw-armed image still disables touch scroll + crosshair',
      resolveDecls(css, '#shot-frame.draw-armed img')['touch-action'] === 'none' &&
      (resolveDecls(css, '#shot-frame.draw-armed img').cursor || '') === 'crosshair');
    check('rect bodies keep touch-action none (precise move)',
      resolveDecls(css, '.rect')['touch-action'] === 'none');
    check('grips keep touch-action none (precise resize)',
      resolveDecls(css, '.handle')['touch-action'] === 'none');
    check('unlocked frame disables touch scroll for annotation',
      resolveDecls(css, '#shot-frame:not(.locked)')['touch-action'] === 'none');
    check('locked frame pans vertically',
      resolveDecls(css, '#shot-frame.locked')['touch-action'] === 'pan-y');

    // Lock toggle: present in the sheet head, wired to the frame class.
    check('Lock toggle button in sheet head',
      view.text.indexOf('id=lock-toggle') >= 0 &&
      view.text.indexOf('aria-pressed') >= 0 &&
      view.text.indexOf('Lock: off') >= 0 &&
      view.text.indexOf('Lock: on') >= 0);
    check('toggle sits before the frame delete form',
      view.text.indexOf('id=lock-toggle') < view.text.indexOf('<form class=frame-del'));
    check('lock-mode setter + reader shipped',
      view.text.indexOf('__shotsLockSet') >= 0 &&
      view.text.indexOf('__shotsLocked') >= 0);
    check('coarse pointers start locked, fine pointers stay unlocked',
      view.text.indexOf('(pointer:coarse)') >= 0 &&
      view.text.indexOf('(pointer:fine)') >= 0 &&
      view.text.indexOf('__shotsLockSet(coarse&&!fine)') >= 0);
    check('touch help names the Lock toggle',
      view.text.indexOf('tap Lock in the Marks bar below the picture to unlock and annotate') >= 0);
    check('desktop keeps the bounded contained marks list',
      view.text.indexOf('body.shots-view .table-wrap{overflow-y:auto;max-height:38vh;') >= 0);
    check('phones unbind the marks list into the single scrolling column',
      view.text.indexOf('@media(max-width:720px){body.shots-view .table-wrap{max-height:none;') >= 0 &&
      view.text.indexOf('overflow:visible;overscroll-behavior:auto') >= 0);
    check('phone text entries floor at 16px so focus never force-zooms',
      view.text.indexOf('body.shots-gallery .shots-toolbar input[type=search],' +
        'body.shots-view .shots-toolbar input[type=search],') >= 0 &&
      view.text.indexOf('body.shots-view #mark-editor-text,') >= 0 &&
      view.text.indexOf('body.shots-view #frame-caption{font-size:16px}') >= 0);

    // No JS syntax regressions in any served script element.
    var bad = 0;
    scriptBlocks(view.text).forEach(function (src) {
      try { new vm.Script(src, {}); }
      catch (e) { bad++; console.error('  parse: ' + e.message); }
    });
    check('all served view script elements parse (vm.Script)', bad === 0);
  } finally {
    try { proc.kill(); } catch (e) { /* already dead or never spawned */ }
    removeScratchPng();
  }
}

main().then(function () {
  if (failures) process.exit(1);
  console.log('PASS: tall-frame touch scroll + Lock toggle (CLAIM-1118/1123)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
