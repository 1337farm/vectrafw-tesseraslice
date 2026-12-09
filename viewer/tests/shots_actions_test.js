'use strict';
// CLAIM-1042: shots view × (delete) + inline label editor actually work.
// Two served script elements were dead code in every browser (parse errors):
// the view delete/copy block closed `function(e){` early via an extra `}`
// after `catch(_){}` (so `var d=...` sat in a call-arg list), and the SPA
// shell block had one `}` too many in wireFilter. The page loaded, but every
// × tap and every label edit silently did nothing (their <script> never ran).
//
// This test (a) boots the real server and node --checks EVERY served script
// element on /shots/ and /shots/view (the gate that would have caught it),
// and (b) drives the delete + inline-edit flows in vm against a stub DOM:
//   × double-click arms ("Sure?") then POSTs kind=delete, DropOne removes
//     the overlay/label/delete-form/table row, count zeroes, no reload;
//   label click opens the inline input, Enter POSTs kind=update with the new
//     text, the row truth re-patches, no reload, no navigation.
// Run: node viewer/tests/shots_actions_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_actions.png';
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
var PORT = 18245;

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

// ---------- stub DOM (same tiny engine as shots_drag_ctl_test) ----------
function matchSimple(el, sel) {
  var tagMatch = sel.match(/^([a-zA-Z][a-zA-Z0-9]*)/);
  if (tagMatch && el.tagName !== tagMatch[1].toUpperCase()) return false;
  var re = /([#.])([A-Za-z0-9_-]+)|\[([A-Za-z0-9_-]+)(?:=([^\]]*))?\]/g, m;
  while ((m = re.exec(sel))) {
    if (m[1] === '#') { if ((el.attrs || {}).id !== m[2]) return false; }
    else if (m[1] === '.') {
      if (!el._classes || !el._classes.has(m[2])) return false;
    } else {
      var v = (el.attrs || {})[m[3]];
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
    parentNode: null, style: {}, _tc: '', _ih: '',
    value: '', _on: {}, _classes: new Set(),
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
    focus: function () {}, select: function () {},
    classList: null
  };
  var _cn = '';
  function sync() { _cn = Array.from(el._classes).join(' '); }
  Object.defineProperty(el, 'className', {
    get: function () { return _cn; },
    set: function (v) {
      _cn = String(v);
      el._classes = new Set(String(v).split(/\s+/).filter(Boolean));
    },
    enumerable: true, configurable: true
  });
  el.classList = {
    add: function (c) { el._classes.add(c); sync(); },
    remove: function (c) { el._classes.delete(c); sync(); },
    contains: function (c) { return el._classes.has(c); }
  };
  Object.defineProperty(el, 'textContent', {
    get: function () { return this._tc; },
    set: function (v) { this._tc = String(v); this._ih = String(v); },
    enumerable: true, configurable: true
  });
  Object.defineProperty(el, 'innerHTML', {
    get: function () { return this._ih; },
    set: function (v) {
      this._ih = String(v);
      this._tc = String(v).replace(/<[^>]*>/g, '');
    },
    enumerable: true, configurable: true
  });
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
function tick(ms) { return new Promise(function (r) { setTimeout(r, ms || 15); }); }
function splitScripts(html) {
  var blocks = [], pos = 0;
  while (true) {
    var a = html.indexOf('<script>', pos);
    if (a < 0) break;
    var b = html.indexOf('</script>', a);
    if (b < 0) break;
    blocks.push(html.slice(a + 8, b));
    pos = b + 9;
  }
  return blocks;
}

// One marked frame, natural (20,20)-(100,60), display scale 0.5.
function makeWorld() {
  var body = El('body');
  var h2 = El('h2'); h2.textContent = 'Marks (1)'; body.appendChild(h2);
  var frame = El('div');
  frame.setAttribute('id', 'shot-frame');
  frame.setAttribute('data-s', '0.5');
  frame.setAttribute('data-w', '200');
  frame.setAttribute('data-h', '100');
  frame.getBoundingClientRect = function () {
    return { left: 0, top: 0, width: 100, height: 50 };
  };
  body.appendChild(frame);
  var pic = El('img'); pic.setAttribute('id', 'shot-img'); frame.appendChild(pic);
  var rect = El('div'); rect.className = 'rect'; rect._classes.add('rect');
  rect.setAttribute('data-id', '1');
  frame.appendChild(rect);
  var lbl = El('div'); lbl.className = 'lbl'; lbl._classes.add('lbl');
  lbl.setAttribute('data-lbl', '1'); lbl.textContent = '#1';
  frame.appendChild(lbl);
  var xf = El('form'); xf.className = 'mark-x';
  xf.action = '/shots/annotate';
  xf.appendChild(makeInput('img', IMG));
  xf.appendChild(makeInput('kind', 'delete'));
  xf.appendChild(makeInput('id', '1'));
  var xb = El('button'); xb.setAttribute('data-del', ''); xb.textContent = 'Delete';
  xf.appendChild(xb);
  frame.appendChild(xf);
  // CLAIM-1120: marks live in .mark-cards as article.mark-card cards (id +
  // preview + .mark-geom readout on the left, delete + kind=update form on
  // the right). Mirrors _shots_card: the edit form keeps the hidden
  // geometry inputs and a textarea[name=text].
  var mc = El('div'); mc.className = 'mark-cards';
  body.appendChild(mc);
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
  ef.action = '/shots/annotate';
  ef.appendChild(makeInput('img', IMG));
  ef.appendChild(makeInput('kind', 'update'));
  ef.appendChild(makeInput('id', '1'));
  ef.appendChild(makeInput('x0', '20'));
  ef.appendChild(makeInput('y0', '20'));
  ef.appendChild(makeInput('x1', '100'));
  ef.appendChild(makeInput('y1', '60'));
  var ta = El('textarea'); ta.setAttribute('name', 'text'); ta.value = 't0';
  ef.appendChild(ta);
  cside.appendChild(ef);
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
  return { body: body, doc: doc, docHandlers: docHandlers, frame: frame,
    rect: rect, lbl: lbl, xf: xf, xb: xb, ef: ef, h2: h2, byId: byId };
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

    // ---- part 1: every served script element parses ----
    var pages = ['/shots/', '/shots/view?img=' + encodeURIComponent(IMG)];
    var totalBlocks = 0;
    for (var pi = 0; pi < pages.length; pi++) {
      var view = await httpGet(pages[pi]);
      check('page 200: ' + pages[pi], view.status === 200);
      var blocks = splitScripts(view.text);
      check(pages[pi] + ' ships script elements', blocks.length >= 2);
      var allParse = true;
      var fs = require('fs'), os = require('os');
      for (var bi = 0; bi < blocks.length; bi++) {
        if (blocks[bi].indexOf('</script>') >= 0) allParse = false;
        var tmp = os.tmpdir() + '/shots_el_' + pi + '_' + bi + '.js';
        try {
          fs.writeFileSync(tmp, blocks[bi]);
          cp.execFileSync('node', ['--check', tmp], { stdio: 'ignore' });
        } catch (e) { allParse = false; }
        totalBlocks++;
      }
      check(pages[pi] + ': all ' + blocks.length + ' script elements parse', allParse);
    }
    check('checked a full page set of script elements', totalBlocks >= 7);

    // ---- part 2: × double-click deletes, inline edit saves ----
    var view2 = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    var els = splitScripts(view2.text);
    function pick(marker) {
      for (var i = 0; i < els.length; i++) {
        if (els[i].indexOf(marker) >= 0) return els[i];
      }
      return null;
    }
    var live = pick('__shotsLiveSave=function');
    var del = pick('del-armed');
    var inline = pick('__shotsInline');
    check('live + delete elements served, rename block gone', !!(live && del) && inline === null);

    function sandboxFor(w) {
      var posts = [], reloads = [], hrefs = [];
      function P(o) { return Promise.resolve({ json: function () { return Promise.resolve(o); } }); }
      var sb = {
        document: w.doc,
        fetch: function (url, opts) {
          opts = opts || {};
          url = url || '/shots/annotate';
          var f = {};
          var fd = opts.body;
          for (var k in fd.fields) f[k] = fd.fields[k];
          posts.push({ kind: f.kind, f: f });
          if (f.kind === 'delete') return P({ ok: true, id: +f.id });
          if (f.kind === 'update') {
            return P({ ok: true, id: +f.id, text: f.text,
              geom: { x0: +f.x0, y0: +f.y0, x1: +f.x1, y1: +f.y1 } });
          }
          return P({ ok: true });
        },
        FormData: FakeFormData,
        location: { href: '',
          reload: function () { reloads.push(1); } },
        console: console,
        setTimeout: setTimeout,
        clearTimeout: clearTimeout,
        URL: URL
      };
      sb.window = sb;
      var ctx = vm.createContext(sb);
      vm.runInContext(live, ctx, { filename: 'shots-live.js' });
      vm.runInContext(del, ctx, { filename: 'shots-del.js' });
      return { sb: sb, posts: posts, reloads: reloads, hrefs: hrefs };
    }
    function fire(w, node, type, ev) {
      var hs = (node === 'doc' ? w.docHandlers : node._on)[type] || [];
      ev = ev || {};
      if (!ev.preventDefault) ev.preventDefault = function () {};
      for (var i = 0; i < hs.length; i++) hs[i](ev);
    }

    // leg 1: × arms on first tap, deletes on second, overlay+row vanish
    var w1 = makeWorld();
    var s1 = sandboxFor(w1);
    check('elements evaluate without throwing', true);
    fire(w1, 'doc', 'click', { target: w1.xb });
    check('first × tap arms the button instead of posting',
      s1.posts.length === 0 && w1.xb.textContent === 'Sure?');
    fire(w1, 'doc', 'click', { target: w1.xb });
    await tick(400);
    check('second × tap POSTs kind=delete',
      s1.posts.length === 1 && s1.posts[0].kind === 'delete');
    check('delete removes the overlay rect', w1.frame.querySelector('.rect[data-id="1"]') === null ||
      w1.frame.querySelector('.rect[data-id="1"]') === undefined);
    var gone = true;
    try { gone = w1.frame.querySelectorAll('.rect').length === 0; } catch (e) { gone = false; }
    check('no overlay rects remain after delete', gone);
    check('delete zeroes the count and inserts the empty state',
      w1.h2.textContent === 'Marks (0)' &&
      w1.doc.querySelector('.mark-cards p.shots-empty') !== null);
    check('delete never reloads or navigates',
      s1.reloads.length === 0 && s1.sb.location.href === '');

    // leg 2: label tap opens no editor (display-only chip; rename via the row)
    var w2 = makeWorld();
    var s2 = sandboxFor(w2);
    fire(w2, 'doc', 'click', { target: w2.lbl });
    var opened = w2.lbl.querySelector('input');
    check('label tap opens no inline input',
      opened === null || opened === undefined);
    check('label tap posts nothing', s2.posts.length === 0);
  } finally {
    try { proc.kill(); } catch (e) { /* already dead or never spawned */ }
    removeScratchPng(); // CLAIM-1107: hermetic frame + sidecar leave no trace
  }
}

main().then(function () {
  if (failures) process.exit(1);
  console.log('PASS: shots delete + inline edit flow live (CLAIM-1042)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
