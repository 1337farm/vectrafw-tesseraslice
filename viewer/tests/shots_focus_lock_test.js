'use strict';
// CLAIM-1123: sheet stays open on delete, tap-a-card focuses its note,
// Lock replaces the Draw on/off toggle.
//
// Static: lock-toggle markup (no draw-toggle id), __shotsLockSet /
// __shotsLocked (no __shotsDraw*), coarse&&!fine default, the locked
// pointerdown gate ahead of new-drag creation, select gating the picture
// trash on unlocked while always opening the sheet + focusing the note,
// the card-focus IIFE, live delete keeping the sheet open, and the
// edit-aware _shots_redirect.
// Live: no-JS delete of one mark 303s to ?img=X&edit=<first-remaining>
// with the sheet rendered open; deleting the last mark drops &edit and
// renders the sheet closed. The card-focus IIFE runs in vm against a
// stub document: card click focuses the textarea, control click does not.
// CLAIM-1125: double-tap (two taps <400ms on one rect) re-selects, reopens
// the sheet and refocuses the note instead of toggling off; a spaced tap
// still deselects. Static pins + a vm leg driving the __shotsSelect block
// with a stub document and a controllable Date.now prove it.
// Run: node viewer/tests/shots_focus_lock_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_focus_lock.png';
function writeScratchPngTo(name) {
  var fs = require('fs'), zlib = require('zlib');
  var W = 200, H = 100, rowLen = 1 + W * 3, raw = Buffer.alloc(H * rowLen);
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
var PORT = 18252;

var REQ_TIMEOUT_MS = 5000;
function httpGet(p) {
  return new Promise(function (resolve, reject) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: p }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b, headers: r.headers }); });
    });
    req.setTimeout(REQ_TIMEOUT_MS, function () {
      req.destroy(new Error('httpGet timeout: GET ' + p));
    });
    req.on('error', reject);
  });
}
function httpPost(p, fields, live) {
  return new Promise(function (resolve, reject) {
    var body = Object.keys(fields).map(function (k) {
      return encodeURIComponent(k) + '=' + encodeURIComponent(fields[k]);
    }).join('&');
    var headers = { 'Content-Type': 'application/x-www-form-urlencoded',
      'Content-Length': Buffer.byteLength(body) };
    if (live) headers['X-Requested-With'] = 'fetch';
    var req = http.request({
      host: '127.0.0.1', port: PORT, path: p, method: 'POST', headers: headers
    }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b, headers: r.headers }); });
    });
    req.setTimeout(REQ_TIMEOUT_MS, function () {
      req.destroy(new Error('httpPost timeout: POST ' + p));
    });
    req.on('error', reject);
    req.write(body);
    req.end();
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

var failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

async function main() {
  var fs = require('fs');
  var serve = fs.readFileSync(SERVE, 'utf8');

  // ---- static pins (no server needed) ----
  check('SHOTS_CSS44 ships in the view bundle (1131 lock delegation)',
    serve.indexOf('SHOTS_CSS44') >= 0 &&
    serve.indexOf('+ self.SHOTS_CSS44 + self.SHOTS_CSS45, cls, shell') >= 0 &&
    serve.indexOf('#draw-form{margin:0}') >= 0);
  check('SHOTS_CSS45 moves card Delete bottom-right, note first (1132)',
    serve.indexOf('SHOTS_CSS45') >= 0 &&
    serve.indexOf('.mark-card-side .mark-edit{order:1}') >= 0 &&
    serve.indexOf('.mark-card-side .mark-del{order:2;align-self:flex-end;margin:0}') >= 0 &&
    serve.indexOf('SHOTS_CSS_VER = 46') >= 0);
  check('lock CSS: unlocked annotates, locked scrolls, lock toggle red',
    serve.indexOf('#shot-frame:not(.locked){touch-action:none}') >= 0 &&
    serve.indexOf('#shot-frame.locked{touch-action:pan-y}') >= 0 &&
    serve.indexOf('#lock-toggle[aria-pressed=true]{border-color:#e33') >= 0);
  check('lock toggle markup, no draw toggle id',
    serve.indexOf('id=lock-toggle') >= 0 &&
    serve.indexOf('id=draw-toggle') < 0 &&
    serve.indexOf('>Lock: off</button>') >= 0);
  check('lock setter/reader shipped, draw fns gone',
    serve.indexOf('__shotsLockSet') >= 0 &&
    serve.indexOf('__shotsLocked') >= 0 &&
    serve.indexOf('__shotsDrawSet') < 0 &&
    serve.indexOf('__shotsDrawArmed') < 0);
  check('coarse touch starts locked, fine pointers stay unlocked',
    serve.indexOf('__shotsLockSet(coarse&&!fine)') >= 0);
  check('lock toggle is delegated, label re-syncs after parse (1131)',
    serve.indexOf('closest("#lock-toggle")') >= 0 &&
    serve.indexOf('DOMContentLoaded",shotsLockSync') >= 0 &&
    serve.indexOf('tg.__wired') < 0);
  check('lock toggle blurs after tap, no stuck highlight ring (1133)',
    serve.indexOf('__shotsLockSet(!window.__shotsLocked());') >= 0 &&
    serve.indexOf('if(tg.blur)tg.blur();') >= 0);
  check('locked gate runs before any drag is created',
    serve.indexOf('__shotsLocked&&window.__shotsLocked())return;') >= 0 &&
    serve.indexOf('__shotsLocked&&window.__shotsLocked())return;') <
      serve.indexOf('drag={kind:"new"'));
  check('live delete keeps the sheet open',
    serve.indexOf('__shotsDropOne(fid);if(window.__shotsSheetSet)' +
      'window.__shotsSheetSet(true);') >= 0);
  check('select opens the sheet and focuses the note',
    serve.indexOf('__shotsSheetSet)window.__shotsSheetSet(true);') >= 0 &&
    serve.indexOf('mark-"+id') >= 0 &&
    serve.indexOf('scrollIntoView') >= 0);
  check('double-tap tracker ships ahead of the toggle-off',
    serve.indexOf('__shotsLastTap') >= 0 &&
    serve.indexOf('__shotsLastTap.t<400') >= 0 &&
    serve.indexOf('window.__shotsLastTap={id:id,t:Date.now()};') >= 0 &&
    serve.indexOf('window.__shotsLastTap={id:id,t:Date.now()};') <
      serve.indexOf('if(was&&!__dbl)return;'));
  check('bare toggle-off is gone, guarded toggle ships',
    serve.indexOf('if(was)return;') < 0 &&
    serve.indexOf('if(was&&!__dbl)return;') >= 0);
  check('select gates the picture trash on unlocked',
    serve.indexOf('__shotsLocked&&window.__shotsLocked()))' +
      'xfs[k].classList.add("show")') >= 0);
  check('card-focus listener ships with control guard',
    serve.indexOf('__shotsCardFocus') >= 0 &&
    serve.indexOf('article.mark-card') >= 0 &&
    serve.indexOf('input,textarea,button,select,a') >= 0);
  check('redirect takes edit (sheet stays open for no-JS deletes)',
    serve.indexOf('def _shots_redirect(self, img, edit=None):') >= 0 &&
    serve.indexOf('return self._shots_redirect(img, edit=first[0] if first else None)') >= 0);

  // ---- live legs on a scratch frame ----
  var proc = cp.spawn('python3', [SERVE, '--port', String(PORT)], { cwd: REPO });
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
    if (!ready) throw new Error('server never came up');
    writeScratchPngTo(IMG);

    // Two marks via the no-JS form path (303, no JSON).
    var c1 = await httpPost('/shots/annotate',
      { img: IMG, kind: 'rectbox', x0: '10', y0: '10', x1: '40', y1: '30', text: 'first' }, false);
    var c2 = await httpPost('/shots/annotate',
      { img: IMG, kind: 'rectbox', x0: '60', y0: '10', x1: '90', y1: '30', text: 'second' }, false);
    check('no-JS creates redirect (303)', c1.status === 303 && c2.status === 303);
    var notesRes = await httpGet('/api/shots/notes?img=' + encodeURIComponent(IMG));
    var ids = JSON.parse(notesRes.text).notes.map(function (n) { return n.id; });
    check('two marks recorded', ids.length === 2);

    // No-JS delete of the first mark keeps the sheet open on the second.
    var del = await httpPost('/shots/annotate',
      { img: IMG, kind: 'delete', id: String(ids[0]) }, false);
    var loc = (del.headers.location || '');
    check('no-JS delete 303s to &edit=<first-remaining>',
      del.status === 303 && loc.indexOf('&edit=' + ids[1]) >= 0);
    var kept = await httpGet(loc);
    check('kept sheet renders open with the remaining card',
      kept.status === 200 &&
      kept.text.indexOf('<footer id=marks-sheet class=open>') >= 0 &&
      kept.text.indexOf('>second</textarea>') >= 0 &&
      kept.text.indexOf('>first</textarea>') < 0);

    // Deleting the last mark drops &edit and renders the sheet closed.
    var delLast = await httpPost('/shots/annotate',
      { img: IMG, kind: 'delete', id: String(ids[1]) }, false);
    var locLast = (delLast.headers.location || '');
    check('last delete 303s without &edit',
      delLast.status === 303 && locLast.indexOf('&edit=') < 0);
    var closed = await httpGet(locLast);
    check('empty sheet renders closed',
      closed.status === 200 &&
      closed.text.indexOf('<footer id=marks-sheet>') >= 0);

    // Fetch (live) delete still answers JSON ok.
    var c3 = await httpPost('/shots/annotate',
      { img: IMG, kind: 'rectbox', x0: '10', y0: '10', x1: '40', y1: '30', text: 'live' }, true);
    var dj = JSON.parse(c3.text);
    var delLive = await httpPost('/shots/annotate',
      { img: IMG, kind: 'delete', id: String(dj.id) }, true);
    check('live delete answers JSON ok',
      delLive.status === 200 && JSON.parse(delLive.text).ok === true);

    // Card-focus IIFE runs in vm: card click focuses, control click does not.
    var view = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    var blocks = scriptBlocks(view.text).filter(function (s) {
      return s.indexOf('__shotsCardFocus') >= 0;
    });
    check('card-focus script served exactly once', blocks.length === 1);
    var sandbox = {
      window: {},
      document: {
        _click: null,
        addEventListener: function (t, fn) { if (t === 'click') this._click = fn; }
      }
    };
    vm.createContext(sandbox);
    vm.runInContext(blocks[0], sandbox);
    var focused = [];
    var ta = { focus: function () { focused.push('ta'); } };
    var card = {
      querySelector: function (sel) { return sel === 'textarea[name=text]' ? ta : null; },
      closest: function (sel) { return sel === 'article.mark-card' ? card : null; }
    };
    sandbox.document._click({ target: {
      closest: function (sel) {
        if (sel === 'article.mark-card') return card;
        return null;
      }
    } });
    var cardFocused = focused.length === 1;
    focused = [];
    sandbox.document._click({ target: {
      closest: function (sel) {
        if (sel === 'input,textarea,button,select,a') return { kind: 'button' };
        if (sel === 'article.mark-card') return card;
        return null;
      }
    } });
    check('card click focuses its textarea, control click does not',
      cardFocused && focused.length === 0);
    var selBlocks = scriptBlocks(view.text).filter(function (s) {
      return s.indexOf('window.__shotsSelect') >= 0;
    });
    check('select script served exactly once', selBlocks.length === 1);
    var nowMs = 1000, sheetCalls = [], focusCalls = [], rectSel = false;
    var rectStub = {
      getAttribute: function (n) { return n === 'data-id' ? '7' : null; },
      classList: {
        contains: function (c) { return c === 'selected' && rectSel; },
        add: function (c) { if (c === 'selected') rectSel = true; },
        remove: function (c) { if (c === 'selected') rectSel = false; }
      }
    };
    var taStub = { focus: function () { focusCalls.push(nowMs); } };
    var cardStub = {
      scrollIntoView: function () {},
      querySelector: function (sel) { return sel === 'textarea[name=text]' ? taStub : null; }
    };
    var frameStub = {
      querySelector: function (sel) { return sel === '.rect[data-id="7"]' ? rectStub : null; },
      querySelectorAll: function () { return []; }
    };
    var selSandbox = {
      window: { __shotsSheetSet: function (o) { sheetCalls.push(o); } },
      Date: { now: function () { return nowMs; } },
      document: {
        body: { classList: { add: function () {} } },
        querySelectorAll: function () { return [rectStub]; },
        getElementById: function (id) {
          if (id === 'shot-frame') return frameStub;
          if (id === 'mark-7') return cardStub;
          return null;
        },
        _click: null,
        addEventListener: function (t, fn) { if (t === 'click') this._click = fn; }
      }
    };
    vm.createContext(selSandbox);
    vm.runInContext(selBlocks[0], selSandbox);
    function tapRect() {
      selSandbox.document._click({ target: {
        closest: function (sel) {
          if (sel === '.rect[data-id]') return rectStub;
          return null;
        }
      } });
    }
    tapRect();
    var afterFirst = sheetCalls.length === 1 && focusCalls.length === 1 && rectSel;
    nowMs = 1200; tapRect();
    check('rapid second tap re-selects, reopens sheet, refocuses',
      afterFirst && sheetCalls.length === 2 && focusCalls.length === 2 && rectSel);
    nowMs = 5000; tapRect();
    check('spaced tap still deselects with no sheet/focus calls',
      sheetCalls.length === 2 && focusCalls.length === 2 && !rectSel);
    nowMs = 5100; tapRect();
    check('tap after deselect selects again',
      sheetCalls.length === 3 && focusCalls.length === 3 && rectSel);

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
  console.log('PASS: sheet stays open, tap-card focuses, lock replaces draw (CLAIM-1123); double-tap refocuses (CLAIM-1125)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
