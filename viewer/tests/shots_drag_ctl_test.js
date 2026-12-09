'use strict';
// CLAIM-1041: unified review pointer controller — draw + move + resize in
// one frame-level gesture handler with live overlay + live row pixels and
// a single save POST on release. No page reloads on any path.
//
// Drives the served controller block in vm against a stub DOM:
//   se-grip resize -> hidden inputs + overlay + row + x-button move live,
//     update POST carries the new natural geometry, truth echo re-patches;
//   rect-body move -> same live path with clamped translation;
//   empty-frame drag -> draw-form fill + rectbox create, ghost removed;
//   tiny drags -> ignored; pointercancel on a draw -> ghost gone, no POST;
//   shrunk frame (rendered width < nominal) -> live scale maps right.
// Run: node viewer/tests/shots_drag_ctl_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_drag.png';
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
var PORT = 18244;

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

// ---------- stub DOM (comma selectors, per-node listener recording) ----------
function matchSimple(el, sel) {
  var tagMatch = sel.match(/^([a-zA-Z][a-zA-Z0-9]*)/);
  if (tagMatch && el.tagName !== tagMatch[1].toUpperCase()) return false;
  var re = /([#.])([A-Za-z0-9_-]+)|\[([A-Za-z0-9_-]+)(?:=([^\]]*))?\]/g, m;
  while ((m = re.exec(sel))) {
    if (m[1] === '#') { if ((el.attrs || {}).id !== m[2]) return false; }
    else if (m[1] === '.') {
      if ((' ' + (el.className || '') + ' ').indexOf(' ' + m[2] + ' ') < 0) return false;
    } else {
      // (CLAIM-1079) fall back to the JS property: served code builds hidden
      // inputs via i.name/i.value assignments (reflected to attributes in a
      // real DOM, but the stub mock only records setAttribute calls).
      var v = (el.attrs || {})[m[3]];
      if (v === undefined) v = el[m[3]];
      if (v === undefined) return false;
      if (m[4] !== undefined) { var want = m[4]; if (want.length >= 2 && ((want[0] === '"' && want[want.length-1] === '"') || (want[0] === "'" && want[want.length-1] === "'"))) want = want.slice(1, -1); if (String(v) !== want) return false; }
    }
  }
  return true;
}
function matchAny(el, sel) {
  var parts = sel.split(',');
  for (var i = 0; i < parts.length; i++) {
    if (matchSimple(el, parts[i].trim())) return true;
  }
  return false;
}
function descWalk(el, sel, out, first) {
  var kids = el.children || [];
  for (var i = 0; i < kids.length; i++) {
    if (matchAny(kids[i], sel)) {
      out.push(kids[i]);
      if (first) return true;
    }
    if (descWalk(kids[i], sel, out, first) && first) return true;
  }
  return false;
}
function queryAllFrom(root, sel, first) {
  var space = sel.indexOf(' ');
  if (space > 0) {
    var anc = sel.slice(0, space), desc = sel.slice(space + 1);
    var cands = [];
    if (matchAny(root, desc)) cands.push(root);
    descWalk(root, desc, cands, false);
    var out = [];
    for (var i = 0; i < cands.length; i++) {
      var n = cands[i].parentNode;
      while (n) {
        if (matchAny(n, anc)) { out.push(cands[i]); if (first) return out; break; }
        n = n.parentNode;
      }
    }
    return out;
  }
  var res = [];
  if (matchAny(root, sel)) res.push(root);
  descWalk(root, sel, res, first);
  return res;
}
function El(tag) {
  var el = {
    tagName: String(tag).toUpperCase(), attrs: {}, children: [],
    parentNode: null, style: {}, className: '', textContent: '',
    value: '', _on: {},
    setAttribute: function (k, v) { this.attrs[String(k)] = String(v); },
    getAttribute: function (k) {
      var v = this.attrs[String(k)];
      return v === undefined ? null : v;
    },
    appendChild: function (c) { c.parentNode = this; this.children.push(c); return c; },
    removeChild: function (c) {
      var i = this.children.indexOf(c);
      if (i < 0) throw new Error('not a child');
      this.children.splice(i, 1); c.parentNode = null; return c;
    },
    querySelector: function (sel) { return queryAllFrom(this, sel, true)[0] || null; },
    querySelectorAll: function (sel) { return queryAllFrom(this, sel, false); },
    closest: function (sel) {
      var n = this;
      while (n) { if (matchAny(n, sel)) return n; n = n.parentNode; }
      return null;
    },
    addEventListener: function (t, fn) { (this._on[t] = this._on[t] || []).push(fn); },
    getBoundingClientRect: function () { return { left: 0, top: 0, width: 0, height: 0 }; },
    classList: { add: function () {}, remove: function () {}, contains: function () { return false; } }
  };
  return el;
}
function makeInput(name, value) {
  var el = El('input');
  el.setAttribute('name', name);
  el.name = name; el.value = String(value);
  return el;
}
function FakeFormData(form) {
  this.fields = {};
  var ins = form.querySelectorAll('input');
  for (var i = 0; i < ins.length; i++) this.fields[ins[i].name] = ins[i].value;
}
function httpGet(p) {
  return new Promise(function (resolve, reject) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: p }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b }); });
    });
    // CLAIM-1055: per-request timeout — a hung server must reject, never hang.
    req.setTimeout(REQ_TIMEOUT_MS, function () {
      req.destroy(new Error('httpGet timeout after ' + REQ_TIMEOUT_MS +
        'ms: GET ' + p + ' (port ' + PORT + ')'));
    });
    req.on('error', reject);
  });
}
function tick() { return new Promise(function (r) { setTimeout(r, 15); }); }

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
    var view = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    check('review page 200', view.status === 200);

    var blocks = [], pos = 0;
    while (true) {
      var a = view.text.indexOf('<script>', pos);
      if (a < 0) break;
      var b = view.text.indexOf('</script>', a);
      if (b < 0) break;
      blocks.push(view.text.slice(a + 8, b));
      pos = b + 9;
    }
    var live = null, ctl = null, sel = null;
    for (var i = 0; i < blocks.length; i++) {
      if (blocks[i].indexOf('__shotsLiveCreate=function') >= 0) live = blocks[i];
      if (blocks[i].indexOf('__shotsMarks') >= 0) ctl = blocks[i];
      if (blocks[i].indexOf('__shotsSelect') >= 0) sel = blocks[i];
    }
    check('served page ships the live block', live !== null);
    check('served page ships exactly one unified controller', ctl !== null);
    check('served page ships the tap-select block', sel !== null);

    // ---- stub DOM: one mark, natural (20,20)-(100,60), display scale 0.5 ----
    var body = El('body');
    var h2 = El('h2'); h2.textContent = 'Marks (1)'; body.appendChild(h2);
    var frame = El('div');
    frame.setAttribute('id', 'shot-frame');
    frame.setAttribute('data-s', '0.5');
    frame.setAttribute('data-w', '200');
    frame.setAttribute('data-h', '100');
    var box = { left: 0, top: 0, width: 100, height: 50 };
    frame.getBoundingClientRect = function () { return box; };
    body.appendChild(frame);
    var pic = El('img'); pic.setAttribute('id', 'shot-img'); frame.appendChild(pic);
    var rect = El('div'); rect.className = 'rect';
    rect.setAttribute('data-id', '1');
    rect.style.left = '10px'; rect.style.top = '10px';
    rect.style.width = '40px'; rect.style.height = '20px';
    frame.appendChild(rect);
    ['nw', 'n', 'ne', 'e', 'se', 's', 'sw', 'w'].forEach(function (dd) {
      var g = El('span'); g.className = 'handle';
      g.setAttribute('data-h', dd); g.setAttribute('data-id', '1');
      rect.appendChild(g);
    });
    var lbl = El('div'); lbl.className = 'lbl';
    lbl.setAttribute('data-lbl', '1'); lbl.textContent = '#1';
    lbl.style.left = '12px'; lbl.style.top = '12px';
    frame.appendChild(lbl);
    var xf = El('form'); xf.className = 'mark-x';
    xf.appendChild(makeInput('img', IMG));
    xf.appendChild(makeInput('kind', 'delete'));
    xf.appendChild(makeInput('id', '1'));
    xf.style.left = '36px'; xf.style.top = '12px';
    frame.appendChild(xf);
    // CLAIM-1120: marks live in .mark-cards as article.mark-card cards — the
    // edit form keeps the hidden geometry inputs, the readout is the
    // card's .mark-geom span (no table td, no pencil button).
    var mc = El('div'); mc.className = 'mark-cards'; body.appendChild(mc);
    var card = El('article'); card.className = 'mark-card';
    card.setAttribute('id', 'mark-1');
    card.setAttribute('data-id', '1');
    card.setAttribute('data-w', '200');
    card.setAttribute('data-h', '100');
    mc.appendChild(card);
    var cmain = El('div'); cmain.className = 'mark-card-main'; card.appendChild(cmain);
    var mid = El('span'); mid.textContent = '#1 rect'; cmain.appendChild(mid);
    var gm = El('span'); gm.className = 'mark-geom';
    gm.textContent = '(20,20)-(100,60) px'; cmain.appendChild(gm);
    var cside = El('div'); cside.className = 'mark-card-side'; card.appendChild(cside);
    var ef = El('form'); ef.setAttribute('data-edit', '1');
    ef.appendChild(makeInput('img', IMG));
    ef.appendChild(makeInput('kind', 'update'));
    ef.appendChild(makeInput('id', '1'));
    ef.appendChild(makeInput('x0', '20'));
    ef.appendChild(makeInput('y0', '20'));
    ef.appendChild(makeInput('x1', '100'));
    ef.appendChild(makeInput('y1', '60'));
    var ta0 = El('textarea'); ta0.name = 'text'; ta0.value = 't0'; ef.appendChild(ta0);
    cside.appendChild(ef);
    var cmt = El('textarea'); cmt.setAttribute('id', 'cmt-text'); cmt.value = 'note!';
    body.appendChild(cmt);
    var draw = El('form'); draw.setAttribute('id', 'draw-form');
    draw.appendChild(makeInput('img', IMG));
    draw.appendChild(makeInput('kind', 'rectbox'));
    var dx0 = makeInput('x0', ''); dx0.setAttribute('id', 'draw-x0'); draw.appendChild(dx0);
    var dy0 = makeInput('y0', ''); dy0.setAttribute('id', 'draw-y0'); draw.appendChild(dy0);
    var dx1 = makeInput('x1', ''); dx1.setAttribute('id', 'draw-x1'); draw.appendChild(dx1);
    var dy1 = makeInput('y1', ''); dy1.setAttribute('id', 'draw-y1'); draw.appendChild(dy1);
    var dtx = makeInput('text', ''); dtx.setAttribute('id', 'draw-text'); draw.appendChild(dtx);
    body.appendChild(draw);
    function byId(id) {
      var found = null;
      (function walk(n) {
        if ((n.attrs || {}).id === id) { found = n; return; }
        for (var k = 0; k < (n.children || []).length && !found; k++) walk(n.children[k]);
      })(body);
      return found;
    }
    var docHandlers = {};
    var doc = {
      createElement: El,
      createTextNode: function (t) { var e = El('span'); e.textContent = String(t); return e; },
      getElementById: byId,
      querySelector: function (sel) { return queryAllFrom(body, sel, true)[0] || null; },
      querySelectorAll: function (sel) { return queryAllFrom(body, sel, false); },
      addEventListener: function (t, fn) { (docHandlers[t] = docHandlers[t] || []).push(fn); },
      body: body
    };
    var posts = [], reloads = 0;
    function P(o) { return Promise.resolve({ json: function () { return Promise.resolve(o); } }); }
    var sandbox = {
      document: doc,
      fetch: function (url, opts) {
        opts = opts || {};
        url = url || "/shots/annotate";
        var method = (opts.method || 'GET').toUpperCase();
        if (url.indexOf('/shots/annotate') >= 0 && method === 'POST') {
          var f = {};
          var fd = opts.body;
          for (var k in fd.fields) f[k] = fd.fields[k];
          posts.push({ kind: f.kind, f: f });
          if (f.kind === 'update') {
            return P({ ok: true, id: +f.id, text: f.text,
              geom: { x0: +f.x0, y0: +f.y0, x1: +f.x1, y1: +f.y1 } });
          }
          if (f.kind === 'rectbox') {
            return P({ ok: true, id: 7, x0: +f.x0, y0: +f.y0,
              x1: +f.x1, y1: +f.y1, text: f.text || '' });
          }
          return P({ ok: true });
        }
        return P({ notes: [] });
      },
      FormData: FakeFormData,
      location: { href: '', reload: function () { reloads++; } },
      console: console,
      setTimeout: setTimeout,
      clearTimeout: clearTimeout,
      URL: URL
    };
    sandbox.window = sandbox;
    vm.createContext(sandbox);
    vm.runInContext(live, sandbox, { filename: 'shots-live.js' });
    vm.runInContext(ctl, sandbox, { filename: 'shots-ctl.js' });
    if (sel) vm.runInContext(sel, sandbox, { filename: 'shots-sel.js' });
    check('controller evaluates without throwing', true);

    function fire(node, type, ev) {
      var hs = (node === 'doc' ? docHandlers : node._on)[type] || [];
      ev = ev || {};
      if (!ev.preventDefault) ev.preventDefault = function () {};
      for (var i = 0; i < hs.length; i++) hs[i](ev);
    }
    function cur() {
      function v(n) { return parseInt(ef.querySelector('input[name=' + n + ']').value, 10); }
      return { x0: v('x0'), y0: v('y0'), x1: v('x1'), y1: v('y1') };
    }
    function pxCells() { return gm.textContent; }
    function noIdRects() {
      return frame.querySelectorAll('.rect').filter(function (e) {
        return e.getAttribute('data-id') === null;
      });
    }
    function seGrip() { return frame.querySelector('.handle[data-h=se]'); }

    // ---- leg 1: se resize grows live, saves once on release ----
    var g0 = cur();
    fire(frame, 'pointerdown', { target: seGrip(), clientX: 50, clientY: 30, button: 0, pointerId: 1 });
    fire('doc', 'pointermove', { target: frame, clientX: 60, clientY: 40 });
    var g1 = cur();
    check('resize updates hidden geometry live during the drag',
      g1.x1 === g0.x1 + 20 && g1.y1 === g0.y1 + 20 && g1.x0 === g0.x0 && g1.y0 === g0.y0);
    check('overlay repaints live during the drag',
      rect.style.width === '50px' && rect.style.height === '30px');
    check('row pixels readout follows the drag live',
      pxCells() === '(20,20)-(120,80) px');
    check('x button tracks the rect live during the drag',
      xf.style.left === '46px' && xf.style.top === '12px');
    var nPost = posts.length;
    fire('doc', 'pointerup', { target: frame, clientX: 60, clientY: 40 });
    await tick(); await tick();
    check('resize POSTs one update with the new natural geometry on release',
      posts.length === nPost + 1 && posts[posts.length - 1].kind === 'update' &&
      +posts[posts.length - 1].f.x1 === 120 && +posts[posts.length - 1].f.y1 === 80);

    // ---- leg 2: body move translates, clamped to the frame ----
    var h0 = cur();
    fire(frame, 'pointerdown', { target: rect, clientX: 30, clientY: 20, button: 0, pointerId: 2 });
    fire('doc', 'pointermove', { target: frame, clientX: 26, clientY: 16 });
    var h1 = cur();
    check('move translates the rect live (clamped)',
      h1.x0 === h0.x0 - 8 && h1.y0 === h0.y0 - 8 &&
      h1.x1 === h0.x1 - 8 && h1.y1 === h0.y1 - 8);
    fire('doc', 'pointerup', { target: frame, clientX: 26, clientY: 16 });
    await tick(); await tick();
    var last = posts[posts.length - 1];
    check('move POSTs the translated geometry',
      last.kind === 'update' && +last.f.x0 === h0.x0 - 8 && +last.f.y0 === h0.y0 - 8);

    // ---- leg 3: empty-frame drag draws a new rect via rectbox ----
    nPost = posts.length;
    fire(frame, 'pointerdown', { target: pic, clientX: 5, clientY: 5, button: 0, pointerId: 3 });
    fire('doc', 'pointermove', { target: frame, clientX: 45, clientY: 35 });
    check('draw shows a ghost while dragging', noIdRects().length === 1);
    fire('doc', 'pointerup', { target: frame, clientX: 45, clientY: 35 });
    await tick(); await tick();
    check('draw fills the rectbox form in natural px with the note text',
      String(dx0.value) === '10' && String(dy0.value) === '10' &&
      String(dx1.value) === '90' && String(dy1.value) === '70' && dtx.value === 'note!');
    check('draw POSTs one rectbox create',
      posts.length === nPost + 1 && posts[posts.length - 1].kind === 'rectbox');
    check('ghost is removed and the truth rect renders',
      noIdRects().length === 0 &&
      frame.querySelector('.rect[data-id=7]') !== null &&
      doc.querySelector('form[data-edit=7]') !== null);

    // ---- leg 4: tiny draw is ignored, no POST ----
    nPost = posts.length;
    fire(frame, 'pointerdown', { target: pic, clientX: 5, clientY: 5, button: 0, pointerId: 4 });
    fire('doc', 'pointermove', { target: frame, clientX: 7, clientY: 6 });
    fire('doc', 'pointerup', { target: frame, clientX: 7, clientY: 6 });
    await tick();
    check('tiny draw saves nothing and leaves no ghost',
      posts.length === nPost && noIdRects().length === 0);

    // ---- leg 5: cancel on a move still persists (best effort, no reload) ----
    var k0 = cur();
    nPost = posts.length;
    fire(frame, 'pointerdown', { target: rect, clientX: 30, clientY: 20, button: 0, pointerId: 5 });
    fire('doc', 'pointermove', { target: frame, clientX: 34, clientY: 22 });
    fire('doc', 'pointercancel', {});
    await tick(); await tick();
    check('cancel after movement saves the live geometry',
      posts.length === nPost + 1 && posts[posts.length - 1].kind === 'update' &&
      +posts[posts.length - 1].f.x0 === k0.x0 + 8);

    // ---- leg 6: shrunk frame (rendered 50px of 200 natural) maps right ----
    box.width = 50; box.height = 25;
    var m0 = cur();
    fire(frame, 'pointerdown', { target: seGrip(), clientX: 50, clientY: 30, button: 0, pointerId: 6 });
    fire('doc', 'pointermove', { target: frame, clientX: 60, clientY: 40 });
    var m1 = cur();
    check('shrunk-frame resize maps display px through the live scale (clamped)',
      m1.x1 === 200 && m1.y1 === 100 && m1.x0 === m0.x0 && m1.y0 === m0.y0);
    fire('doc', 'pointerup', { target: frame, clientX: 60, clientY: 40 });
    await tick(); await tick();
    var last2 = posts[posts.length - 1];
    check('shrunk-frame save POSTs clamped natural geometry',
      last2.kind === 'update' && +last2.f.x1 === 200 && +last2.f.y1 === 100);

    check('no full-page reload happened during any gesture', reloads === 0);
    check('page never navigated away', sandbox.location.href === '');

    // ---- leg 7 (CLAIM-1043): SPA swap replaces the frame node; the
    // controller must rebind to the live node instead of holding the
    // detached one. Re-running the served block models swapDoc's
    // script re-execution. Touch sends no button prop at all. ----
    body.removeChild(frame);
    var frame2 = El('div');
    frame2.setAttribute('id', 'shot-frame');
    frame2.setAttribute('data-s', '0.5');
    frame2.setAttribute('data-w', '200');
    frame2.setAttribute('data-h', '100');
    var box2 = { left: 0, top: 0, width: 100, height: 50 };
    frame2.getBoundingClientRect = function () { return box2; };
    body.appendChild(frame2);
    var grip2 = El('span'); grip2.className = 'handle';
    grip2.setAttribute('data-h', 'se'); grip2.setAttribute('data-id', '1');
    frame2.appendChild(grip2);
    vm.runInContext(ctl, sandbox, { filename: 'shots-ctl-reswap.js' });
    var s0 = cur();
    nPost = posts.length;
    fire(frame2, 'pointerdown', { target: grip2, clientX: 60, clientY: 40, pointerId: 7 });
    fire('doc', 'pointermove', { target: frame2, clientX: 66, clientY: 44 });
    var s1 = cur();
    check('post-swap grip resize updates geometry live (no button prop = touch)',
      s1.x1 === 132 && s1.y1 === 88 && s1.x0 === s0.x0 && s1.y0 === s0.y0);
    fire('doc', 'pointerup', { target: frame2, clientX: 66, clientY: 44 });
    await tick(); await tick();
    check('post-swap resize POSTs the update on release',
      posts.length === nPost + 1 && posts[posts.length - 1].kind === 'update' &&
      +posts[posts.length - 1].f.x1 === 132);
    // ---- leg 8 (CLAIM-1043): non-primary buttons still start nothing ----
    // stylus/touch contact reports button -1: it must start a drag.
    fire(frame2, 'pointerdown', { target: grip2, clientX: 60, clientY: 40, button: -1, pointerId: 8 });
    fire('doc', 'pointermove', { target: frame2, clientX: 62, clientY: 42 });
    var s2 = cur();
    check('touch resize (button -1) starts the drag',
      s2.x1 === 124 && s2.y1 === 84);
    fire('doc', 'pointerup', { target: frame2, clientX: 62, clientY: 42 });
    await tick(); await tick();
    // right/middle button must never start a gesture.
    var s3 = cur();
    fire(frame2, 'pointerdown', { target: grip2, clientX: 60, clientY: 40, button: 2, pointerId: 9 });
    fire('doc', 'pointermove', { target: frame2, clientX: 90, clientY: 90 });
    fire('doc', 'pointerup', { target: frame2, clientX: 90, clientY: 90 });
    await tick();
    var s4 = cur();
    check('right-button press starts no gesture',
      s4.x1 === s3.x1 && s4.y1 === s3.y1 && posts.length === nPost + 2);
    // ---- leg 9 (CLAIM-1079): tap reveals the rect's own buttons, re-tap hides ----
    // (legs 1-8 truth echoes upsert duplicate overlay nodes into the stub DOM;
    // production replaces them in place. Drive + assert the live frame's first
    // set for id 1 — exactly what a real tap would hit.)
    // leg 7 swapped the live #shot-frame to frame2; query it live like the
    // served tap handler does.
    var liveFrame = doc.getElementById('shot-frame');
    var tRect = liveFrame.querySelector('.rect[data-id="1"]');
    var tLbl = liveFrame.querySelector('.lbl[data-lbl="1"]');
    var tXf = null;
    var allXf = liveFrame.querySelectorAll('form.mark-x');
    for (var xi = 0; xi < allXf.length; xi++) {
      var qi = allXf[xi].querySelector('input[name=id]');
      if (qi && String(qi.value) === '1') { tXf = allXf[xi]; break; }
    }
    // CLAIM-1120: pencil buttons are gone; the tap shows the x-button only.
    check('tap targets exist on the live frame', !!tRect && !!tLbl && !!tXf);
    function rec(el) {
      var s = {};
      el.classList = {
        add: function (c) { s[c] = 1; el.className = ((el.className || '') + ' ' + c).replace(/^\s+/, ''); },
        remove: function (c) {
          delete s[c];
          el.className = String(el.className || '').split(/\s+/).filter(function (x) { return x && x !== c; }).join(' ');
        },
        contains: function (c) { return !!s[c]; }
      };
    }
    rec(tRect); rec(tLbl); rec(tXf); rec(body);
    fire('doc', 'click', { target: tRect });
    check('tap selects the rect and reveals its trashcan',
      tRect.classList.contains('selected') && tLbl.classList.contains('selected') &&
      tXf.classList.contains('show'));
    fire('doc', 'click', { target: tRect });
    check('rapid re-tap keeps the selection (double-tap refocus, CLAIM-1125)',
      tRect.classList.contains('selected') && tLbl.classList.contains('selected') &&
      tXf.classList.contains('show'));
    await new Promise(function (r) { setTimeout(r, 500); });
    fire('doc', 'click', { target: tRect });
    check('spaced re-tap deselects and hides the button again',
      !tRect.classList.contains('selected') && !tLbl.classList.contains('selected') &&
      !tXf.classList.contains('show'));
  } finally {
    try { proc.kill(); } catch (e) { /* already dead or never spawned */ }
    removeScratchPng(); // CLAIM-1107: hermetic frame + sidecar leave no trace
  }
}

main().then(function () {
  if (failures) process.exit(1);
  console.log('PASS: shots unified drag controller (CLAIM-1041)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
