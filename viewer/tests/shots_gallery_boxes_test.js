'use strict';
// CLAIM-1121: gallery thumbs show plain red boxes and nothing else.
// Each rect note renders one server-side <span class=g-rect> with
// percentage offsets (resolution-independent at any thumb width,
// pointer-events:none so taps fall through to the frame link). No
// handles, labels, delete buttons or other edit affordances in gallery.
// The Copy-id text is single-line (no line breaks).
//
// Live: spawns the real server, creates a rect mark via /shots/annotate,
// fetches /shots/ and asserts the overlay + cascade + copy text.
// Run: node viewer/tests/shots_gallery_boxes_test.js   (exit 0 = pass)
var http = require('http');
var path = require('path');
var cp = require('child_process');
var vm = require('vm');

var REPO = path.join(__dirname, '..', '..');
var SERVE = path.join(REPO, 'tools', 'serve.py');
var IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
var NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');
var IMG = 'scratch_gallery.png';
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
    if (fs.existsSync(path.join(IMG_DIR, IMG))) fs.unlinkSync(path.join(IMG_DIR, IMG));
    var sc = path.join(NOTES_DIR, IMG + '.json');
    if (fs.existsSync(sc)) fs.unlinkSync(sc);
  } catch (e) { /* best effort */ }
}
var PORT = 18251;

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
    check('gallery server answers on temp port', ready);
    if (!ready) throw new Error('server never came up');
    writeScratchPngTo(IMG, 200, 100);

    // One rect mark on a 200x100 frame: (10,20)-(60,50) -> 5/20/25/30 %.
    var created = await httpPost('/shots/annotate', {
      img: IMG, kind: 'rectbox', x0: '10', y0: '20', x1: '60', y1: '50',
      text: 'gallery box'
    });
    check('rectbox annotate 200', created.status === 200);

    var gal = await httpGet('/shots/');
    check('gallery 200', gal.status === 200);
    var css = styleText(gal.text);

    // The scratch card's thumb carries exactly the percentage red box.
    check('thumb renders the rect as a percentage g-rect',
      gal.text.indexOf('<span class=g-rect ' +
        'style="left:5.00%;top:20.00%;width:25.00%;height:30.00%">') >= 0);
    // Boxes only: no edit affordances anywhere in gallery markup.
    var noCss = gal.text.replace(/<style>[\s\S]*?<\/style>/, '');
    check('gallery has no handles, labels or mark controls',
      noCss.indexOf('class=handle') < 0 &&
      noCss.indexOf('data-lbl') < 0 &&
      noCss.indexOf('class=rect') < 0 &&
      noCss.indexOf('mark-x') < 0 &&
      noCss.indexOf('mark-card') < 0);
    // Cascade: thumb is the positioned ancestor; boxes never eat taps.
    check('g-rect cascade served (relative thumb, absolute red, click-through)',
      css.indexOf('.shot-thumb{position:relative;display:inline-block}') >= 0 &&
      css.indexOf('.g-rect{position:absolute;border:2px solid #e33;') >= 0 &&
      css.indexOf('pointer-events:none') >= 0);

    // CLAIM-1127: the N-notes affordance is a native <details> disclosure
    // (zero JS) listing every note text under the frame summary.
    check('N-notes expands note texts via details disclosure',
      gal.text.indexOf('<details class=frame-notes>') >= 0 &&
      gal.text.indexOf('<summary class=shot-dims>200x100 px, 1 notes</summary>') >= 0 &&
      gal.text.indexOf('<li>#1 \u2014 gallery box</li>') >= 0 &&
      gal.text.indexOf('.frame-notes>summary{cursor:pointer}') >= 0);
    // Copy-id text is one line: execute the served builder, no newline out.
    var fn = /window\.__shotsCopyText=function\(id\)\{[\s\S]*?\};/.exec(gal.text);
    check('copy builder served', !!fn);
    if (fn) {
      var sb = { window: {}, document: { querySelector: function () { return null; } } };
      vm.createContext(sb);
      vm.runInContext(fn[0], sb);
      var t = sb.window.__shotsCopyText(IMG);
      check('copy text carries the frame id with no line breaks',
        t.indexOf(IMG) >= 0 && t.indexOf('\n') < 0 && t.indexOf('\r') < 0);
      var enc = encodeURIComponent(IMG);
      var iJsonPath = t.indexOf('tools/shots/notes/' + IMG + '.json');
      var iJsonUrl = t.indexOf('/api/shots/notes?img=' + enc);
      var iImgPath = t.indexOf('tools/shots/img/' + IMG);
      var iViewUrl = t.indexOf('/shots/view?img=' + enc);
      check('copy text puts JSON data before the image/frame',
        iJsonPath >= 0 && iJsonUrl > iJsonPath &&
        iImgPath > iJsonUrl && iViewUrl > iImgPath);
    }

    var bad = 0;
    scriptBlocks(gal.text).forEach(function (src) {
      try { new vm.Script(src, {}); }
      catch (e) { bad++; console.error('  parse: ' + e.message); }
    });
    check('all served gallery script elements parse (vm.Script)', bad === 0);
  } finally {
    try { proc.kill(); } catch (e) { /* already dead or never spawned */ }
    removeScratchPng();
  }
}

main().then(function () {
  if (failures) process.exit(1);
  console.log('PASS: gallery red boxes only + single-line copy (CLAIM-1121)');
}, function (e) {
  console.error('HARNESS-FAIL', e);
  process.exit(1);
});
