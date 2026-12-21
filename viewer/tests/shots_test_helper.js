'use strict';
// Shared hermetic helpers for viewer/tests/shots_*_test.js (CLAIM-1055, CLAIM-1107).
// Creates tools/shots/img on demand so tests run cleanly on fresh checkouts.
const cp = require('child_process');
const fs = require('fs');
const http = require('http');
const path = require('path');
const zlib = require('zlib');

const REPO = path.join(__dirname, '..', '..');
const IMG_DIR = path.join(REPO, 'tools', 'shots', 'img');
const NOTES_DIR = path.join(REPO, 'tools', 'shots', 'notes');

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    t[i] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let cd = 0xffffffff;
  for (let j = 0; j < buf.length; j++) cd = CRC_TABLE[(cd ^ buf[j]) & 0xff] ^ (cd >>> 8);
  return (cd ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

function writeScratchPngTo(name, width = 160, height = 120) {
  const W = width || 160;
  const H = height || 120;
  const rowLen = 1 + W * 3;
  const raw = Buffer.alloc(H * rowLen);
  let seed = 0x9e3779b9;
  for (let i = 0; i < raw.length; i++) {
    seed = (seed * 1103515245 + 12345) & 0x7fffffff;
    raw[i] = (seed >> 16) & 0xff;
  }
  for (let y = 0; y < H; y++) raw[y * rowLen] = 0;
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(W, 0);
  ihdr.writeUInt32BE(H, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const png = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', zlib.deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
  fs.mkdirSync(IMG_DIR, { recursive: true });
  fs.writeFileSync(path.join(IMG_DIR, name), png);
}

function removeScratchFiles(names) {
  const list = Array.isArray(names) ? names : [names];
  for (const name of list) {
    if (!name) continue;
    try {
      const imgPath = path.join(IMG_DIR, name);
      if (fs.existsSync(imgPath)) fs.unlinkSync(imgPath);
      const scPath = path.join(NOTES_DIR, name + '.json');
      if (fs.existsSync(scPath)) fs.unlinkSync(scPath);
    } catch (_) { /* best effort */ }
  }
}

function scriptBlocks(html) {
  const out = [];
  let pos = 0;
  while (true) {
    const a = html.indexOf('<script>', pos);
    if (a < 0) break;
    const b = html.indexOf('</script>', a);
    if (b < 0) break;
    out.push(html.slice(a + 8, b));
    pos = b + 9;
  }
  return out;
}

function styleText(html) {
  const m = html.match(/<style>([\s\S]*?)<\/style>/);
  return m ? m[1] : '';
}

function createHttpClient(port, timeoutMs = 5000) {
  function httpGet(p) {
    return new Promise((resolve, reject) => {
      const req = http.get({ host: '127.0.0.1', port, path: p }, (r) => {
        let b = '';
        r.on('data', (c) => { b += c; });
        r.on('end', () => { resolve({ status: r.statusCode, text: b, headers: r.headers }); });
      });
      req.setTimeout(timeoutMs, () => {
        req.destroy(new Error('httpGet timeout: GET ' + p));
      });
      req.on('error', reject);
    });
  }
  function httpPost(p, fields) {
    return new Promise((resolve, reject) => {
      const body = Object.keys(fields).map((k) => (
        encodeURIComponent(k) + '=' + encodeURIComponent(fields[k])
      )).join('&');
      const req = http.request({
        host: '127.0.0.1',
        port,
        path: p,
        method: 'POST',
        headers: {
          'Content-Type': 'application/x-www-form-urlencoded',
          'Content-Length': Buffer.byteLength(body),
          'X-Requested-With': 'fetch',
        },
      }, (r) => {
        let b = '';
        r.on('data', (c) => { b += c; });
        r.on('end', () => { resolve({ status: r.statusCode, text: b, headers: r.headers }); });
      });
      req.setTimeout(timeoutMs, () => {
        req.destroy(new Error('httpPost timeout: POST ' + p));
      });
      req.on('error', reject);
      req.write(body);
      req.end();
    });
  }
  return { httpGet, httpPost };
}

function createServerGuards(port) {
  const tail = [];
  function rememberStderr(chunk) {
    const parts = String(chunk).split('\n');
    for (let i = 0; i < parts.length; i++) tail.push(parts[i]);
    while (tail.length > 20) tail.shift();
  }
  function dumpStderrTail() {
    if (tail.length) {
      console.error('[serve stderr, last ' + tail.length + ' lines]');
      console.error(tail.join('\n'));
    } else {
      console.error('[serve stderr: empty]');
    }
  }
  function squatHint() {
    let pid = '';
    try {
      pid = String(cp.execFileSync('lsof', ['-ti', ':' + port],
        { stdio: ['ignore', 'pipe', 'ignore'] })).trim();
    } catch (_) { /* lsof absent or no match — hint stays generic */ }
    return pid
      ? 'kill ' + pid.split(/\s+/)[0] + '  (lsof -ti :' + port + ')'
      : 'lsof -ti :' + port + ' | xargs kill';
  }
  function probePortSquatter() {
    return new Promise((resolve) => {
      const req = http.get({ host: '127.0.0.1', port, path: '/shots/' }, (res) => {
        res.resume();
        resolve(true);
      });
      req.setTimeout(2000, () => { req.destroy(); resolve(false); });
      req.on('error', () => { resolve(false); });
    });
  }
  return { rememberStderr, dumpStderrTail, squatHint, probePortSquatter };
}

module.exports = {
  IMG_DIR,
  NOTES_DIR,
  writeScratchPngTo,
  removeScratchFiles,
  scriptBlocks,
  styleText,
  createHttpClient,
  createServerGuards,
};
