'use strict';
// CLAIM-1044: no-scroll layouts + reachable resize grips.
// Gallery: the page scrolls as one column (CLAIM-1059 — the page is unlocked
// so tall phone portraits are not trapped in a nested grid scroller),
// columns shrink without forcing horizontal scroll. Editor: frame
// viewport-fit, side panel bounded, zero page scroll. Grips paint above the
// x button so corner/edge grabs start a resize instead of arming delete.
//
// Drives the REAL served pages: CSS assertions on served bytes, node --check
// on every served script element, and the served FIT slice evaluated in vm
// against a stub DOM (fit math, fit application, resize repaint).
// Run: node viewer/tests/shots_noscroll_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_noscroll.png';
// CLAIM-1107: hermetic scratch frame — the suite provisions its own PNG (valid
// signature + IHDR + zlib IDAT + IEND; 160x120 RGB noise, tens of KB so the
// served-bytes assertions hold) so a deleted gallery fixture can no longer red
// the gate. Removed in the finally below along with any mark sidecar.
function writeScratchPngTo(name) {
  var fs = require('fs'), zlib = require('zlib');
  var W = 160, H = 120, rowLen = 1 + W * 3, raw = Buffer.alloc(H * rowLen);
  var seed = 0x9e3779b9, i, y;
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
var PORT = 18246;

// CLAIM-1055: hang hardening shared by the live suites — every request
// carries a per-request timeout (a sick server that accepts and never
// answers used to hang `await httpGet` forever); the spawned server's
// stderr tail prints on ready-failure; a pre-flight probe fails fast on a
// squatted fixed port; proc.kill() runs on every exit path (finally below).
var REQ_TIMEOUT_MS = 5000;
var _srvErrTail = [];
function _rememberStderr(chunk) {
  var parts = String(chunk).split('\n');
  for (var _i = 0; _i < parts.length; _i++) _srvErrTail.push(parts[_i]);
  while (_srvErrTail.length > 20) _srvErrTail.shift();
}
function _dumpStderrTail() {
  if (_srvErrTail.length) {
    console.error('[serve stderr, last ' + _srvErrTail.length + ' lines]');
    console.error(_srvErrTail.join('\n'));
  } else console.error('[serve stderr: empty]');
}
function _squatHint() {
  var pid = '';
  try {
    pid = String(cp.execFileSync('lsof', ['-ti', ':' + PORT],
      { stdio: ['ignore', 'pipe', 'ignore'] })).trim();
  } catch (e) { /* lsof absent or no match — hint stays generic */ }
  return pid ? 'kill ' + pid.split(/\s+/)[0] + '  (lsof -ti :' + PORT + ')'
             : 'lsof -ti :' + PORT + ' | xargs kill';
}
// Pre-flight: if something already answers the fixed port, fail fast with an
// actionable message instead of testing against a stale server.
function _probePortSquatter() {
  return new Promise(function (resolve) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: '/shots/' }, function (res) {
      res.resume();
      resolve(true);
    });
    req.setTimeout(2000, function () { req.destroy(); resolve(false); });
    req.on('error', function () { resolve(false); });
  });
}

var failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}
function httpGet(p) {
  return new Promise(function (resolve, reject) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: p }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b, headers: r.headers }); });
    });
    // CLAIM-1055: per-request timeout — a hung server must reject, never hang.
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

// CLAIM-1059: resolve the FINAL winning declarations for an exact selector
// from the served CSS, honoring the `overflow` shorthand (a later
// `overflow:X` resets both overflow-x and overflow-y to X). This is a real
// cascade check — it catches a later rule re-locking the body that a plain
// substring/regex test would miss (the CLAIM-1057 fool's gold).
function resolveDecls(css, exactSel) {
  var props = {};
  var re = /([^{}]+)\{([^{}]*)\}/g, m;
  while ((m = re.exec(css))) {
    var sels = m[1].split(',');
    var hit = false;
    for (var i = 0; i < sels.length; i++) {
      if (sels[i].trim() === exactSel) { hit = true; break; }
    }
    if (!hit) continue;
    var decls = m[2].split(';');
    for (var j = 0; j < decls.length; j++) {
      var d = decls[j];
      var c = d.indexOf(':');
      if (c < 0) continue;
      var k = d.slice(0, c).trim();
      var v = d.slice(c + 1).trim();
      props[k] = v;
      if (k === 'overflow') { props['overflow-x'] = v; props['overflow-y'] = v; }
    }
  }
  return props;
}

async function main() {
  if (await _probePortSquatter()) {
    console.error('FAIL - port ' + PORT + ' already answers; refusing to test against a stale server.');
    console.error('  fix: ' + _squatHint() + '  then re-run.');
    process.exit(2);
  }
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
    if (!ready) { _dumpStderrTail(); throw new Error('server never came up'); }
    writeScratchPngTo(IMG); // CLAIM-1107: provision the frame before any page reads it
    var gal = await httpGet('/shots/');
    var view = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    check('gallery 200', gal.status === 200);
    check('view 200', view.status === 200);
    var gcss = styleText(gal.text), vcss = styleText(view.text);
    check('same stylesheet on both pages', gcss === vcss && gcss.length > 1000);
    var css = gcss;

    // ---- gallery: page scrolls as one column (CLAIM-1059) ----
    // CLAIM-1044 originally locked the page and inner-scrolled the cards;
    // CLAIM-1057 then said "page scrolls instead" but only lifted the thumb
    // cap, leaving the body locked — a fool's-gold fix the substring tests
    // could not catch. The served cascade is now resolved for real (below)
    // and must leave the page unlocked so tall phone portraits scroll as one
    // column instead of being trapped in a nested grid scroller.
    check('gallery body class', gal.text.indexOf('<body class="shots-gallery">') >= 0);
    var gBody = resolveDecls(css, 'body.shots-gallery');
    check('gallery page is unlocked (height auto, overflow visible)',
      gBody.height === 'auto' && gBody.overflow === 'visible');
    var gApp = resolveDecls(css, 'body.shots-gallery #shots-app');
    check('gallery app does not clip (overflow visible)', gApp.overflow === 'visible');
    var gCards = resolveDecls(css, '#shots-app>.cards');
    check('gallery cards do not inner-scroll (page scrolls instead)',
      gCards['overflow-y'] === 'visible' || gCards.overflow === 'visible');
    check('gallery cards never scroll horizontally',
      gCards['overflow-x'] === 'visible' || gCards.overflow === 'visible');
    check('gallery thumbs cannot force column width',
      /body\.shots-gallery \.thumb\{[^}]*min-width:0[^}]*\}/.test(css));
    check('columns use shrink-proof tracks (no h-scroll at 4 cols)',
      gal.text.indexOf('gridTemplateColumns="repeat("+v+",minmax(0,1fr))"') >= 0 &&
      gal.text.indexOf('gridTemplateColumns="repeat("+v+",1fr)"') < 0);

    // ---- editor: bounded panel, centered fit frame, no page scroll ----
    check('view body class', view.text.indexOf('<body class="shots-view">') >= 0);
    check('review side panel scrolls internally',
      /body\.shots-view \.review-side\{[^}]*overflow-y:auto[^}]*\}/.test(css));
    check('fit frame centers in its column',
      /body\.shots-view \.review-frame \.frame\{[^}]*margin:0 auto[^}]*\}/.test(css));
    check('review app is a locked flex column',
      /body\.shots-view #shots-app\{[^}]*display:flex[^}]*overflow:hidden/.test(css));
    check('grips carry a hit pad and x paints above rect (CLAIM-1070)',
      css.indexOf('.handle::before') >= 0 &&
      css.indexOf('.review-frame .rect{z-index:8}') >= 0 &&
      css.indexOf('.review-frame form.mark-x{z-index:9}') >= 0);
    check('fit hook runs on every frame bind', view.text.indexOf('__shotsFit') >= 0);
    check('resize listener registered once',
      view.text.indexOf('__shotsFitResize') >= 0 &&
      view.text.indexOf('addEventListener("resize"') >= 0);
    check('resize handler debounced (120ms trailing, no scroll-storm thrash)',
      view.text.indexOf('clearTimeout(window.__shotsFitT)') >= 0 &&
      view.text.indexOf('},120);') >= 0);
    var img = await httpGet('/tools/shots/img/' + IMG);
    check('frame PNG served 200', img.status === 200 && img.text.length > 10000);
    check('frame PNG cacheable for a minute (no refetch per hop)',
      (img.headers['cache-control'] || '').indexOf('max-age=60') >= 0 &&
      (img.headers['cache-control'] || '').indexOf('private') >= 0);
    check('gallery HTML stays no-store (marks never stale)',
      (gal.headers['cache-control'] || '').indexOf('no-store') >= 0);

    // ---- base layers: grips above the x button, x above the label;
    // the review-frame override (CLAIM-1070) lifts the x above the rect
    // layer because the x sits inside the rect box and would be untappable.
    function z(sel) {
      var m = css.match(new RegExp(sel + '\\{[^}]*z-index:(\\d+)'));
      return m ? parseInt(m[1], 10) : -1;
    }
    check('grip z-index above x-button z-index', z('\\.handle') > z('\\.mark-x'));
    check('x-button still above label', z('\\.mark-x') > z('\\.lbl'));
    check('coarse x-button keeps a 44px touch target',
      /pointer:coarse\)\{\.mark-x button\{[^}]*width:44px[^}]*\}/.test(css));

    // ---- every served script element still parses ----
    var allBad = 0;
    [gal.text, view.text].forEach(function (page) {
      scriptBlocks(page).forEach(function (src) {
        try { new vm.Script(src, {}); }
        catch (e) { allBad++; console.error('  parse: ' + e.message); }
      });
    });
    check('all served script elements parse (vm.Script)', allBad === 0);

    // ---- FIT slice: pure fit-size math ----
    var fitm = view.text.match(/\/\*__FIT_BEGIN__\*\/([\s\S]*?)\/\*__FIT_END__\*\//);
    check('served page ships the FIT slice', !!fitm);
    if (!fitm) throw new Error('no FIT slice to drive');
    var fsm = fitm[1].match(/window\.__shotsFitSize=function\(dw,dh,aw,ah\)\{[^}]*\}/);
    check('fit-size function extracts cleanly', !!fsm);
    var cases = [
      [960, 540, 800, 600, 800],
      [960, 540, 2000, 400, 711],
      [960, 540, 300, 800, 300],
      [960, 540, 50, 50, 120],
      [960, 540, 0, 0, 960]
    ];
    var mathOk = true;
    // re-run with a window object present
    var sb2 = { window: {}, console: console };
    vm.createContext(sb2);
    vm.runInContext(fitm[1], sb2);
    cases.forEach(function (c) {
      var got = sb2.window.__shotsFitSize(c[0], c[1], c[2], c[3]);
      if (got !== c[4]) {
        mathOk = false;
        console.error('  fitSize(' + c.slice(0, 4) + ')=' + got + ' want ' + c[4]);
      }
    });
    check('fit-size math pins width/height-bound/floor cases', mathOk);

    // ---- FIT slice: DOM application (frame shrink + panel bound) ----
    function mkEl(attrs) {
      return {
        attrs: attrs || {}, style: {},
        getAttribute: function (k) { return this.attrs[k]; },
        getBoundingClientRect: function () { return { top: 0, left: 0, width: 0, height: 0 }; },
        querySelector: function () { return null; },
        querySelectorAll: function () { return []; }
      };
    }
    var frame = mkEl({ 'data-w': '960', 'data-h': '540', 'data-s': '0.5' });
    frame.parentNode = { clientWidth: 1000 };
    frame.getBoundingClientRect = function () { return { top: 200, left: 0, width: 960, height: 540 }; };
    var side = mkEl({});
    side.getBoundingClientRect = function () { return { top: 400, left: 0, width: 340, height: 300 }; };
    var sb3 = {
      window: { innerHeight: 700, console: console },
      document: {
        getElementById: function (id) { return id === 'shot-frame' ? frame : null; },
        querySelector: function (sel) { return sel === '.review-side' ? side : null; },
        querySelectorAll: function () { return []; }
      },
      Math: Math, parseInt: parseInt,
      setTimeout: setTimeout, clearTimeout: clearTimeout, console: console
    };
    vm.createContext(sb3);
    vm.runInContext(fitm[1], sb3);
    var w = sb3.window.__shotsFit();
    check('fit shrinks frame to viewport height (867px)',
      w === 867 && frame.style.width === '867px');
    check('fit bounds side panel below the fold (290px)',
      side.style.maxHeight === '290px');

    // ---- FIT slice: resize repaint tracks the live scale ----
    var r2 = mkEl({});
    var l2 = mkEl({});
    var xf = mkEl({});
    xf.querySelector = function () { return { value: '3' }; };
    var eb2 = mkEl({ 'data-edit-open': '3' });
    var ef = {
      querySelector: function (sel) {
        var vals = { 'input[name=id]': '3', 'input[name=x0]': '100', 'input[name=y0]': '50',
                     'input[name=x1]': '300', 'input[name=y1]': '150', 'input[name=text]': 't' };
        return vals[sel] === undefined ? null : { value: vals[sel] };
      }
    };
    var frameB = mkEl({ 'data-w': '960', 'data-h': '540', 'data-s': '0.5' });
    frameB.getBoundingClientRect = function () { return { top: 0, left: 0, width: 480, height: 270 }; };
    frameB.querySelector = function (sel) {
      if (sel === '.rect[data-id=3]' || sel === '.rect[data-id="3"]' || sel === ".rect[data-id='3']") return r2;
      if (sel === '.lbl[data-lbl=3]' || sel === '.lbl[data-lbl="3"]' || sel === ".lbl[data-lbl='3']") return l2;
      return null;
    };
    frameB.querySelectorAll = function (sel) {
      if (sel === 'form.mark-x') return [xf];
      if (sel === 'button.mark-edit-open') return [eb2];
      return [];
    };
    var sb4 = {
      window: { innerHeight: 800 },
      document: {
        getElementById: function () { return frameB; },
        querySelector: function () { return null; },
        querySelectorAll: function (sel) { return sel === 'form[data-edit]' ? [ef] : []; }
      },
      Math: Math, parseInt: parseInt, String: String,
      setTimeout: setTimeout, clearTimeout: clearTimeout, console: console
    };
    vm.createContext(sb4);
    vm.runInContext(fitm[1], sb4);
    sb4.window.__shotsRepaintAll();
    check('repaint tracks live scale (rect 100x50@0.5)',
      r2.style.left === '50px' && r2.style.top === '25px' &&
      r2.style.width === '100px' && r2.style.height === '50px');
    check('repaint moves label, x-button and pencil with the rect',
      l2.style.left === '52px' && l2.style.top === '27px' &&
      xf.style.left === '136px' && xf.style.top === '27px' &&
      eb2.style.left === '122px' && eb2.style.top === '27px');
  } finally {
    try { proc.kill(); } catch (e) { /* already dead or never spawned */ }
    removeScratchPng(); // CLAIM-1107: hermetic frame + sidecar leave no trace
  }
}

main().then(function () {
  if (failures) process.exit(1);
  console.log('PASS: shots no-scroll layouts + reachable grips (CLAIM-1044)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
