'use strict';
// CLAIM-1035: truth-rendered review SPA — every mark mutation POSTs by fetch
// and re-renders overlay + rows from GET /api/shots/notes truth; frame
// delete SPA-navigates via window.__shotsGo. Zero full-page navigations.
//
// Executes the served __shotsLive block in vm against a stub DOM and drives
// create -> save -> delete -> frame-delete -> gallery-delete (multipart fetch)
// against a real
// port. Backs up benchy_default.png.json and restores it afterwards; the
// frame-delete leg runs on a scratch copy so no fixture is harmed.
//
// Run: node viewer/tests/shots_live_flow_test.js   (exit 0 = pass)
var http = require('http');
var fs = require('fs');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'benchy_default.png';
var SCRATCH = 'scratch_flow.png';
// CLAIM-1040: create/save/delete legs run on a scratch copy, never on a
// fixture image — the owner live-tests on this repo, so ambient sidecars
// must not shift truth assertions or be clobbered by gate cleanup.
var WORK = 'scratch_flow_work.png';
// CLAIM-1107: hermetic base frame — hand-rolled PNG (valid signature + IHDR +
// zlib IDAT + IEND; 160x120 RGB noise) used to provision the gallery fixture
// path when the owner deleted it, so the copy-based legs below never depend
// on a committed file. Same bytes the other live suites self-provision.
function writeScratchPngTo(name) {
  var fsz = require('fs'), zlib = require('zlib');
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
  fsz.writeFileSync(path.join(IMG_DIR, name), png);
}
var PORT = 18233;

// CLAIM-1055: hang hardening shared by the live suites — every request
// (httpGet AND the fetch polyfill's http.request) carries a per-request
// timeout (a sick server that accepts and never answers used to hang
// `await httpGet` forever); the spawned server's stderr tail prints on
// ready-failure; a pre-flight probe fails fast on a squatted fixed port;
// proc.kill() runs on every exit path (finally below).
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

// ---------- tiny stub DOM (only what the live block touches) ----------
function hasClass(el, c) {
  return (' ' + (el.className || '') + ' ').indexOf(' ' + c + ' ') >= 0;
}
function matchSimple(el, sel) {
  var tagMatch = sel.match(/^([a-zA-Z][a-zA-Z0-9]*)/);
  if (tagMatch && el.tagName !== tagMatch[1].toUpperCase()) return false;
  var re = /([#.])([A-Za-z0-9_-]+)|\[([A-Za-z0-9_-]+)(?:=([^\]]*))?\]/g, m;
  while ((m = re.exec(sel))) {
    if (m[1] === '#') { if ((el.attrs || {}).id !== m[2]) return false; }
    else if (m[1] === '.') { if (!hasClass(el, m[2])) return false; }
    else {
      var v = (el.attrs || {})[m[3]];
      if (v === undefined) return false;
      if (m[4] !== undefined) { var want = m[4]; if (want.length >= 2 && ((want[0] === '"' && want[want.length-1] === '"') || (want[0] === "'" && want[want.length-1] === "'"))) want = want.slice(1, -1); if (String(v) !== want) return false; }
    }
  }
  return true;
}
function descWalk(el, sel, out, first) {
  var kids = el.children || [];
  for (var i = 0; i < kids.length; i++) {
    if (matchSimple(kids[i], sel)) {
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
    if (matchSimple(root, desc)) cands.push(root);
    descWalk(root, desc, cands, false);
    var out = [];
    for (var i = 0; i < cands.length; i++) {
      var n = cands[i].parentNode;
      while (n) {
        if (matchSimple(n, anc)) { out.push(cands[i]); if (first) return out; break; }
        n = n.parentNode;
      }
    }
    return out;
  }
  var res = [];
  if (matchSimple(root, sel)) res.push(root);
  descWalk(root, sel, res, first);
  return res;
}
function El(tag) {
  var el = {
    tagName: String(tag).toUpperCase(), attrs: {}, children: [],
    parentNode: null, style: {}, className: '', textContent: '',
    value: '', name: '', type: '', size: 0, action: '', method: '',
    _submitCalled: false,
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
      while (n) { if (matchSimple(n, sel)) return n; n = n.parentNode; }
      return null;
    },
    submit: function () { this._submitCalled = true; },
    addEventListener: function () {}
  };
  // reflect name/type/id writes to attributes (browsers do this for inputs,
  // and the live block sets ti.name/ti.type as properties, not attributes).
  ['name', 'type', 'id'].forEach(function (k) {
    var cur = el[k];
    delete el[k];
    Object.defineProperty(el, k, {
      enumerable: true, configurable: true,
      get: function () { return cur; },
      set: function (v) { cur = String(v); el.attrs[k] = String(v); }
    });
  });
  // CLAIM-1036: gallery delete arms buttons and animates cards via classList.
  el.classList = {
    add: function () {
      el._addedClasses = el._addedClasses || [];
      for (var i = 0; i < arguments.length; i++) {
        var cc = String(arguments[i]);
        el._addedClasses.push(cc);
        if (!hasClass(el, cc)) el.className = el.className ? el.className + ' ' + cc : cc;
      }
    },
    remove: function () {
      var drop = {};
      for (var i = 0; i < arguments.length; i++) drop[String(arguments[i])] = 1;
      var parts = (el.className || '').split(' '), out = [];
      for (var j = 0; j < parts.length; j++) {
        if (parts[j] && !drop[parts[j]]) out.push(parts[j]);
      }
      el.className = out.join(' ');
    },
    contains: function (c) { return hasClass(el, String(c)); },
    toggle: function (c) {
      if (hasClass(el, String(c))) { this.remove(c); return false; }
      this.add(c); return true;
    }
  };
  return el;
}
function FakeFormData(form) {
  this.__pairs = [];
  var self = this;
  (function walk(n) {
    if (!n) return;
    var t = (n.tagName || '').toLowerCase();
    if ((t === 'input' || t === 'textarea') && n.name &&
        n.type !== 'submit' && n.type !== 'button') {
      self.__pairs.push([n.name, n.value]);
    }
    var kids = n.children || [];
    for (var i = 0; i < kids.length; i++) walk(kids[i]);
  })(form);
}
function makeInput(name, value, type) {
  var i = El('input');
  i.name = name; i.value = value; i.type = type || 'hidden';
  i.setAttribute('name', name);
  return i;
}
function stubForm(img, kind, id) {
  var f = El('form');
  f.action = '/shots/annotate'; f.method = 'post';
  f.appendChild(makeInput('img', img));
  f.appendChild(makeInput('kind', kind));
  if (id !== undefined && id !== null) f.appendChild(makeInput('id', String(id)));
  return f;
}

// ---------- http helpers ----------
function httpGet(pathname) {
  return new Promise(function (resolve, reject) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: pathname }, function (res) {
      var chunks = [];
      res.on('data', function (c) { chunks.push(c); });
      res.on('end', function () {
        resolve({ status: res.statusCode, text: Buffer.concat(chunks).toString('utf8') });
      });
    });
    // CLAIM-1055: per-request timeout — a hung server must reject, never hang.
    req.setTimeout(REQ_TIMEOUT_MS, function () {
      req.destroy(new Error('httpGet timeout after ' + REQ_TIMEOUT_MS +
        'ms: GET ' + pathname + ' (port ' + PORT + ')'));
    });
    req.on('error', reject);
  });
}
function makeFetch() {
  return function (url, opts) {
    return new Promise(function (resolve, reject) {
      opts = opts || {};
      var full = String(url);
      if (full.charAt(0) === '/') full = 'http://127.0.0.1:' + PORT + full;
      var u = new URL(full);
      var method = (opts.method || 'GET').toUpperCase();
      // CLAIM-1037: browsers send FormData as multipart, not urlencoded —
      // the polyfill encodes multipart so every leg exercises the real path.
      var boundary = 'shotsbound1037';
      var body = '';
      if (opts.body && opts.body.__pairs) {
        body = opts.body.__pairs.map(function (p) {
          return '--' + boundary + '\r\n' +
            'Content-Disposition: form-data; name="' + p[0] + '"\r\n\r\n' +
            p[1] + '\r\n';
        }).join('') + '--' + boundary + '--\r\n';
      }
      var headers = {
        'Content-Type': 'multipart/form-data; boundary=' + boundary,
        'Content-Length': Buffer.byteLength(body)
      };
      if (opts.headers && opts.headers['X-Requested-With']) {
        headers['X-Requested-With'] = opts.headers['X-Requested-With'];
      }
      var req = http.request({
        host: '127.0.0.1', port: PORT, path: u.pathname + u.search,
        method: method, headers: headers
      }, function (res) {
        var chunks = [];
        res.on('data', function (c) { chunks.push(c); });
        res.on('end', function () {
          var text = Buffer.concat(chunks).toString('utf8');
          resolve({
            status: res.statusCode,
            json: function () { return Promise.resolve(JSON.parse(text)); },
            text: function () { return Promise.resolve(text); }
          });
        });
      });
      // CLAIM-1055: per-request timeout on the fetch path too.
      req.setTimeout(REQ_TIMEOUT_MS, function () {
        req.destroy(new Error('shots fetch timeout after ' + REQ_TIMEOUT_MS +
          'ms: ' + method + ' ' + u.pathname + u.search + ' (port ' + PORT + ')'));
      });
      req.on('error', reject);
      if (body) req.write(body);
      req.end();
    });
  };
}
function waitFor(fn, label) {
  var t0 = Date.now();
  return new Promise(function (resolve, reject) {
    (function poll() {
      var v = null;
      try { v = fn(); } catch (e) { reject(e); return; }
      if (v) { resolve(v); return; }
      if (Date.now() - t0 > 8000) { reject(new Error('timeout: ' + label)); return; }
      setTimeout(poll, 60);
    })();
  });
}
function truth(img) {
  return httpGet('/api/shots/notes?img=' + encodeURIComponent(img)).then(function (r) {
    return JSON.parse(r.text);
  });
}
function waitTruth(pred, label, img) {
  var t0 = Date.now();
  function sleep(ms) { return new Promise(function (r) { setTimeout(r, ms); }); }
  async function poll() {
    while (Date.now() - t0 < 8000) {
      var t = await truth(img);
      if (pred(t)) return t;
      await sleep(100);
    }
    throw new Error('timeout: ' + label);
  }
  return poll();
}

async function main() {
  // CLAIM: --reload dev flag — static wiring pins (flag, execv re-exec,
  // daemon watcher on serve.py itself) plus a live boot proving the flag
  // path serves. No file is touched: the watcher only fires on mtime change.
  var serveSrc = fs.readFileSync(SERVE, 'utf8');
  check('server offers --reload (edit-without-restart dev)',
    serveSrc.indexOf('--reload') >= 0 && serveSrc.indexOf('os.execv(') >= 0 &&
    serveSrc.indexOf('_watch_and_reload') >= 0);
  var RPORT = PORT + 1;
  var rproc = cp.spawn('python3', [SERVE, '--port', String(RPORT), '--reload'], { cwd: REPO });
  var rerr = [];
  if (rproc.stderr) rproc.stderr.on('data', function (c) { rerr.push(String(c)); });
  if (rproc.stdout) rproc.stdout.on('data', function (c) { rerr.push(String(c)); });
  try {
    var rok = false;
    var t0 = Date.now();
    while (Date.now() - t0 < 15000) {
      try {
        var hr = await new Promise(function (resolve, reject) {
          var req = http.get({ host: '127.0.0.1', port: RPORT, path: '/shots/' }, function (res) {
            res.resume();
            resolve(res.statusCode);
          });
          req.setTimeout(REQ_TIMEOUT_MS, function () { req.destroy(); resolve(0); });
          req.on('error', function () { resolve(0); });
        });
        if (hr === 200) { rok = true; break; }
      } catch (e) { /* not up yet */ }
      await new Promise(function (r) { setTimeout(r, 200); });
    }
    var rtail = rerr.join('\n');
    check('server boots with --reload and answers on temp port', rok);
    check('reload boot announces itself ([reload] in serving line)',
      rtail.indexOf('[reload]') >= 0);
  } finally {
    try { rproc.kill(); } catch (e) { /* already dead */ }
  }
  var sidecar = path.join(NOTES_DIR, IMG + '.json');
  var backup = null;
  if (fs.existsSync(sidecar)) {
    backup = fs.readFileSync(sidecar, 'utf8');
    fs.writeFileSync(sidecar + '.bak1035', backup);
  }
  // CLAIM-1107: provision the base frame when the fixture is gone; the
  // finally below removes the provisioned file (and sidecar) again.
  var provisionedFixture = false;
  if (!fs.existsSync(path.join(IMG_DIR, IMG))) {
    writeScratchPngTo(IMG);
    provisionedFixture = true;
  }
  fs.copyFileSync(path.join(IMG_DIR, IMG), path.join(IMG_DIR, WORK));
  if (await _probePortSquatter()) {
    console.error('FAIL - port ' + PORT + ' already answers; refusing to test against a stale server.');
    console.error('  fix: ' + _squatHint() + '  then re-run.');
    process.exit(2);
  }
  var proc = cp.spawn('python3', [SERVE, '--port', String(PORT)], { cwd: REPO });
  if (proc.stderr) proc.stderr.on('data', _rememberStderr);
  var ready = false;
  try {
    // poll the gallery until the server answers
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

    var view = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    check('review page 200', view.status === 200);
    // extract the __shotsLive block (the one with the four fetch flows)
    var blocks = [];
    var pos = 0;
    while (true) {
      var a = view.text.indexOf('<script>', pos);
      if (a < 0) break;
      var b = view.text.indexOf('</script>', a);
      if (b < 0) break;
      blocks.push(view.text.slice(a + 8, b));
      pos = b + 9;
    }
    var live = null;
    for (var i = 0; i < blocks.length; i++) {
      if (blocks[i].indexOf('__shotsLiveCreate=function') >= 0) live = blocks[i];
    }
    check('served page ships exactly one __shotsLive block', live !== null);

    // ---- stub DOM: empty-state review (frame + draw form + empty table) ----
    var body = El('body');
    var frame = El('div');
    frame.setAttribute('id', 'shot-frame');
    frame.setAttribute('data-s', '1');
    body.appendChild(frame);
    var h2 = El('h2'); h2.textContent = 'Marks (0)'; body.appendChild(h2);
    var mc = El('div'); mc.className = 'mark-cards'; body.appendChild(mc);
    // CLAIM-1120: the empty state is a bare p.shots-empty in .mark-cards
    // (no table/tr/td); creates/deletes add/remove article.mark-card cards.
    var erow = El('p'); erow.className = 'shots-empty';
    var none = El('i'); none.textContent = 'none yet'; erow.appendChild(none);
    mc.appendChild(erow);
    var cmt = El('textarea');
    cmt.setAttribute('id', 'cmt-text'); cmt.value = 'probe note here';
    body.appendChild(cmt);
    var draw = El('form');
    draw.setAttribute('id', 'draw-form');
    draw.action = '/shots/annotate'; draw.method = 'post';
    draw.appendChild(makeInput('img', WORK));
    draw.appendChild(makeInput('kind', 'rectbox'));
    var dx0 = makeInput('x0', '10'); dx0.setAttribute('id', 'draw-x0'); draw.appendChild(dx0);
    var dy0 = makeInput('y0', '20'); dy0.setAttribute('id', 'draw-y0'); draw.appendChild(dy0);
    var dx1 = makeInput('x1', '60'); dx1.setAttribute('id', 'draw-x1'); draw.appendChild(dx1);
    var dy1 = makeInput('y1', '80'); dy1.setAttribute('id', 'draw-y1'); draw.appendChild(dy1);
    var dtx = makeInput('text', 'probe note here'); dtx.setAttribute('id', 'draw-text'); draw.appendChild(dtx);
    body.appendChild(draw);
    // id index for getElementById
    function byId(id) {
      var found = null;
      (function walk(n) {
        if ((n.attrs || {}).id === id) { found = n; return; }
        for (var k = 0; k < (n.children || []).length && !found; k++) walk(n.children[k]);
      })(body);
      return found;
    }
    var doc = {
      createElement: El,
      createTextNode: function (t) { var e = El('span'); e.textContent = String(t); return e; },
      getElementById: byId,
      querySelector: function (sel) { return queryAllFrom(body, sel, true)[0] || null; },
      querySelectorAll: function (sel) { return queryAllFrom(body, sel, false); },
      addEventListener: function () {},
      body: body
    };
    var reloads = 0;
    var sandbox = {
      document: doc,
      fetch: makeFetch(),
      FormData: FakeFormData,
      location: { href: '', reload: function () { reloads++; } },
      console: console,
      setTimeout: setTimeout,
      clearTimeout: clearTimeout,
      URL: URL
    };
    sandbox.window = sandbox;
    vm.createContext(sandbox);
    var threw = null;
    try { vm.runInContext(live, sandbox, { filename: 'shots-live.js' }); }
    catch (e) { threw = e; }
    check('live block runs in vm without throwing', threw === null);
    if (threw) throw threw;
    check('live flows are functions on window',
      typeof sandbox.__shotsLiveCreate === 'function' &&
      typeof sandbox.__shotsLiveSave === 'function' &&
      typeof sandbox.__shotsLiveDel === 'function' &&
      typeof sandbox.__shotsFrameDel === 'function' &&
      typeof sandbox.__shotsShowAll === 'function');

    // ---- create: truth-rendered rect, no optimistic markup ----
    sandbox.__shotsLiveCreate();
    var created = await waitFor(function () {
      var rs = frame.querySelectorAll('.rect[data-id]');
      if (rs.length !== 1) return null;
      var hs = doc.querySelectorAll('h2');
      if (hs.length !== 1 || hs[0].textContent !== 'Marks (1)') return null;
      if (cmt.value !== '') return null;
      return rs[0];
    }, 'create renders truth');
    check('create renders one rect from server truth', !!created);
    var grips = frame.querySelectorAll('[data-h]');
    check('rendered rect carries 8 grips', grips.length === 8);
    var edits = doc.querySelectorAll('form[data-edit]');
    check('rendered row carries one edit form', edits.length === 1);
    check('empty-state paragraph is gone after create',
      mc.querySelector('p.shots-empty') === null);
    var t1 = await truth(WORK);
    check('truth holds the new rect with drawn coords + comment',
      t1.notes.length === 1 && t1.notes[0].kind === 'rect' &&
      t1.notes[0].x0 === 10 && t1.notes[0].y0 === 20 &&
      t1.notes[0].x1 === 60 && t1.notes[0].y1 === 80 &&
      t1.notes[0].text === 'probe note here');
    var nid = t1.notes[0].id;

    // ---- save: edit the row text, live-save re-renders from truth ----
    var ti = edits[0].querySelector('textarea[name=text]');
    ti.value = 'renamed-by-save';
    sandbox.__shotsLiveSave(edits[0]);
    var t2 = await waitTruth(function (t) {
      return t.notes.length === 1 && t.notes[0].text === 'renamed-by-save';
    }, 'save persists', WORK);
    check('save persists the renamed text to truth',
      t2.notes.length === 1 && t2.notes[0].text === 'renamed-by-save');

    // ---- delete: row delete form removes overlay + row, restores empty ----
    var delForm = stubForm(WORK, 'delete', nid);
    sandbox.__shotsLiveDel(delForm);
    await waitFor(function () {
      if (frame.querySelectorAll('.rect[data-id]').length !== 0) return null;
      if (doc.querySelectorAll('form[data-edit]').length !== 0) return null;
      var hs = doc.querySelectorAll('h2');
      if (hs.length !== 1 || hs[0].textContent !== 'Marks (0)') return null;
      // BROKEN-1133: exactly one empty state — the delete done() path used
      // to append a second p.shots-empty after __shotsCount() added one.
      var delEmpties = mc.querySelectorAll('p.shots-empty');
      if (delEmpties.length !== 1) return null;
      return true;
    }, 'delete clears to empty-state');
    check('delete returns the review to empty-state (overlay+rows gone, count 0)', true);
    var t3 = await truth(WORK);
    check('truth is empty after delete', t3.notes.length === 0);

    // ---- frame delete: scratch copy, SPA-navigates via __shotsGo ----
    fs.copyFileSync(path.join(IMG_DIR, IMG), path.join(IMG_DIR, SCRATCH));
    var went = [];
    sandbox.__shotsGo = function (href) { went.push(href); };
    var fform = stubForm(SCRATCH, null, null);
    // frame form carries img only (no id/kind inputs) and posts to /shots/delete
    fform.children = fform.children.slice(0, 1);
    fform.action = '/shots/delete';
    sandbox.__shotsFrameDel(fform);
    await waitFor(function () {
      if (went.length !== 1) return null;
      if (fs.existsSync(path.join(IMG_DIR, SCRATCH))) return null;
      return true;
    }, 'frame delete SPA-navigates');
    check('frame delete answers JSON and SPA-goes to /shots/ (no 303 ride)',
      went.length === 1 && went[0] === '/shots/');
    // CLAIM-1066: delete redirects to the gallery even if the POST fails
    // (network/JSON error) — the old code swallowed the error in postLive's
    // catch and left the user stranded on the view page.
    fs.copyFileSync(path.join(IMG_DIR, IMG), path.join(IMG_DIR, SCRATCH));
    var went2 = [];
    sandbox.__shotsGo = function (href) { went2.push(href); };
    var realFetch = sandbox.fetch;
    sandbox.fetch = function () { return Promise.reject(new Error('boom')); };
    var fform2 = stubForm(SCRATCH, null, null);
    fform2.children = fform2.children.slice(0, 1);
    fform2.action = '/shots/delete';
    sandbox.__shotsFrameDel(fform2);
    await waitFor(function () { return went2.length === 1 ? true : null; },
      'frame delete redirects on POST error');
    check('frame delete still SPA-goes to /shots/ when the POST errors',
      went2.length === 1 && went2[0] === '/shots/');
    sandbox.fetch = realFetch;
    check('no full-page reload happened during any flow', reloads === 0);
    // ---- CLAIM-1036 gallery leg: two-tap card delete animates the card away
    // in place (leaving class, no reload); count + empty state update. ----
    var GALA = 'scratch_galA.png', GALB = 'scratch_galB.png';
    fs.copyFileSync(path.join(IMG_DIR, IMG), path.join(IMG_DIR, GALA));
    fs.copyFileSync(path.join(IMG_DIR, IMG), path.join(IMG_DIR, GALB));
    var gal = await httpGet('/shots/');
    check('gallery lists both scratch frames', gal.status === 200 &&
      gal.text.indexOf(GALA) >= 0 && gal.text.indexOf(GALB) >= 0);
    var gblocks = [], gp = 0;
    while (true) {
      var ga = gal.text.indexOf('<script>', gp);
      if (ga < 0) break;
      var gb = gal.text.indexOf('</script>', ga);
      if (gb < 0) break;
      gblocks.push(gal.text.slice(ga + 8, gb));
      gp = gb + 9;
    }
    var gcode = null;
    for (var gi = 0; gi < gblocks.length; gi++) {
      if (gblocks[gi].indexOf('__shotsCardGone=function') >= 0) gcode = gblocks[gi];
    }
    check('gallery ships the card-gone block', gcode !== null);
    var gbody = El('body');
    var app = El('div'); app.setAttribute('id', 'shots-app'); gbody.appendChild(app);
    var gcount = El('p');
    gcount.textContent = '2 frames. Click a frame to comment.';
    app.appendChild(gcount);
    var cards = El('div'); cards.className = 'cards'; app.appendChild(cards);
    function galCard(name) {
      var card = El('div'); card.className = 'thumb';
      card.offsetHeight = 120; card.offsetWidth = 200;
      var df = El('form'); df.action = '/shots/delete'; df.method = 'post';
      df.appendChild(makeInput('img', name));
      var db = El('button'); db.setAttribute('data-del', '');
      db.textContent = 'Delete'; df.appendChild(db);
      card.appendChild(df); cards.appendChild(card);
      return { card: card, form: df, btn: db };
    }
    var gA = galCard(GALA), gB = galCard(GALB);
    var gclicks = {};
    var gdoc = {
      createElement: El,
      createTextNode: function (t) { var e = El('span'); e.textContent = String(t); return e; },
      getElementById: function () { return null; },
      querySelector: function (sel) { return queryAllFrom(gbody, sel, true)[0] || null; },
      querySelectorAll: function (sel) { return queryAllFrom(gbody, sel, false); },
      addEventListener: function (t, fn) { gclicks[t] = fn; },
      body: gbody
    };
    var gsandbox = {
      document: gdoc,
      fetch: makeFetch(),
      FormData: FakeFormData,
      location: { href: '', reload: function () { reloads++; } },
      navigator: {},
      matchMedia: function () { return { matches: false }; },
      setTimeout: setTimeout,
      clearTimeout: clearTimeout,
      console: console,
      URL: URL
    };
    gsandbox.window = gsandbox;
    vm.createContext(gsandbox);
    var gthrew = null;
    try { vm.runInContext(gcode, gsandbox, { filename: 'shots-gallery.js' }); }
    catch (e) { gthrew = e; }
    check('gallery block runs in vm without throwing', gthrew === null);
    if (gthrew) throw gthrew;
    check('gallery block installed a document click handler', typeof gclicks.click === 'function');
    function gclick(btn) { gclicks.click({ target: btn, preventDefault: function () {} }); }
    gclick(gA.btn);
    check('first tap arms card A (Sure?) and leaves B alone',
      hasClass(gA.btn, 'del-armed') && gA.btn.textContent === 'Sure?' &&
      !hasClass(gB.btn, 'del-armed') && gB.btn.textContent === 'Delete');
    gclick(gA.btn);
    await waitFor(function () {
      if (gA.card.parentNode !== null) return null;
      if (gdoc.querySelectorAll('.thumb').length !== 1) return null;
      if (gcount.textContent.indexOf('1 frames') !== 0) return null;
      return true;
    }, 'card A animates away');
    check('second tap removes card A in place via the leaving animation',
      gA.card.parentNode === null &&
      (gA.card._addedClasses || []).indexOf('leaving') >= 0);
    check('count drops to 1 frames with no reload and no fallback submit',
      gcount.textContent.indexOf('1 frames') === 0 && reloads === 0 &&
      !gA.form._submitCalled);
    check('frame A file is gone, B survives',
      !fs.existsSync(path.join(IMG_DIR, GALA)) &&
      fs.existsSync(path.join(IMG_DIR, GALB)));
    gclick(gB.btn); gclick(gB.btn);
    await waitFor(function () {
      if (gdoc.querySelectorAll('.thumb').length !== 0) return null;
      if (gcount.textContent.indexOf('0 frames') !== 0) return null;
      var ems = gdoc.querySelectorAll('p.shots-empty');
      if (ems.length !== 1) return null;
      if ((ems[0].textContent || '').indexOf('no frames yet') < 0) return null;
      return true;
    }, 'last card empties the grid');
    check('last delete zeroes the count and inserts the empty state', true);
    check('frame B file is gone with no reload',
      !fs.existsSync(path.join(IMG_DIR, GALB)) && reloads === 0);
  } finally {
    try { proc.kill(); } catch (e) { /* already dead */ }
    try {
      if (provisionedFixture) {
        if (fs.existsSync(path.join(IMG_DIR, IMG))) fs.unlinkSync(path.join(IMG_DIR, IMG));
        if (fs.existsSync(path.join(NOTES_DIR, IMG + '.json'))) {
          fs.unlinkSync(path.join(NOTES_DIR, IMG + '.json'));
        }
      }
      var allScratch = [SCRATCH, WORK].concat(typeof GALA === 'string' ? [GALA, GALB] : []);
      allScratch.forEach(function (sx) {
        if (fs.existsSync(path.join(IMG_DIR, sx))) fs.unlinkSync(path.join(IMG_DIR, sx));
        if (fs.existsSync(path.join(NOTES_DIR, sx + '.json'))) {
          fs.unlinkSync(path.join(NOTES_DIR, sx + '.json'));
        }
      });
    } catch (e) { /* best effort */ }
    try {
      var bak = sidecar + '.bak1035';
      if (backup !== null) fs.writeFileSync(sidecar, backup);
      else if (fs.existsSync(sidecar)) fs.unlinkSync(sidecar);
      if (fs.existsSync(bak)) fs.unlinkSync(bak);
    } catch (e) { console.error('restore failed: ' + e.message); failures++; }
  }
}

main().then(function () {
  if (failures) process.exit(1);
  console.log('PASS: shots live flow create/save/delete/frame-delete/gallery-delete (CLAIM-1035/1036/1037)');
}, function (err) {
  console.error('FAIL - harness error: ' + (err && err.stack || err));
  process.exit(1);
});
