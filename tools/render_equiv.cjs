// Render-equivalence harness: load /viewer/ twice — once with the vendored
// importmap (three.module.js + core + addons), once with the esbuild bundle —
// load the same .vir into both, force a render, and hash the WebGL canvas
// pixels. Exit 0 iff the pixel hashes match (render-equivalent).
//
// Usage: node tools/render_equiv.cjs [model.vir]
// Requires tools/serve.py running (it starts its own server if needed via PORT).
'use strict';
const path = require('path');
const fs = require('fs');
const ROOT = path.join(__dirname, '..');
const ARCH_DIR = process.arch === 'arm64' ? 'aarch64-linux-gnu' : 'x86_64-linux-gnu';
process.env.NODE_PATH = path.join(ROOT, 'tools/playwright/node_modules');
process.env.PLAYWRIGHT_BROWSERS_PATH = path.join(ROOT, 'tools/playwright/browsers');
const libdir = path.join(ROOT, 'tools/chromium-libs/root/usr/lib', ARCH_DIR);
if (fs.existsSync(libdir)) {
  process.env.LD_LIBRARY_PATH = libdir + (process.env.LD_LIBRARY_PATH ? ':' + process.env.LD_LIBRARY_PATH : '');
}
const fontsConf = path.join(ROOT, 'tools/chromium-libs/fonts.conf');
if (fs.existsSync(fontsConf)) process.env.FONTCONFIG_FILE = fontsConf;
require('module').Module._initPaths();
const { chromium } = require('playwright');

const REPO = path.join(__dirname, '..');
const MODEL = process.argv[2] || path.join(REPO, 'target', 'benchy.vir');
const BUNDLE = process.env.VIEWER_BUNDLE || path.join(REPO, 'viewer', 'viewer_bundle.js');

async function pixelHash(page, modelPath) {
  await page.goto('http://127.0.0.1:8081/viewer/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => window.__viewerReady, null, { timeout: 90000 });
  // load the model through the file input
  const input = await page.$('#file-picker');
  await input.setInputFiles(modelPath);
  await page.waitForFunction(() => window.__viewerReady && window.__viewerReady.layers > 0, null, { timeout: 90000 });
  // force a render and read pixels synchronously in the same task
  return await page.evaluate(() => {
    return new Promise((resolve) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          const src = document.querySelector('#viewport-container canvas') || document.querySelector('canvas');
          if (!src) return resolve('NOCANVAS');
          const c = document.createElement('canvas');
          c.width = src.width; c.height = src.height;
          const ctx = c.getContext('2d');
          ctx.drawImage(src, 0, 0);
          const d = ctx.getImageData(0, 0, c.width, c.height).data;
          // FNV-1a over the pixel bytes + length
          let h = 0x811c9dc5 >>> 0;
          for (let i = 0; i < d.length; i++) { h ^= d[i]; h = Math.imul(h, 0x01000193) >>> 0; }
          resolve(`${c.width}x${c.height}:${h.toString(16)}:${d.length}`);
        });
      });
    });
  });
}

(async () => {
  const browser = await chromium.launch();
  try {
    // variant A: vendored importmap (original page)
    let page = await browser.newPage({ viewport: { width: 1024, height: 768 } });
    const hashA = await pixelHash(page, MODEL);
    await page.close();
    // variant B: bundle injected by rewriting index.html on the fly
    page = await browser.newPage({ viewport: { width: 1024, height: 768 } });
    await page.route('**/viewer/index.html', async (route) => {
      const res = await route.fetch();
      let html = await res.text();
      html = html.replace(/<script type="importmap">[\s\S]*?<\/script>/, '')
        .replace(/<script type="module">[\s\S]*?<\/script>/,
          `<script type="module" src="/viewer_bundle.js"></script>`);
      await route.fulfill({ response: res, body: html });
    });
    await page.route('**/viewer_bundle.js', (route) =>
      route.fulfill({ body: fs.readFileSync(BUNDLE), contentType: 'text/javascript' }));
    const hashB = await pixelHash(page, MODEL);
    await page.close();
    console.log('vendor :', hashA);
    console.log('bundle :', hashB);
    const blank = hashA.endsWith(':0:1947648');
    if (hashA === hashB && hashA !== 'NOCANVAS' && !blank) {
      console.log('RENDER-EQUIV: PASS (pixel-identical)');
      process.exit(0);
    }
    console.error('RENDER-EQUIV: FAIL');
    process.exit(1);
  } finally {
    await browser.close();
  }
})();
