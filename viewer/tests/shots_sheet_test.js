'use strict';
// CLAIM-1120: bottom-sheet marks footer with one card per mark.
// The Marks table/rows, pencil buttons and bottom #mark-editor are gone:
// the view page serves a fixed footer#marks-sheet (collapsed to an 82px
// peek: 47px toggle + 35px identity head, slides up OVER the image)
// slides up OVER the image) whose .mark-cards list holds one article per
// mark -- id + cropped range preview on the left, Delete + inline textarea
// on the right. The image fits the page under the header toolbar and never
// reserves height for the sheet.
//
// Live: spawns the real server, creates a rect mark via /shots/annotate,
// fetches the view page and asserts sheet markup + cascade + script parse.
// Run: node viewer/tests/shots_sheet_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_sheet.png';
var IMG_EMPTY = 'scratch_sheet_empty.png';
function writeScratchPngTo(name, W, H) {
  var fs = require('fs'), zlib = require('zlib');
  var rowLen = 1 + W * 3, raw = Buffer.alloc(H * rowLen);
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
    [IMG, IMG_EMPTY].forEach(function (n) {
      if (fs.existsSync(path.join(IMG_DIR, n))) fs.unlinkSync(path.join(IMG_DIR, n));
      var sc = path.join(NOTES_DIR, n + '.json');
      if (fs.existsSync(sc)) fs.unlinkSync(sc);
    });
  } catch (e) { /* best effort */ }
}
var PORT = 18248;

var REQ_TIMEOUT_MS = 5000;
function httpGet(p) {
  return new Promise(function (resolve, reject) {
    var req = http.get({ host: '127.0.0.1', port: PORT, path: p }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b }); });
    });
    req.setTimeout(REQ_TIMEOUT_MS, function () {
      req.destroy(new Error('httpGet timeout: GET ' + p));
    });
    req.on('error', reject);
  });
}
function httpPost(p, fields) {
  return new Promise(function (resolve, reject) {
    var body = Object.keys(fields).map(function (k) {
      return encodeURIComponent(k) + '=' + encodeURIComponent(fields[k]);
    }).join('&');
    var req = http.request({
      host: '127.0.0.1', port: PORT, path: p, method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded',
        'Content-Length': Buffer.byteLength(body),
        'X-Requested-With': 'fetch' }
    }, function (r) {
      var b = '';
      r.on('data', function (c) { b += c; });
      r.on('end', function () { resolve({ status: r.statusCode, text: b }); });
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
function styleText(html) {
  var m = html.match(/<style>([\s\S]*?)<\/style>/);
  return m ? m[1] : '';
}

var failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

async function main() {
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
    writeScratchPngTo(IMG, 200, 100);
    writeScratchPngTo(IMG_EMPTY, 200, 100);

    // Create one rect mark through the same endpoint the draw form uses.
    var created = await httpPost('/shots/annotate', {
      img: IMG, kind: 'rectbox', x0: '10', y0: '20', x1: '60', y1: '50',
      text: 'hello card'
    });
    check('rectbox annotate 200', created.status === 200);
    var dj = null;
    try { dj = JSON.parse(created.text); } catch (e) { /* non-JSON */ }
    check('rectbox answers JSON ok + id', !!(dj && dj.ok && dj.id !== undefined));

    var view = await httpGet('/shots/view?img=' + encodeURIComponent(IMG));
    check('view 200', view.status === 200);
    var css = styleText(view.text);

    // Sheet shell: fixed overlay footer, toggle + label + panel.
    check('footer sheet shell served',
      view.text.indexOf('<footer id=marks-sheet') >= 0 &&
      view.text.indexOf('id=marks-sheet-toggle') >= 0 &&
      view.text.indexOf('<div id=marks-sheet-head><button type=button data-copy=') >= 0 &&
      view.text.indexOf('<div id=marks-sheet-head><span') < 0 &&
      view.text.indexOf('id=marks-sheet-label') >= 0 &&
      view.text.indexOf('id=marks-sheet-panel') >= 0 &&
      view.text.indexOf('id=marks-list') >= 0 &&
      view.text.indexOf('class=mark-cards') >= 0);
    check('updated stamp is the panel first line, no top details (1130)',
      view.text.indexOf('<details class=frame-meta>') < 0 &&
      view.text.indexOf('class=sheet-updated') >= 0 &&
      view.text.indexOf('class=sheet-file') >= 0 &&
      view.text.indexOf('id=marks-sheet-panel') <
        view.text.indexOf('class=sheet-updated') &&
      view.text.indexOf('class=sheet-updated') <
        view.text.indexOf('class=sheet-file') &&
      view.text.indexOf('class=sheet-file') <
        view.text.indexOf('id=marks-list'));
    check('sheet is a fixed bottom overlay that never takes layout height',
      css.indexOf('#marks-sheet{position:fixed;') >= 0 &&
      css.indexOf('translateY(calc(100% - 82px))') >= 0);
    check('sheet panel is its own bounded scroller',
      css.indexOf('#marks-sheet-panel{max-height:68dvh;overflow-y:auto;') >= 0);
    check('image grid is a flex column with the toolbar ordered above the frame',
      css.indexOf(' body.shots-view .review-grid{display:flex;flex-direction:column;' +
        'overflow-y:auto;overflow-x:hidden;padding-bottom:58px}') >= 0 &&
      css.indexOf('body.shots-view .review-side{order:-1;') >= 0);
    check('sheet toggle script ships (__shotsSheetSet)',
      view.text.indexOf('__shotsSheetSet') >= 0 &&
      view.text.indexOf('#marks-sheet-toggle') >= 0);

    // One card per mark: id + preview left, delete + textarea right.
    check('mark renders as one card with id + preview + geometry',
      view.text.indexOf('article class=mark-card') >= 0 &&
      view.text.indexOf('mark-id') >= 0 &&
      view.text.indexOf('#1 rect') >= 0 &&
      view.text.indexOf('class=mark-preview') >= 0 &&
      view.text.indexOf('(10,20)-(60,50) px') >= 0);
    check('preview is a fitted crop: box px + image offsets inline',
      /mark-preview style="width:[\d.]+px;height:[\d.]+px/.test(view.text) &&
      /left:-?[\d.]+px;top:-?[\d.]+px/.test(view.text));
    check('card right column: Delete button + inline note textarea, no Edit',
      view.text.indexOf('form class=mark-edit') >= 0 &&
      view.text.indexOf('data-edit=') >= 0 &&
      view.text.indexOf('<textarea name=text') >= 0 &&
      view.text.indexOf('>hello card</textarea>') >= 0 &&
      view.text.indexOf('data-del') >= 0 &&
      view.text.indexOf('>Delete</button>') >= 0);
    // Old SHOTS_CSS blocks keep dead style rules (append-only); scope the
    // absence pins to markup + scripts, not the served cascade.
    var noCss = view.text.replace(/<style>[\s\S]*?<\/style>/, '');
    check('no Edit affordances anywhere in markup or view scripts',
      noCss.indexOf('>Edit</a>') < 0 &&
      noCss.indexOf('data-mark-edit') < 0 &&
      noCss.indexOf('mark-edit-open') < 0 &&
      noCss.indexOf('data-edit-open') < 0 &&
      noCss.indexOf('id=mark-editor') < 0 &&
      noCss.indexOf('__shotsMarkEdit') < 0 &&
      noCss.indexOf('class=table-wrap') < 0 &&
      noCss.indexOf('<table') < 0);
    check('card textareas keep the 16px no-zoom floor',
      css.indexOf('.mark-card-side textarea{') >= 0 &&
      css.indexOf('font-size:16px') >= 0);
    check('Delete sits bottom-right of the card, note on top (BROKEN-1132)',
      css.indexOf('.mark-card-side .mark-edit{order:1}') >= 0 &&
      css.indexOf('.mark-card-side .mark-del{order:2;align-self:flex-end') >= 0 &&
      view.text.indexOf('form class=mark-del') >= 0 &&
      view.text.indexOf('<textarea name=text') >= 0);

    // Live layer targets the cards.
    check('live layer ships card sync (__shotsPrevSync) and textarea sig',
      view.text.indexOf('__shotsPrevSync') >= 0 &&
      view.text.indexOf('querySelectorAll("input,textarea")') >= 0 &&
      view.text.indexOf('textarea[name=text]') >= 0 &&
      view.text.indexOf('article.mark-card') >= 0);

    // No-JS fallback: ?edit=N renders the sheet open.
    var editView = await httpGet('/shots/view?img=' + encodeURIComponent(IMG) +
      '&edit=' + encodeURIComponent(String(dj ? dj.id : 1)));
    check('?edit=N renders the sheet open server-side',
      editView.status === 200 &&
      editView.text.indexOf('<footer id=marks-sheet class=open>') >= 0 &&
      editView.text.indexOf('aria-expanded="true"') >= 0);

    // Empty frame: cards container carries the empty state.
    var emptyView = await httpGet('/shots/view?img=' + encodeURIComponent(IMG_EMPTY));
    check('empty frame renders cards empty state',
      emptyView.status === 200 &&
      emptyView.text.indexOf('class=mark-cards') >= 0 &&
      emptyView.text.indexOf('<p class=shots-empty>') >= 0 &&
      emptyView.text.indexOf('Marks (0)') >= 0);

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
  console.log('PASS: bottom-sheet marks footer + cards (CLAIM-1120)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
