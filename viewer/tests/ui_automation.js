#!/usr/bin/env node
/**
 * Playwright UI automation for the VectraFW Thermal HIL Visualizer.
 *
 * Verifies, against a running viewer (default http://localhost:8080/):
 *   boot (.vir fallback load, WebGL renderer), STL ghost overlay
 *   (/api/model.stl), mobile (390px) topbar overflow "⋯" menu,
 *   page horizontal overflow, server-side /api/errors, and console/page errors.
 *   (Reference/G-code split view was removed; G-code diffing lives in
 *   scripts/diff_* + tests/fixtures, not in the viewer.)
 *
 * Setup (once, APP-LOCAL in tools/ — never /tmp, never system-wide):
 *   npm --prefix tools/playwright install
 *   PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
 *     npx --prefix tools/playwright playwright install chromium
 *   (tools/playwright/package.json pins playwright@1.64.1; node_modules/ and
 *    browsers/ are git-ignored — only the manifests + lockfile are committed)
 *
 * Run:
 *   python3 viewer/server.py &          # serve the viewer on :8080
 *   bash tools/run_ui_gate.sh            # sets NODE_PATH + PLAYWRIGHT_BROWSERS_PATH
 *                                        # (+ local chromium libs via PW_LIBS_DIR)
 * or directly from the repo root:
 *   NODE_PATH=$PWD/tools/playwright/node_modules \
 *   PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
 *     node viewer/tests/ui_automation.js
 *
 * Env overrides: VIEWER_URL (default http://localhost:8080/),
 *                SHOTS_DIR  (default /home/fff/.ui-shots),
 *                BENCHY_VIR (default <repo>/viewer/benchy.vir)
 *
 * Exit 0 = all checks passed. Screenshots + results.json land in SHOTS_DIR.
 */
'use strict';

const path = require('path');
const fs = require('fs');

const { chromium } = require('playwright');

const BASE = process.env.VIEWER_URL || 'http://localhost:8080/';
const REPO = path.join(__dirname, '..', '..');
const SHOTS = process.env.SHOTS_DIR || '/home/fff/.ui-shots';
const BENCHY_VIR = process.env.BENCHY_VIR || path.join(REPO, 'viewer', 'benchy.vir');
fs.mkdirSync(SHOTS, { recursive: true });

const results = [];
function rec(name, ok, detail) {
  results.push({ name, ok: !!ok, detail: detail || '' });
  console.log(`${ok ? '  ok  ' : '  FAIL'} ${name}${detail ? '  (' + detail + ')' : ''}`);
}

(async () => {
  const browser = await chromium.launch({
    headless: true,
    args: ['--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--no-sandbox'],
  });
  // Wide desktop viewport: at narrower widths the topbar legitimately overflows
  // into the ⋯ menu (tested at 390px below).
  const page = await browser.newPage({ viewport: { width: 1680, height: 1000 } });
  // SwiftShader frames are slow — screenshots need the compositor idle, so they
  // are non-fatal (a timeout must not abort the logic checks)
  const shot = async (name) => {
    try { await page.screenshot({ path: path.join(SHOTS, name), timeout: 20000, animations: 'disabled' }); }
    catch (e) { console.log('  (screenshot skipped: ' + name + ')'); }
  };
  // After boot, freeze the rAF loop: state checks are DOM-based, and a busy
  // WebGL loop under SwiftShader starves the compositor (screenshots time out).
  const freezeLoop = () => page.evaluate(() => { window.requestAnimationFrame = () => 0; });

  const consoleErrors = [];
  page.on('console', (m) => { if (m.type() === 'error') consoleErrors.push(m.text()); });
  page.on('pageerror', (e) => consoleErrors.push('PAGEERROR: ' + e.message));

  // DOM-level click (bypasses the compositor hit-test, which starves under
  // SwiftShader) + a real elementFromPoint hit-test to prove clickability.
  const click = (sel) => page.evaluate((s) => { document.querySelector(s).click(); }, sel);
  const hitTest = (sel) => page.evaluate((s) => {
    const el = document.querySelector(s);
    const r = el.getBoundingClientRect();
    const at = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return { pointerEvents: getComputedStyle(el).pointerEvents, hit: !!(at && (at === el || el.contains(at) || at.contains(el))) };
  }, sel);

  await page.goto(BASE, { waitUntil: 'domcontentloaded', timeout: 30000 });
  // THREE comes from a CDN <script> — wait for it explicitly instead of the
  // 'load' event (which also waits for wasm/binaries and can stall)
  await page.waitForFunction(() => typeof THREE !== 'undefined', null, { timeout: 30000 }).catch(() => {});

  // T1: boot — .vir fallback load populates parsedLayers, WebGL context exists
  let booted = true;
  try {
    // layers stream in progressively — wait for the bulk of benchy (211 layers)
    await page.waitForFunction(() => (typeof parsedLayers !== 'undefined') && parsedLayers.length >= 100, null, { timeout: 60000 });
  } catch (e) {
    try {
      await page.waitForFunction(() => (typeof parsedLayers !== 'undefined') && parsedLayers.length > 0, null, { timeout: 10000 });
    } catch (e2) { booted = false; }
  }
  rec('boot: parsedLayers populated from benchy.vir fallback', booted, booted ? `${await page.evaluate(() => parsedLayers.length)} layers` : 'timeout');
  rec('boot: WebGL renderer + scene exist', await page.evaluate(() => typeof renderer !== 'undefined' && !!renderer && !!scene && !!camera));
  const errorsBefore = await page.evaluate(async () => (await (await fetch('/api/errors')).json()).errors.length);
  await freezeLoop();
  await page.waitForTimeout(300);
  await shot('01_desktop_boot.png');

  // T2: reference split view removed — assert absence, STL ghost present instead.
  // (G-code diffing lives in scripts/diff_* + tests/fixtures, not in the viewer.)
  rec('no-compare: secondary pane removed', await page.evaluate(() => !document.getElementById('viewport-secondary')));
  rec('no-compare: compare/diff buttons removed', await page.evaluate(() => !document.getElementById('btn-comparison-mode') && !document.getElementById('btn-vp-diff') && !document.getElementById('btn-sync-views') && !document.getElementById('btn-swap-compare') && !document.getElementById('btn-contrast-diff') && !document.getElementById('btn-load-reference')));
  rec('no-compare: no reference globals', await page.evaluate(() => typeof comparisonActive === 'undefined' && typeof refRenderer === 'undefined' && typeof refLayers === 'undefined' && typeof syncReferenceLayers === 'undefined' && typeof updateDiffOverlay === 'undefined' && typeof parseGcodeReference === 'undefined'));
  rec('ghost: overlay UI present (STL preview)', await page.evaluate(() => !!(document.getElementById('ghost-mode-full') && document.getElementById('ghost-mode-range') && document.getElementById('ghost-mode-off') && document.getElementById('ghost-status'))));
  rec('ghost: GhostOverlay state object exists', await page.evaluate(() => typeof GhostOverlay !== 'undefined'));
  await shot('02_desktop_no_compare.png');

  // T7: mobile 390px — overflow menu + overlap geometry + page overflow
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(600);
  const mobile = await page.evaluate(() => {
    const tc = document.getElementById('topbar-controls');
    const more = document.getElementById('btn-topbar-more');
    const menu = document.getElementById('topbar-more-menu');
    return {
      overflowing: tc.scrollWidth > tc.clientWidth + 1,
      moreVisible: !!(more && getComputedStyle(more).display !== 'none'),
      menuChildren: menu ? menu.childElementCount : 0,
      pageHOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
      pageScrollW: document.documentElement.scrollWidth,
    };
  });
  rec('mobile: no horizontal page overflow', !mobile.pageHOverflow, `scrollW=${mobile.pageScrollW} vs innerW=390`);
  // layoutTopbar consumes the overflow by moving buttons into the menu, so at
  // check time scrollWidth fits again — assert the ⋯ button is visible AND the
  // menu actually holds the moved buttons.
  rec('mobile: overflow moves buttons into ⋯ menu', mobile.moreVisible && mobile.menuChildren > 0, `overflowing=${mobile.overflowing} moreVisible=${mobile.moreVisible} menuChildren=${mobile.menuChildren}`);
  await shot('05_mobile_compare.png');

  const hitMore = await hitTest('#btn-topbar-more');
  rec('mobile: ⋯ button passes hit-test at 390px', hitMore.hit, JSON.stringify(hitMore));
  await click('#btn-topbar-more');
  await page.waitForTimeout(200);
  const menuInfo = await page.evaluate(() => {
    const menu = document.getElementById('topbar-more-menu');
    const r = menu.getBoundingClientRect();
    return {
      open: menu.classList.contains('open'),
      children: menu.childElementCount,
      visible: menu.offsetParent !== null,
      insideViewport: r.left >= 0 && r.right <= window.innerWidth && r.top >= 0 && r.bottom <= window.innerHeight,
      rect: { left: Math.round(r.left), right: Math.round(r.right), top: Math.round(r.top), bottom: Math.round(r.bottom) },
    };
  });
  rec('mobile: ⋯ menu opens, holds moved buttons, NOT clipped by the scroll container', menuInfo.open && menuInfo.children > 0 && menuInfo.visible && menuInfo.insideViewport, JSON.stringify(menuInfo));
  await shot('06_mobile_menu_open.png');

  // single-pane mode: no per-pane topbar should exist (removed with split view)
  rec('mobile: no per-pane topbar in single-pane mode', await page.evaluate(() => !document.querySelector('#viewport-primary .viewport-topbar')));
  await shot('07_mobile_single_pane.png');

  // T8: server-side error log (delta during this run — the log may contain
  // historical entries from other clients) + console errors + RO-loop check
  const apiErrs = await page.evaluate(async () => (await (await fetch('/api/errors')).json()).errors);
  const apiErrorsAfter = apiErrs.length;
  const roLoops = apiErrs.filter((e) => e.data && /ResizeObserver loop/.test(e.data.message || '')).length;
  const roLoopsBefore = await page.evaluate(() => 0); // errorsBefore captured pre-run; RO subset counted from full log below
  rec('server: no NEW client errors reported during the run', apiErrorsAfter === errorsBefore, `before=${errorsBefore} after=${apiErrorsAfter}`);
  rec('no ResizeObserver-loop errors during the run (guard works)', apiErrs.slice(errorsBefore).every((e) => !/ResizeObserver loop/.test((e.data && e.data.message) || '')), `roLoopTotal=${roLoops}`);
  rec('no pageerror/console.error during whole run', consoleErrors.length === 0, consoleErrors.slice(0, 3).join(' | '));

  await browser.close();

  const failed = results.filter((r) => !r.ok);
  console.log(`\n${results.length - failed.length}/${results.length} UI automation checks passed`);
  fs.writeFileSync(path.join(SHOTS, 'results.json'), JSON.stringify({ base: BASE, results, consoleErrors }, null, 2));
  process.exit(failed.length ? 1 : 0);
})().catch((e) => { console.error('HARNESS ERROR', e); process.exit(2); });
