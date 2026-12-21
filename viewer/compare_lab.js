/* TesseraSlice Renderer Parity & Visual Compare Lab
 *
 * Self-contained browser + Node module for objective and subjective comparison
 * between:
 *   1. Slicer / CAD View (60 FPS, swept_v2.wgsl + shared PEI soft shadows)
 *   2. Fast Photo View (60 FPS, Tier 2A realistic_v2.wgsl)
 *   3. Render Photo (Path-Traced Ground Truth, progressive SPP)
 *
 * Provides:
 *   - Objective metrics: Full-Frame Luma MAE, Signed Bias, RMSE, PSNR (dB),
 *     95th-percentile |dL|, RGB channel drift, 4x4 spatial zone grid with
 *     Green (<=5) / Yellow (5..12) / Red (>12) badges, and 3x Signed Diff Heatmap.
 *   - Subjective views: Interactive Split-Screen Curtain Wipe, 3-Way Side-by-Side
 *     Triptych, and 1-click PNG export with bold top view headers.
 */
(function (root, factory) {
  var api = factory();
  if (typeof module === 'object' && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.CompareLab = api;
  }
})(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  function computeLuma(r, g, b) {
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }

  function badgeForDelta(absDl) {
    if (absDl <= 5.0) return 'green';
    if (absDl <= 12.0) return 'yellow';
    return 'red';
  }

  /**
   * Compare two same-sized RGBA Uint8ClampedArray / Uint8Array buffers.
   * Returns objective metrics, 4x4 (or custom grid) spatial zone breakdown,
   * and a 3x amplified signed diff heatmap RGBA buffer.
   */
  function compareImageBuffers(refRgba, testRgba, width, height, opts) {
    opts = opts || {};
    var gridCols = opts.gridCols || 4;
    var gridRows = opts.gridRows || 4;
    var heatmapGain = opts.heatmapGain || 3.0;
    var nPx = width * height;
    if (!refRgba || !testRgba || nPx <= 0 || refRgba.length < nPx * 4 || testRgba.length < nPx * 4) {
      throw new Error('compareImageBuffers: invalid RGBA buffers or dimensions');
    }

    var heatmap = new Uint8ClampedArray(nPx * 4);
    var absHist = new Uint32Array(256);
    var sumAbsL = 0;
    var sumSignedL = 0;
    var sumSqL = 0;
    var sumDR = 0;
    var sumDG = 0;
    var sumDB = 0;

    // Precompute per-pixel luma arrays for fast zone aggregation
    var refLuma = new Float32Array(nPx);
    var testLuma = new Float32Array(nPx);

    for (var i = 0; i < nPx; i++) {
      var o = i * 4;
      var rr = refRgba[o], rg = refRgba[o + 1], rb = refRgba[o + 2];
      var tr = testRgba[o], tg = testRgba[o + 1], tb = testRgba[o + 2];
      var rl = computeLuma(rr, rg, rb);
      var tl = computeLuma(tr, tg, tb);
      refLuma[i] = rl;
      testLuma[i] = tl;

      var dl = tl - rl;
      var adl = Math.abs(dl);
      sumAbsL += adl;
      sumSignedL += dl;
      sumSqL += dl * dl;
      sumDR += (tr - rr);
      sumDG += (tg - rg);
      sumDB += (tb - rb);

      var bin = Math.min(255, Math.floor(adl + 0.5));
      absHist[bin]++;

      // 3x amplified signed heatmap: Red/Orange = test brighter, Cyan/Blue = test darker
      var scaled = dl * heatmapGain;
      var pos = scaled > 0 ? Math.min(255, scaled) : 0;
      var neg = scaled < 0 ? Math.min(255, -scaled) : 0;
      heatmap[o] = pos;
      heatmap[o + 1] = Math.min(255, pos * 0.45 + neg * 0.55);
      heatmap[o + 2] = neg;
      heatmap[o + 3] = 255;
    }

    var fullMae = sumAbsL / nPx;
    var signedBias = sumSignedL / nPx;
    var rmse = Math.sqrt(sumSqL / nPx);
    var psnrDb = rmse > 1e-6 ? 20.0 * Math.log10(255.0 / rmse) : 99.9;

    // 95th percentile |dL|
    var p95Target = Math.ceil(nPx * 0.95);
    var acc = 0;
    var p95AbsDl = 0;
    for (var b = 0; b < 256; b++) {
      acc += absHist[b];
      if (acc >= p95Target) {
        p95AbsDl = b;
        break;
      }
    }

    // Spatial zone grid
    var zones = [];
    var green = 0, yellow = 0, red = 0;
    var zoneAbsSum = 0;
    for (var gy = 0; gy < gridRows; gy++) {
      var y0 = Math.floor((gy * height) / gridRows);
      var y1 = Math.floor(((gy + 1) * height) / gridRows);
      for (var gx = 0; gx < gridCols; gx++) {
        var x0 = Math.floor((gx * width) / gridCols);
        var x1 = Math.floor(((gx + 1) * width) / gridCols);
        var cnt = 0;
        var zRef = 0, zTest = 0, zDR = 0, zDG = 0, zDB = 0;
        for (var y = y0; y < y1; y++) {
          var rowOff = y * width;
          for (var x = x0; x < x1; x++) {
            var idx = rowOff + x;
            var o4 = idx * 4;
            zRef += refLuma[idx];
            zTest += testLuma[idx];
            zDR += testRgba[o4] - refRgba[o4];
            zDG += testRgba[o4 + 1] - refRgba[o4 + 1];
            zDB += testRgba[o4 + 2] - refRgba[o4 + 2];
            cnt++;
          }
        }
        var inv = cnt > 0 ? 1 / cnt : 0;
        var rMean = zRef * inv;
        var tMean = zTest * inv;
        var zDl = tMean - rMean;
        var badge = badgeForDelta(Math.abs(zDl));
        if (badge === 'green') green++;
        else if (badge === 'yellow') yellow++;
        else red++;
        zoneAbsSum += Math.abs(zDl);
        zones.push({
          id: 'Z' + (gy * gridCols + gx + 1),
          row: gy,
          col: gx,
          x0: x0,
          y0: y0,
          x1: x1,
          y1: y1,
          refLuma: rMean,
          testLuma: tMean,
          dL: zDl,
          dR: zDR * inv,
          dG: zDG * inv,
          dB: zDB * inv,
          badge: badge
        });
      }
    }

    return {
      width: width,
      height: height,
      fullMae: fullMae,
      signedBias: signedBias,
      rmse: rmse,
      psnrDb: psnrDb,
      p95AbsDl: p95AbsDl,
      dR: sumDR / nPx,
      dG: sumDG / nPx,
      dB: sumDB / nPx,
      zoneMeanAbsDl: zones.length ? zoneAbsSum / zones.length : 0,
      greenCount: green,
      yellowCount: yellow,
      redCount: red,
      zones: zones,
      heatmapRgba: heatmap
    };
  }

  function badgeColor(badge) {
    if (badge === 'green') return '#3ce87a';
    if (badge === 'yellow') return '#facd41';
    return '#ff5864';
  }

  function fmtSigned(v, digits) {
    digits = digits == null ? 2 : digits;
    return (v >= 0 ? '+' : '') + v.toFixed(digits);
  }

  /**
   * Mount interactive Renderer Compare Lab modal inside the TesseraSlice viewer.
   * hooks = {
   *   getCanvas: () => HTMLCanvasElement,
   *   getMode: () => 'cad' | 'render',
   *   setMode: (mode) => void,
   *   renderNow: () => void,
   *   stepPt: () => { active, presented, spp, hud } | null,
   *   cancelPt: () => void
   * }
   */
  function mountCompareLab(hooks) {
    if (typeof document === 'undefined') return null;
    var modal = document.getElementById('compare-lab-modal');
    if (!modal) return null;

    var state = {
      open: false,
      capturing: false,
      cancelled: false,
      prevMode: 'cad',
      targetSpp: 32,
      tab: 'wipe',        // 'wipe' | 'triptych' | 'diff'
      pair: 'pt_vs_photo', // 'pt_vs_photo' | 'pt_vs_slicer' | 'photo_vs_slicer'
      wipePos: 0.5,
      swapSides: false,
      showDiff: false,
      showZones: true,
      frames: {
        pt: null,     // { canvas, rgba, w, h, ms, spp, label }
        photo: null,
        slicer: null
      },
      metrics: {}
    };

    var elStatus = document.getElementById('clab-status');
    var elProgress = document.getElementById('clab-progress-bar');
    var elStage = document.getElementById('clab-stage-canvas');
    var elSummary = document.getElementById('clab-metrics-summary');
    var elTable = document.getElementById('clab-zone-tbody');
    var elSpp = document.getElementById('clab-spp-select');
    var elPair = document.getElementById('clab-pair-select');
    var elWipe = document.getElementById('clab-wipe-slider');
    var elWipeWrap = document.getElementById('clab-wipe-wrap');
    var elDiffChk = document.getElementById('clab-chk-diff');
    var elZonesChk = document.getElementById('clab-chk-zones');
    var elWipeBottomTab = document.getElementById('clab-wipe-bottom-tab');
    var elSwapBtn = document.getElementById('clab-swap-btn');

    function setStatus(txt, pct) {
      if (elStatus) elStatus.textContent = txt;
      if (elProgress && pct != null) elProgress.style.width = Math.max(0, Math.min(100, pct)) + '%';
    }

    function grabCanvasFrame(label, ms, spp) {
      var src = hooks.getCanvas();
      if (!src || !src.width || !src.height) return null;
      var w = src.width;
      var h = src.height;
      // Cap internal compare resolution to 960px wide so CPU diff runs in <12ms
      var scale = w > 960 ? 960 / w : 1;
      var cw = Math.max(1, Math.round(w * scale));
      var ch = Math.max(1, Math.round(h * scale));
      var c = document.createElement('canvas');
      c.width = cw;
      c.height = ch;
      var ctx = c.getContext('2d', { willReadFrequently: true });
      ctx.drawImage(src, 0, 0, cw, ch);
      var imgData = ctx.getImageData(0, 0, cw, ch);
      return {
        canvas: c,
        rgba: imgData.data,
        w: cw,
        h: ch,
        ms: ms,
        spp: spp || 0,
        label: label
      };
    }

    function activePairFrames() {
      var pair;
      if (state.pair === 'pt_vs_slicer') pair = [state.frames.pt, state.frames.slicer, 'pt_vs_slicer'];
      else if (state.pair === 'photo_vs_slicer') pair = [state.frames.photo, state.frames.slicer, 'photo_vs_slicer'];
      else pair = [state.frames.pt, state.frames.photo, 'pt_vs_photo'];
      if (state.swapSides) return [pair[1], pair[0], pair[2] + '_swap'];
      return pair;
    }

    function ensureMetrics(key, a, b) {
      if (!a || !b) return null;
      if (!state.metrics[key]) {
        state.metrics[key] = compareImageBuffers(a.rgba, b.rgba, a.w, a.h, { gridCols: 4, gridRows: 4, heatmapGain: 3.0 });
      }
      return state.metrics[key];
    }

    function drawBanner(ctx, x, y, w, h, title, sub, accent) {
      ctx.fillStyle = '#141b26';
      ctx.fillRect(x, y, w, h);
      ctx.fillStyle = accent;
      ctx.fillRect(x, y, w, 4);
      ctx.strokeStyle = '#33445c';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(x, y + h - 0.5);
      ctx.lineTo(x + w, y + h - 0.5);
      ctx.stroke();
      ctx.fillStyle = '#f2f7ff';
      ctx.font = '700 14px system-ui, -apple-system, sans-serif';
      ctx.fillText(title, x + 12, y + 20);
      ctx.fillStyle = '#9bb4d0';
      ctx.font = '500 11px system-ui, -apple-system, sans-serif';
      ctx.fillText(sub, x + 12, y + 36);
    }

    function drawZonesOverlay(ctx, ox, oy, m) {
      if (!state.showZones || !m) return;
      ctx.save();
      ctx.font = '700 11px ui-monospace, SFMono-Regular, monospace';
      for (var i = 0; i < m.zones.length; i++) {
        var z = m.zones[i];
        var col = badgeColor(z.badge);
        ctx.strokeStyle = col;
        ctx.lineWidth = 1.5;
        ctx.strokeRect(ox + z.x0 + 1, oy + z.y0 + 1, z.x1 - z.x0 - 2, z.y1 - z.y0 - 2);
        var txt = z.id + ' ' + fmtSigned(z.dL, 1);
        var tw = ctx.measureText(txt).width + 8;
        ctx.fillStyle = 'rgba(10, 15, 22, 0.82)';
        ctx.fillRect(ox + z.x0 + 3, oy + z.y0 + 3, tw, 15);
        ctx.fillStyle = col;
        ctx.fillText(txt, ox + z.x0 + 7, oy + z.y0 + 14);
      }
      ctx.restore();
    }

    function renderMetricsPanel(m, a, b) {
      if (!elSummary || !elTable) return;
      if (!m || !a || !b) {
        elSummary.innerHTML = '<div style="color:#8fa4bd;">Capture views to compute objective metrics.</div>';
        elTable.innerHTML = '';
        return;
      }
      var maeBadge = badgeForDelta(m.zoneMeanAbsDl);
      elSummary.innerHTML =
        '<div class="clab-kpi"><span class="clab-kpi-lbl">16-Zone Mean |dL|</span><span class="clab-kpi-val" style="color:' + badgeColor(maeBadge) + '">' + m.zoneMeanAbsDl.toFixed(2) + '</span></div>' +
        '<div class="clab-kpi"><span class="clab-kpi-lbl">Full-Frame MAE</span><span class="clab-kpi-val">' + m.fullMae.toFixed(2) + '</span></div>' +
        '<div class="clab-kpi"><span class="clab-kpi-lbl">Signed Bias</span><span class="clab-kpi-val">' + fmtSigned(m.signedBias, 2) + '</span></div>' +
        '<div class="clab-kpi"><span class="clab-kpi-lbl">PSNR</span><span class="clab-kpi-val">' + m.psnrDb.toFixed(1) + ' dB</span></div>' +
        '<div class="clab-kpi"><span class="clab-kpi-lbl">Zones Pass/Warn/Fail</span><span class="clab-kpi-val"><span style="color:#3ce87a">' + m.greenCount + '</span> / <span style="color:#facd41">' + m.yellowCount + '</span> / <span style="color:#ff5864">' + m.redCount + '</span></span></div>' +
        '<div class="clab-kpi"><span class="clab-kpi-lbl">Frame Time (A vs B)</span><span class="clab-kpi-val">' + a.ms.toFixed(0) + ' ms vs ' + b.ms.toFixed(1) + ' ms</span></div>';

      var html = '';
      for (var i = 0; i < m.zones.length; i++) {
        var z = m.zones[i];
        var c = badgeColor(z.badge);
        html += '<tr>' +
          '<td style="color:' + c + ';font-weight:700">' + z.id + '</td>' +
          '<td>' + z.refLuma.toFixed(1) + '</td>' +
          '<td>' + z.testLuma.toFixed(1) + '</td>' +
          '<td style="color:' + c + ';font-weight:700">' + fmtSigned(z.dL, 2) + '</td>' +
          '<td>' + fmtSigned(z.dR, 1) + '</td>' +
          '<td>' + fmtSigned(z.dG, 1) + '</td>' +
          '<td>' + fmtSigned(z.dB, 1) + '</td>' +
          '</tr>';
      }
      elTable.innerHTML = html;
    }

    function renderStage() {
      if (!elStage) return;
      var pairInfo = activePairFrames();
      var fa = pairInfo[0], fb = pairInfo[1], key = pairInfo[2];
      var m = ensureMetrics(key, fa, fb);
      renderMetricsPanel(m, fa, fb);

      if (elWipeWrap) elWipeWrap.style.display = state.tab === 'wipe' ? 'flex' : 'none';
      if (elWipeBottomTab) {
        var showTab = state.tab === 'wipe' && !!(fa && fb);
        elWipeBottomTab.classList.toggle('visible', showTab);
        if (showTab) {
          var pct = Math.max(0, Math.min(100, state.wipePos * 100));
          elWipeBottomTab.style.left = pct.toFixed(2) + '%';
          // Keep the floating bottom handle pill inside the frame at 0% and 100%
          var tx = pct < 12 ? 0 : (pct > 88 ? -100 : -50);
          elWipeBottomTab.style.transform = 'translateX(' + tx + '%)';
        }
      }
      elStage.style.touchAction = state.tab === 'wipe' ? 'none' : 'auto';
      if (!fa || !fb) return;

      var ctx = elStage.getContext('2d');
      var hdr = 44;

      if (state.tab === 'wipe') {
        var w = fa.w, h = fa.h;
        elStage.width = w;
        elStage.height = h + hdr;
        var splitX = Math.round(w * state.wipePos);
        if (splitX > 0) {
          drawBanner(ctx, 0, 0, splitX, hdr, 'LEFT: ' + fa.label, fa.ms.toFixed(0) + ' ms' + (fa.spp ? ' (' + fa.spp + ' SPP)' : ''), '#5ab0ff');
        }
        if (splitX < w) {
          drawBanner(ctx, splitX, 0, w - splitX, hdr, 'RIGHT: ' + fb.label, fb.ms.toFixed(1) + ' ms  |  Zone |dL|=' + (m ? m.zoneMeanAbsDl.toFixed(2) : '-'), '#3ce87a');
        }

        ctx.drawImage(fa.canvas, 0, hdr);
        if (splitX < w) {
          ctx.save();
          ctx.beginPath();
          ctx.rect(splitX, hdr, w - splitX, h);
          ctx.clip();
          ctx.drawImage(fb.canvas, 0, hdr);
          ctx.restore();
        }
        // Independent layered overlays on Split Wipe: visual diff heatmap & diff rectangles
        if (state.showDiff && m && m.heatmapRgba) {
          var ovCanvas = document.createElement('canvas');
          ovCanvas.width = w;
          ovCanvas.height = h;
          ovCanvas.getContext('2d').putImageData(new ImageData(m.heatmapRgba, w, h), 0, 0);
          ctx.save();
          ctx.globalAlpha = 0.55;
          ctx.drawImage(ovCanvas, 0, hdr);
          ctx.restore();
        }
        if (state.showZones && m) {
          drawZonesOverlay(ctx, 0, hdr, m);
        }

        // Crisp draggable divider line + touch-friendly center grip pill
        ctx.strokeStyle = '#00e5ff';
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(splitX + 0.5, 0);
        ctx.lineTo(splitX + 0.5, h + hdr);
        ctx.stroke();
        var cy = hdr + Math.round(h * 0.5);
        ctx.save();
        ctx.fillStyle = 'rgba(12, 22, 34, 0.92)';
        ctx.strokeStyle = '#00e5ff';
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.arc(splitX + 0.5, cy, 16, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = '#00e5ff';
        ctx.font = '700 13px system-ui, -apple-system, sans-serif';
        ctx.textAlign = 'center';
        ctx.textBaseline = 'middle';
        ctx.fillText('◂▸', splitX + 0.5, cy + 0.5);
        ctx.restore();
      } else if (state.tab === 'triptych') {
        var fSl = state.frames.slicer, fPh = state.frames.photo, fPt = state.frames.pt;
        if (!fSl || !fPh || !fPt) return;
        var tw = fPt.w, th = fPt.h;
        elStage.width = tw * 3;
        elStage.height = th + hdr;
        var mPh = ensureMetrics('pt_vs_photo', fPt, fPh);
        var mSl = ensureMetrics('pt_vs_slicer', fPt, fSl);
        drawBanner(ctx, 0, 0, tw, hdr, 'VIEW 1: SLICER / CAD (60 FPS)', fSl.ms.toFixed(1) + ' ms  |  Role Colors + Shared PEI Shadows (MAE ' + mSl.fullMae.toFixed(1) + ')', '#6ec8ff');
        drawBanner(ctx, tw, 0, tw, hdr, 'VIEW 2: FAST PHOTO (60 FPS)', fPh.ms.toFixed(1) + ' ms  |  Zone |dL|=' + mPh.zoneMeanAbsDl.toFixed(2) + '  |  ' + mPh.greenCount + '/16 Green', '#3ce87a');
        drawBanner(ctx, tw * 2, 0, tw, hdr, 'VIEW 3: RENDER PHOTO (' + fPt.spp + ' SPP)', fPt.ms.toFixed(0) + ' ms path-traced target', '#5ab0ff');
        ctx.drawImage(fSl.canvas, 0, hdr);
        ctx.drawImage(fPh.canvas, tw, hdr);
        ctx.drawImage(fPt.canvas, tw * 2, hdr);
      } else {
        // 'diff': 3-panel objective view (A: Reference | B: Candidate + Zones | C: 3x Heatmap)
        var dw = fa.w, dh = fa.h;
        elStage.width = dw * 2;
        elStage.height = (dh + hdr) * 2;
        ctx.fillStyle = '#0e121a';
        ctx.fillRect(0, 0, elStage.width, elStage.height);

        drawBanner(ctx, 0, 0, dw, hdr, 'A. REFERENCE: ' + fa.label, fa.ms.toFixed(0) + ' ms' + (fa.spp ? ' (' + fa.spp + ' SPP)' : ''), '#5ab0ff');
        ctx.drawImage(fa.canvas, 0, hdr);

        drawBanner(ctx, dw, 0, dw, hdr, 'B. CANDIDATE: ' + fb.label, 'Zone Mean |dL|=' + m.zoneMeanAbsDl.toFixed(2) + '  |  ' + m.greenCount + '/16 Green, ' + m.redCount + ' Red', '#3ce87a');
        ctx.drawImage(fb.canvas, dw, hdr);
        drawZonesOverlay(ctx, dw, hdr, m);

        drawBanner(ctx, 0, dh + hdr, dw, hdr, 'C. 3x AMPLIFIED SIGNED DIFF HEATMAP', 'Red/Orange = Candidate Brighter  |  Cyan/Blue = Candidate Darker', '#faaf3c');
        var hmCanvas = document.createElement('canvas');
        hmCanvas.width = dw;
        hmCanvas.height = dh;
        var hctx = hmCanvas.getContext('2d');
        hctx.putImageData(new ImageData(m.heatmapRgba, dw, dh), 0, 0);
        ctx.drawImage(hmCanvas, 0, dh + hdr * 2);
        drawZonesOverlay(ctx, 0, dh + hdr * 2, m);

        drawBanner(ctx, dw, dh + hdr, dw, hdr, 'D. LIVE 60 FPS SLICER VIEW (PARALLEL CHECK)', state.frames.slicer ? (state.frames.slicer.ms.toFixed(1) + ' ms  |  Shared PEI + Dual Shadows') : '', '#6ec8ff');
        if (state.frames.slicer) {
          ctx.drawImage(state.frames.slicer.canvas, dw, dh + hdr * 2);
        }
      }
    }

    function nextFrame() {
      return new Promise(function (resolve) {
        requestAnimationFrame(function () { resolve(); });
      });
    }

    async function runCapture() {
      if (state.capturing) return;
      state.capturing = true;
      state.cancelled = false;
      state.metrics = {};
      state.targetSpp = elSpp ? Number(elSpp.value) || 32 : 32;
      hooks.cancelPt();

      try {
        setStatus('Capturing 60 FPS Slicer view...', 10);
        hooks.setMode('cad');
        await nextFrame();
        if (state.cancelled) return;
        var t0 = performance.now();
        hooks.renderNow();
        var slMs = performance.now() - t0;
        // Grab synchronously in the same JS turn immediately after WebGPU present
        // (before the browser composites/discards the WebGPU swapchain buffer).
        state.frames.slicer = grabCanvasFrame('SLICER / CAD (60 FPS)', slMs, 0);

        setStatus('Capturing 60 FPS Photo view...', 25);
        hooks.setMode('render');
        hooks.cancelPt();
        if (typeof hooks.resetPt === 'function') hooks.resetPt();
        await nextFrame();
        if (state.cancelled) return;
        var t1 = performance.now();
        hooks.renderNow();
        var phMs = performance.now() - t1;
        state.frames.photo = grabCanvasFrame('FAST PHOTO (60 FPS)', phMs, 0);

        // Step progressive PT to target SPP, grabbing synchronously whenever a sample presents
        var ptStart = performance.now();
        var spp = 0;
        var guard = 0;
        var maxSteps = state.targetSpp * 16 + 64;
        var lastPtFrame = null;
        while (!state.cancelled && spp < state.targetSpp && guard < maxSteps) {
          guard++;
          var res = hooks.stepPt();
          if (!res) break;
          if (typeof res.spp === 'number') spp = res.spp;
          else if (res.presented) spp++;
          if (res.presented) {
            lastPtFrame = grabCanvasFrame('RENDER PHOTO (' + spp + ' SPP)', performance.now() - ptStart, spp);
          }
          var pct = 25 + Math.round((Math.min(spp, state.targetSpp) / state.targetSpp) * 72);
          setStatus('Path-tracing ground truth: ' + spp + ' / ' + state.targetSpp + ' SPP...', pct);
          if (!res.active) break;
          await nextFrame();
        }
        if (state.cancelled) return;
        var ptMs = performance.now() - ptStart;
        if (!lastPtFrame) {
          if (typeof hooks.presentPt === 'function') {
            var pSpp = hooks.presentPt();
            if (typeof pSpp === 'number' && pSpp > 0) spp = pSpp;
          }
          lastPtFrame = grabCanvasFrame('RENDER PHOTO (' + spp + ' SPP)', ptMs, spp);
        } else {
          lastPtFrame.ms = ptMs;
          lastPtFrame.spp = spp;
          lastPtFrame.label = 'RENDER PHOTO (' + spp + ' SPP)';
        }
        state.frames.pt = lastPtFrame;
        setStatus('Ready — Slicer (' + slMs.toFixed(1) + ' ms) | Fast Photo (' + phMs.toFixed(1) + ' ms) | Render Photo ' + spp + ' SPP (' + Math.round(ptMs) + ' ms)', 100);
        renderStage();
      } catch (err) {
        setStatus('Capture failed: ' + String((err && err.message) || err), 0);
      } finally {
        state.capturing = false;
      }
    }

    function open() {
      state.prevMode = hooks.getMode();
      state.open = true;
      modal.classList.add('open');
      modal.setAttribute('aria-hidden', 'false');
      runCapture();
    }

    function close() {
      state.cancelled = true;
      state.open = false;
      hooks.cancelPt();
      modal.classList.remove('open');
      modal.setAttribute('aria-hidden', 'true');
      hooks.setMode(state.prevMode);
      hooks.renderNow();
    }

    // Wire UI controls
    var btnClose = document.getElementById('clab-btn-close');
    if (btnClose) btnClose.addEventListener('click', close);
    var btnRecap = document.getElementById('clab-btn-recapture');
    if (btnRecap) btnRecap.addEventListener('click', runCapture);
    var btnExport = document.getElementById('clab-btn-export');
    if (btnExport) {
      btnExport.addEventListener('click', function () {
        if (!elStage || !elStage.width) return;
        var a = document.createElement('a');
        a.download = 'tessera-compare-' + state.tab + '-' + state.pair + '.png';
        a.href = elStage.toDataURL('image/png');
        a.click();
      });
    }
    if (elPair) {
      elPair.addEventListener('change', function () {
        state.pair = elPair.value;
        renderStage();
      });
    }
    if (elWipe) {
      elWipe.addEventListener('input', function () {
        state.wipePos = Math.max(0.0, Math.min(1.0, Number(elWipe.value) / 100));
        renderStage();
      });
    }
    if (elDiffChk) {
      elDiffChk.addEventListener('change', function () {
        state.showDiff = !!elDiffChk.checked;
        renderStage();
      });
    }
    if (elZonesChk) {
      elZonesChk.addEventListener('change', function () {
        state.showZones = !!elZonesChk.checked;
        renderStage();
      });
    }
    if (elSwapBtn) {
      elSwapBtn.addEventListener('pointerdown', function (ev) {
        ev.stopPropagation();
      });
      elSwapBtn.addEventListener('click', function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        state.swapSides = !state.swapSides;
        renderStage();
      });
    }
    // Interactive canvas drag for split-screen wipe (mouse + touch via pointer capture)
    if (elStage) {
      var dragging = false;
      var dragPointerId = null;
      var updateWipeFromClientX = function (clientX) {
        if (state.tab !== 'wipe') return;
        var rect = elStage.getBoundingClientRect();
        if (!rect.width) return;
        var t = Math.max(0.0, Math.min(1.0, (clientX - rect.left) / rect.width));
        state.wipePos = t;
        if (elWipe) elWipe.value = String(Math.round(t * 100));
        renderStage();
      };
      var endDrag = function (ev) {
        if (!dragging) return;
        if (ev && dragPointerId != null && ev.pointerId != null && ev.pointerId !== dragPointerId) return;
        if (dragPointerId != null && elStage.releasePointerCapture) {
          try { elStage.releasePointerCapture(dragPointerId); } catch (_) {}
        }
        dragging = false;
        dragPointerId = null;
      };
      elStage.addEventListener('pointerdown', function (ev) {
        if (state.tab !== 'wipe') return;
        ev.preventDefault();
        dragging = true;
        dragPointerId = ev.pointerId != null ? ev.pointerId : null;
        if (dragPointerId != null && elStage.setPointerCapture) {
          try { elStage.setPointerCapture(dragPointerId); } catch (_) {}
        }
        updateWipeFromClientX(ev.clientX);
      });
      elStage.addEventListener('pointermove', function (ev) {
        if (!dragging) return;
        if (dragPointerId != null && ev.pointerId != null && ev.pointerId !== dragPointerId) return;
        ev.preventDefault();
        updateWipeFromClientX(ev.clientX);
      });
      elStage.addEventListener('pointerup', endDrag);
      elStage.addEventListener('pointercancel', endDrag);
      window.addEventListener('pointermove', function (ev) {
        if (!dragging) return;
        if (dragPointerId != null && ev.pointerId != null && ev.pointerId !== dragPointerId) return;
        updateWipeFromClientX(ev.clientX);
      });
      window.addEventListener('pointerup', endDrag);
      window.addEventListener('pointercancel', endDrag);
    }

    var tabBtns = modal.querySelectorAll('[data-clab-tab]');
    for (var i = 0; i < tabBtns.length; i++) {
      (function (btn) {
        btn.addEventListener('click', function () {
          state.tab = btn.getAttribute('data-clab-tab') || 'wipe';
          for (var j = 0; j < tabBtns.length; j++) {
            tabBtns[j].classList.toggle('active', tabBtns[j] === btn);
          }
          renderStage();
        });
      })(tabBtns[i]);
    }

    window.addEventListener('keydown', function (ev) {
      if (state.open && ev.key === 'Escape') close();
    });

    return { open: open, close: close, runCapture: runCapture };
  }

  var TRIPTYCH_ORDER = ['slicer', 'photo', 'pt'];

  return {
    TRIPTYCH_ORDER: TRIPTYCH_ORDER,
    computeLuma: computeLuma,
    badgeForDelta: badgeForDelta,
    compareImageBuffers: compareImageBuffers,
    mountCompareLab: mountCompareLab
  };
});
