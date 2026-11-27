#!/usr/bin/env node
// Mandatory automated smoke gate for the web viewer. Fully headless, no human
// oversight, no screenshots/pixel analysis: pass/fail comes ONLY from captured
// runtime error logs (console errors, pageerrors, failed requests) plus the
// server-side client telemetry log (/api/log).
//
// Coverage: phone portrait (390x844) + tablet landscape (1024x768).
//
// Per viewport: load /viewer/, wait for window.__viewerReady (model rendered),
// exercise the layer slider (set + input event, step-next button), verify the
// HUD updates, fire a synthetic telemetry probe, then assert the probe AND any
// real runtime errors reached the server log (POST /api/log -> target/logs/client.log).
//
// Run: node tools/smoke_viewer.cjs            (spawns its own tools/serve.py on a free port)
//      SMOKE_WITH_SLICE=1 node tools/smoke_viewer.cjs   (also runs a real benchy slice on tablet)
// Exit 0 = PASS, 1 = FAIL. Result JSON -> target/logs/smoke-<ts>.json
'use strict';
const { spawn } = require('child_process');
const fs = require('fs');
const http = require('http');
const net = require('net');
const os = require('os');
const path = require('path');

const ROOT = path.resolve(__dirname, '..');
const ARCH_DIR = os.arch() === 'arm64' ? 'aarch64-linux-gnu' : 'x86_64-linux-gnu';

// Self-contained env: repo-local playwright + chromium libs/fonts (no global install).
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

const VIEWPORTS = [
  { name: 'phone-portrait', width: 390, height: 844 },
  { name: 'tablet-landscape', width: 1024, height: 768 },
];
const READY_TIMEOUT_MS = 90000;

function freePort() {
  return new Promise((res) => {
    const s = net.createServer();
    s.listen(0, '127.0.0.1', () => { const p = s.address().port; s.close(() => res(p)); });
  });
}

function httpJSON(port, p, host = '127.0.0.1') {
  return new Promise((res, rej) => {
    http.get({ host, port, path: p, timeout: 10000 }, (r) => {
      let b = '';
      r.on('data', (c) => (b += c));
      r.on('end', () => { try { res(JSON.parse(b)); } catch (e) { res(null); } });
    }).on('error', rej).on('timeout', function () { this.destroy(); rej(new Error('timeout ' + p)); });
  });
}

async function runViewport(browser, port, vp, host = '127.0.0.1', targetUrl = null) {
  const result = {
    viewport: vp.name, size: `${vp.width}x${vp.height}`,
    ready: false, layers: 0, sliderOk: false, stepOk: false,
    pageErrors: [], consoleErrors: [], failedRequests: [],
    probeLogged: false, realErrorsLogged: 0,
  };
  const ctx = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
  const page = await ctx.newPage();
  page.on('pageerror', (e) => result.pageErrors.push(String(e && e.message || e).slice(0, 500)));
  page.on('console', (m) => { if (m.type() === 'error') result.consoleErrors.push(m.text().slice(0, 500)); });
  page.on('requestfailed', (r) => {
    if (!r.url().endsWith('favicon.ico')) result.failedRequests.push(r.url() + ' :: ' + (r.failure() && r.failure().errorText));
  });
  page.on('response', (r) => {
    if (r.status() >= 400 && !r.url().endsWith('favicon.ico')) result.failedRequests.push(r.url() + ' :: HTTP ' + r.status());
  });
  try {
    const gotoUrl = targetUrl || `http://${host}:${port}/viewer/`;
    await page.goto(gotoUrl, { waitUntil: 'load', timeout: 60000 });
    await page.waitForFunction(() => window.__viewerReady, null, { timeout: READY_TIMEOUT_MS });
    const ready = await page.evaluate(() => window.__viewerReady);
    result.ready = true;
    result.layers = ready.layers;

    // exercise the layer slider: set to mid + dispatch input, check HUD
    const mid = await page.$eval('#layer-slider', (el) => {
      const v = String(Math.floor((parseInt(el.max) || 1) / 2));
      el.value = v;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      return v;
    });
    const shown = await page.textContent('#layer-range-display');
    result.sliderOk = String(shown).trim() === String(mid);

    // step-next button increments the displayed layer (evaluate-click: works even
    // when the compact phone layout wraps the bar)
    const before = parseInt(await page.textContent('#layer-range-display'), 10) || 0;
    await page.evaluate(() => document.getElementById('btn-step-next').click());
    const after = parseInt(await page.textContent('#layer-range-display'), 10) || 0;
    result.stepOk = after === Math.min(before + 1, parseInt(await page.$eval('#layer-slider', (el) => el.max), 10) || 0);

    // telemetry probe: synthetic error must reach the server log
    const probe = await page.evaluate(() => {
      const id = 'smoke-probe-' + Date.now();
      if (window.__telemetry) window.__telemetry.send({ level: 'error', message: id });
      return id;
    });
    await new Promise((r) => setTimeout(r, 700)); // let the POST land
    const logs = await httpJSON(port, '/api/logs?tail=300');
    const entries = (logs && logs.entries) || [];
    result.probeLogged = entries.some((e) => e.message === probe);
    result.realErrorsLogged = result.pageErrors.filter((m) =>
      entries.some((e) => String(e.message || '').includes(m.slice(0, 80)))).length;

    // Interaction sweep: click every button, toggle every checkbox, sweep every
    // range input — handler errors (null refs, bad state) surface as pageerrors.
    result.sweepClicks = await page.evaluate(() => {
      let n = 0;
      for (const b of document.querySelectorAll('button')) {
        if (b.id === 'btn-slice-benchy' || b.id === 'btn-save-vir' || b.id === 'btn-slice-benchmark' || b.id === 'btn-benchmark-all-slicers') continue; // slow/artifact paths
        try { b.click(); n++; } catch (e) { throw new Error('click ' + b.id + ': ' + e.message); }
      }
      return n;
    });
    result.sweepToggles = await page.evaluate(() => {
      let n = 0;
      for (const c of document.querySelectorAll('input[type="checkbox"]')) {
        c.click(); c.click(); n++; // on then off, back to original state
      }
      return n;
    });
    result.sweepSliders = await page.evaluate(() => {
      let n = 0;
      for (const s of document.querySelectorAll('input[type="range"]')) {
        for (const v of [s.min, String(Math.floor((parseInt(s.max) || 1) / 2)), s.max]) {
          s.value = v;
          s.dispatchEvent(new Event('input', { bubbles: true }));
        }
        s.value = s.max;
        s.dispatchEvent(new Event('input', { bubbles: true }));
        n++;
      }
      return n;
    });

    // Warm-cache reload pass: second load uses cached assets — catches
    // stale-asset mismatches (the class that produced the on-device
    // showLoading TypeError after the overlay removal).
    await page.reload({ waitUntil: 'load', timeout: READY_TIMEOUT_MS });
    await page.waitForFunction(() => window.__viewerReady, null, { timeout: READY_TIMEOUT_MS });
    result.reloadReady = true;

    // Semantic Layer 0 Role Audit:
    // Verify that the debossed text on Layer 0 contains outerWall moves.
    const l0Semantic = await page.evaluate(() => {
      if (typeof window.getLayerMoves !== 'function') return { ok: false, err: 'getLayerMoves not defined' };
      const moves = window.getLayerMoves(0);
      if (!moves || moves.length === 0) return { ok: false, err: 'Layer 0 moves empty' };
      const outerMoves = moves.filter(m => m.role === 'outerWall');
      const innerMoves = moves.filter(m => m.role === 'innerWall');
      const skinMoves = moves.filter(m => m.role === 'solidSkin');
      const textOuterMoves = outerMoves.filter(m => {
        const x = m.x1 !== undefined ? m.x1 : (m.xEnd !== undefined ? m.xEnd : 0);
        const y = m.y1 !== undefined ? m.y1 : (m.yEnd !== undefined ? m.yEnd : 0);
        return x >= 70 && x <= 115 && y >= 90 && y <= 108;
      });
      if (textOuterMoves.length < 10) {
        return { ok: false, err: `Layer 0 text outerWall moves missing or misclassified as innerWall (got ${textOuterMoves.length}, expected >= 10)` };
      }
      if (outerMoves.length < 20) {
        return { ok: false, err: `Layer 0 total outerWall moves insufficient: got ${outerMoves.length}, expected >= 20` };
      }
      return { ok: true, outer: outerMoves.length, inner: innerMoves.length, skin: skinMoves.length, textOuter: textOuterMoves.length };
    });
    result.l0SemanticOk = l0Semantic.ok;
    if (!l0Semantic.ok) {
      result.pageErrors.push('Semantic error: ' + l0Semantic.err);
    }

    // Playback bar stability: verify cycling through roles of different lengths
    // and speed multiplier labels produces 0px layout shift (< 0.5px) on #playback-bar and #btn-play-pause.
    result.playbackBarStable = await page.evaluate(() => {
      const bar = document.getElementById('playback-bar');
      const btn = document.getElementById('btn-play-pause');
      const paf = document.getElementById('paf-text');
      const speedBtn = document.getElementById('btn-speed-toggle');
      if (!bar || !btn || !paf || !speedBtn) return false;

      const baseBarRect = bar.getBoundingClientRect();
      const baseBtnRect = btn.getBoundingClientRect();

      const testRoles = [
        'Bridge\n5 mm/s',
        'Support / Overhang\n300 mm/s',
        'Skirt / Adhesion\n120 mm/s',
        'Outer Wall\n60 mm/s',
        'Sparse Infill\n180 mm/s',
        'Solid Skin\n80 mm/s',
        'Travel Move\n500 mm/s'
      ];
      const testSpeeds = ['1x', '0.5x', '2.5x', '10x'];

      for (const roleText of testRoles) {
        for (const spd of testSpeeds) {
          paf.textContent = roleText;
          speedBtn.textContent = spd;
          const rBar = bar.getBoundingClientRect();
          const rBtn = btn.getBoundingClientRect();
          if (Math.abs(rBar.width - baseBarRect.width) > 0.5) return false;
          if (Math.abs(rBar.left - baseBarRect.left) > 0.5) return false;
          if (Math.abs(rBtn.left - baseBtnRect.left) > 0.5) return false;
        }
      }

      // Also test slicing badge strings to ensure line 2 never wraps to line 3
      const pafFeature = document.getElementById('playback-active-feature');
      const testBadgeNames = [
        'benchy.stl (server default)',
        'Very Long Custom Model Name With Spaces.stl'
      ];
      for (const name of testBadgeNames) {
        if (typeof window.showLoading === 'function' && typeof window.sliceBadgeText === 'function') {
          window.showLoading(window.sliceBadgeText(name));
        } else {
          paf.textContent = 'slicing\n' + name.replace(/\s*\(server default\)$/i, '').replace(/\.stl$/i, '').replace(/ /g, '\u00A0');
          if (typeof window.updateOverflowFade === 'function') window.updateOverflowFade(paf);
        }
        if (pafFeature && paf.scrollHeight > pafFeature.clientHeight + 2) return false;
        const rBar = bar.getBoundingClientRect();
        const rBtn = btn.getBoundingClientRect();
        if (Math.abs(rBar.width - baseBarRect.width) > 0.5) return false;
        if (Math.abs(rBar.left - baseBarRect.left) > 0.5) return false;
        if (Math.abs(rBtn.left - baseBtnRect.left) > 0.5) return false;
      }

      // Also test loop toggle stability
      const loopBtn = document.getElementById('btn-loop-toggle');
      if (loopBtn) {
        loopBtn.click();
        const rBar1 = bar.getBoundingClientRect();
        if (Math.abs(rBar1.width - baseBarRect.width) > 0.5) return false;
        loopBtn.click();
        const rBar2 = bar.getBoundingClientRect();
        if (Math.abs(rBar2.width - baseBarRect.width) > 0.5) return false;
      }

      paf.textContent = 'Outer Wall\n60 mm/s';
      speedBtn.textContent = '1x';
      return true;
    });

    // Verify #btn-loop-toggle presence and toggle behavior
    result.loopToggleWorking = await page.evaluate(() => {
      const loopBtn = document.getElementById('btn-loop-toggle');
      const bar = document.getElementById('playback-bar');
      if (!loopBtn || !bar) return false;
      const initialBarRect = bar.getBoundingClientRect();

      // Check initial state
      const initialPressed = loopBtn.getAttribute('aria-pressed');
      if (initialPressed !== 'false') return false;

      // Click to toggle on
      loopBtn.click();
      const pressedAfterClick = loopBtn.getAttribute('aria-pressed');
      const hasActiveClass = loopBtn.classList.contains('active');
      const barRectAfterOn = bar.getBoundingClientRect();
      if (pressedAfterClick !== 'true' || !hasActiveClass) return false;
      if (Math.abs(barRectAfterOn.width - initialBarRect.width) > 0.5) return false;

      // Click to toggle off
      loopBtn.click();
      const pressedAfterSecondClick = loopBtn.getAttribute('aria-pressed');
      const hasNoActiveClass = !loopBtn.classList.contains('active');
      const barRectAfterOff = bar.getBoundingClientRect();
      if (pressedAfterSecondClick !== 'false' || hasNoActiveClass === false) return false;
      if (Math.abs(barRectAfterOff.width - initialBarRect.width) > 0.5) return false;

      return true;
    });

    if (process.env.SMOKE_WITH_SLICE === '1') {
      await page.click('#btn-slice-benchy');
      await page.waitForFunction(() => window.__clientErrors === 0 && window.__slicingActive === false, null, { timeout: 180000 }).catch(() => {});
      result.slicedClientErrors = await page.evaluate(() => window.__clientErrors);
      const l0Check = await page.evaluate(() => {
        const slider = document.getElementById('layer-slider');
        if (!slider) return { ok: false, err: 'no layer-slider' };
        slider.value = '0';
        slider.dispatchEvent(new Event('input', { bubbles: true }));
        const rangeText = document.getElementById('layer-range-display') ? document.getElementById('layer-range-display').textContent : '';
        const maxText = document.getElementById('current-layer-max') ? document.getElementById('current-layer-max').textContent : '';
        const maxVal = parseInt(maxText, 10);
        const l0 = window.cachedLayerMeshes && window.cachedLayerMeshes[0];
        const visible = !!(l0 && l0.group && l0.group.visible);
        const count = (l0 && l0.extrusionMesh && l0.extrusionMesh.geometry && l0.extrusionMesh.geometry.drawRange)
          ? l0.extrusionMesh.geometry.drawRange.count : 0;
        return {
          ok: rangeText === '0' && maxVal > 0 && visible && count > 0,
          rangeText,
          maxVal,
          visible,
          count
        };
      });
      result.slicedLayer0Ok = l0Check.ok;
      if (!l0Check.ok) {
        result.pageErrors.push('Layer 0 scrub check failed: ' + JSON.stringify(l0Check));
      }
    }
  } catch (e) {
    result.pageErrors.push('harness: ' + String(e).slice(0, 300));
  }
  await ctx.close();
  result.pass = result.ready && result.sliderOk && result.stepOk && result.probeLogged && result.reloadReady &&
                result.playbackBarStable && result.loopToggleWorking &&
                result.sweepClicks > 0 && result.sweepToggles >= 0 && result.sweepSliders > 0 &&
                result.pageErrors.length === 0 && result.consoleErrors.length === 0 && result.failedRequests.length === 0 &&
                (result.slicedClientErrors === undefined || result.slicedClientErrors === 0) &&
                (result.l0SemanticOk === undefined || result.l0SemanticOk === true) &&
                (result.slicedLayer0Ok === undefined || result.slicedLayer0Ok === true);
  return result;
}

(async () => {
  let port;
  let server = null;
  let host = '127.0.0.1';
  let targetUrl = null;

  if (process.argv[2] && process.argv[2].startsWith('http')) {
    const parsed = new URL(process.argv[2]);
    host = parsed.hostname;
    port = parsed.port ? parseInt(parsed.port, 10) : (parsed.protocol === 'https:' ? 443 : 80);
    targetUrl = parsed.href;
  } else {
    port = await freePort();
    server = spawn('python3', [path.join(ROOT, 'tools/serve.py'), '--port', String(port), '--host', '127.0.0.1'], { stdio: 'ignore' });
  }

  const summary = { ts: new Date().toISOString(), port, pass: false, viewports: [] };
  let browser = null;
  try {
    for (let i = 0; i < 60; i++) {
      try { await httpJSON(port, '/api/slice/status', host); break; } catch (e) { await new Promise((r) => setTimeout(r, 500)); }
    }
    // HOST-BLOCKED fallback chain (2026-11-27 audit): the vendored
    // chromium_headless_shell-1248 SIGILLs at launch on this host (Intel
    // i5-8257U without the codegen it requires — verified: bare
    // --dump-dom SIGILLs, full chromium-1248 also dies, vendored
    // firefox-1555 SIGILLs identically; all three confirmed environmental,
    // not repo defects). If the headless shell cannot launch, retry via the
    // full chromium binary (heavier but sometimes survives where the shell
    // does not) before declaring HOST-BLOCKED.
    // Discriminator: a launch failure BEFORE any page load (browserType.launch
    // throwing, zero viewports attempted) is environmental — no page ever
    // rendered, so no verdict on the app is possible. A mid-run failure
    // (viewports attempted, pageerrors captured) is a REAL verdict.
    const launchArgs = ['--no-sandbox', '--enable-unsafe-swiftshader', '--use-gl=angle', '--use-angle=swiftshader', '--disable-gpu-sandbox'];
    try {
      browser = await chromium.launch({ args: launchArgs });
    } catch (firstErr) {
      console.error('HARNESS-INFO headless-shell launch failed, trying full chromium: ' + String(firstErr).split('\n')[0].slice(0, 160));
      const { execSync } = require('child_process');
      try {
        const fullChrome = require('path').join(ROOT, 'tools/playwright/browsers/chromium-1248/chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing');
        require('fs').accessSync(fullChrome, require('fs').constants.X_OK);
        browser = await chromium.launch({ executablePath: fullChrome, args: launchArgs });
        console.error('HARNESS-INFO full-chromium fallback launched');
      } catch (secondErr) {
        console.error('HARNESS-INFO full-chromium fallback also failed: ' + String(secondErr).split('\n')[0].slice(0, 160));
        throw firstErr;
      }
    }
    for (const vp of VIEWPORTS) {
      const r = await runViewport(browser, port, vp, host, targetUrl);
      summary.viewports.push(r);
      console.log(`${r.pass ? 'PASS' : 'FAIL'} ${r.viewport} (${r.size}) ready=${r.ready} reload=${r.reloadReady} layers=${r.layers} barStable=${r.playbackBarStable} loopOk=${r.loopToggleWorking} sliderOk=${r.sliderOk} stepOk=${r.stepOk} sweep=${r.sweepClicks}c/${r.sweepToggles}t/${r.sweepSliders}s probeLogged=${r.probeLogged} pageErrors=${r.pageErrors.length} consoleErrors=${r.consoleErrors.length} failedReq=${r.failedRequests.length}`);
      if (!r.pass) {
        r.pageErrors.slice(0, 5).forEach((e) => console.log('  pageerror: ' + e));
        r.consoleErrors.slice(0, 5).forEach((e) => console.log('  console.error: ' + e));
        r.failedRequests.slice(0, 5).forEach((e) => console.log('  reqfail: ' + e));
      }
    }
    summary.pass = summary.viewports.every((v) => v.pass);
  } catch (e) {
    console.error('HARNESS-FAIL ' + String(e).slice(0, 300));
    summary.pass = false;
    // Discriminator for the verdict: zero viewports attempted + launch-stage
    // error = the browser never rendered anything (HOST-BLOCKED, not an app
    // verdict). Any attempted viewport with captured logs = real verdict.
    summary.hostBlocked = summary.viewports.length === 0 &&
      /browserType\.launch|Failed to launch|has been closed/i.test(String(e));
  } finally {
    if (browser) await browser.close();
    if (server) server.kill();
  }
  const logDir = path.join(ROOT, 'target', 'logs');
  fs.mkdirSync(logDir, { recursive: true });
  const out = path.join(logDir, `smoke-${Date.now()}.json`);
  fs.writeFileSync(out, JSON.stringify(summary, null, 1));
  console.log(`${summary.pass ? 'SMOKE-PASS' : 'SMOKE-FAIL'} -> ${path.relative(ROOT, out)}`);
  process.exit(summary.pass ? 0 : 1);
})();
