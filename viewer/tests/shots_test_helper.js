'use strict';
// Shared hermetic scratch-PNG helper for viewer/tests/shots_*_test.js (CLAIM-1107).
// Creates tools/shots/img on demand so tests run cleanly on fresh checkouts.
const fs = require('fs');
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

module.exports = {
  IMG_DIR,
  NOTES_DIR,
  writeScratchPngTo,
  removeScratchFiles,
};
