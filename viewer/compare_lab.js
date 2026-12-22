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
 *     95th-percentile |dL|, RGB channel drift, fine spatial zone grid (8x8 in UI)
 *     with Green (<=5) / Yellow (5..12) / Red (>12) badges, 3x Signed Diff Heatmap,
 *     and CV connected-component flaw detection with structural feature classification
 *     (Shadow, Grain/Banding, Bokeh/Spot, Edge/DoF, Color Drift, Luma Region).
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

  var FLAW_STYLE = {
    shadow:      { label: 'Shadow',        color: '#38bdf8', shape: 'rect',   dash: null },
    grain:       { label: 'Grain/Banding', color: '#f59e0b', shape: 'rect',   dash: [4, 3] },
    bokeh_spot:  { label: 'Bokeh/Spot',    color: '#e879f9', shape: 'circle', dash: null },
    edge_fringe: { label: 'Edge/DoF',      color: '#fb7185', shape: 'rect',   dash: null },
    color_drift: { label: 'Color Drift',   color: '#a78bfa', shape: 'rect',   dash: [2, 2] },
    luma_blob:   { label: 'Luma Region',   color: '#facc15', shape: 'rect',   dash: null }
  };

  /**
   * Classify a connected-component flaw blob into a structural visual feature
   * (shadow, grain/banding, bokeh/spot, edge/DoF fringe, color drift, or luma region).
   */
  function classifyFlawBlob(b, imgWidth, imgHeight) {
    var imgArea = Math.max(1, imgWidth * imgHeight);
    var areaFrac = b.area / imgArea;
    var signCoherence = Math.abs(b.meanDl) / Math.max(1e-4, b.meanAbsDl);

    // 1. High-frequency interior texture / directional striping (wood grain, PEI stipple, layer lines)
    var relHf = b.hfEnergy / Math.max(10.0, b.meanAbsDl);
    if (b.area >= 144 && (relHf >= 0.35 && b.hfEnergy >= 5.5 || (relHf >= 0.22 && b.hfEnergy >= 3.2 && b.dirAnisotropy >= 0.28))) {
      return 'grain';
    }
    // 2. Compact circular/elliptical spot, bright specular/bokeh/bullet artifact, or hollow halo ring
    var isBrightSpot = Math.max(b.refMeanLuma, b.testMeanLuma) >= 150.0 && b.aspectRatio <= 1.8 && areaFrac <= 0.025 && b.fillRatio >= 0.48;
    var isSmallRound = b.circularity >= 0.62 && b.aspectRatio <= 1.5 && areaFrac <= 0.012 && b.maxAbsDl >= 18.0;
    var isHaloRing = b.ringScore >= 0.35 && b.aspectRatio <= 1.8 && b.fillRatio >= 0.25 && areaFrac <= 0.035;
    if (isBrightSpot || isSmallRound || isHaloRing) {
      return 'bokeh_spot';
    }
    // 3. Pure chromatic / tint mismatch where chroma delta dominates luminance delta
    if (b.meanChromaErr > b.meanAbsDl * 1.15 && b.meanChromaErr >= 8.0) {
      return 'color_drift';
    }
    // 4. Smooth dark/mid-dark coherent shadow discrepancy
    if (
      b.hfEnergy < 5.5 &&
      Math.min(b.refMeanLuma, b.testMeanLuma) < 115.0 &&
      Math.abs(b.meanDl) >= 6.0 &&
      signCoherence >= 0.65
    ) {
      return 'shadow';
    }
    // 5. Elongated / low-fill contour hugging a strong luminance edge (silhouette / DoF fringe)
    if ((b.aspectRatio >= 2.6 || b.fillRatio < 0.36) && b.edgeRatio >= 0.28) {
      return 'edge_fringe';
    }
    return 'luma_blob';
  }

  /**
   * Detect exact contiguous visual flaw regions using 8-connected component labeling
   * on a perceptual luma+chroma error map, with structural CV feature classification.
   */
  function detectFlawRegions(refRgba, testRgba, width, height, opts) {
    opts = opts || {};
    var nPx = width * height;
    if (!refRgba || !testRgba || nPx <= 0 || refRgba.length < nPx * 4 || testRgba.length < nPx * 4) {
      return [];
    }
    var scale = opts.scale != null ? opts.scale : (width >= 64 && height >= 64 ? 2 : 1);
    var gw = Math.ceil(width / scale);
    var gh = Math.ceil(height / scale);
    var gn = gw * gh;
    var threshold = opts.flawThreshold != null ? opts.flawThreshold : 8.5;
    var minArea = opts.minArea != null ? opts.minArea : (scale === 2 ? 24 : 4);
    var maxFlaws = opts.maxFlaws != null ? opts.maxFlaws : 24;

    var preRefL = opts.refLuma || null;
    var preTestL = opts.testLuma || null;
    var refL = new Float32Array(gn);
    var testL = new Float32Array(gn);
    var dLArr = new Float32Array(gn);
    var errArr = new Float32Array(gn);
    var chromaArr = new Float32Array(gn);

    for (var gy = 0; gy < gh; gy++) {
      var y0 = gy * scale;
      var y1 = Math.min(height, y0 + scale);
      for (var gx = 0; gx < gw; gx++) {
        var x0 = gx * scale;
        var x1 = Math.min(width, x0 + scale);
        var sRefL = 0, sTestL = 0, sDR = 0, sDG = 0, sDB = 0, cnt = 0;
        for (var y = y0; y < y1; y++) {
          var rowOff = y * width;
          for (var x = x0; x < x1; x++) {
            var idx = rowOff + x;
            var o = idx * 4;
            var rr = refRgba[o], rg = refRgba[o + 1], rb = refRgba[o + 2];
            var tr = testRgba[o], tg = testRgba[o + 1], tb = testRgba[o + 2];
            sRefL += preRefL ? preRefL[idx] : computeLuma(rr, rg, rb);
            sTestL += preTestL ? preTestL[idx] : computeLuma(tr, tg, tb);
            sDR += (tr - rr);
            sDG += (tg - rg);
            sDB += (tb - rb);
            cnt++;
          }
        }
        var inv = 1 / cnt;
        var rl = sRefL * inv;
        var tl = sTestL * inv;
        var dl = tl - rl;
        var dr = sDR * inv - dl;
        var dg = sDG * inv - dl;
        var db = sDB * inv - dl;
        var dChroma = Math.sqrt(dr * dr + dg * dg + db * db);
        var gi = gy * gw + gx;
        refL[gi] = rl;
        testL[gi] = tl;
        dLArr[gi] = dl;
        chromaArr[gi] = dChroma;
        errArr[gi] = Math.max(Math.abs(dl), 0.65 * dChroma);
      }
    }

    // Binary flaw mask with lightweight speckle suppression when downsampled
    var mask = new Uint8Array(gn);
    var softThresh = threshold * 0.7;
    for (var i = 0; i < gn; i++) {
      if (errArr[i] < threshold) continue;
      if (scale === 1) {
        mask[i] = 1;
        continue;
      }
      var mx = i % gw;
      var my = (i - mx) / gw;
      var nbrs = 0;
      for (var dy = -1; dy <= 1; dy++) {
        var ny = my + dy;
        if (ny < 0 || ny >= gh) continue;
        for (var dx = -1; dx <= 1; dx++) {
          if (dx === 0 && dy === 0) continue;
          var nx = mx + dx;
          if (nx < 0 || nx >= gw) continue;
          if (errArr[ny * gw + nx] >= softThresh) nbrs++;
        }
      }
      if (nbrs >= 2) mask[i] = 1;
    }

    // 8-connected component labeling via flat Int32Array BFS queue
    var visited = new Uint8Array(gn);
    var queue = new Int32Array(gn);
    var candidates = [];

    for (var start = 0; start < gn; start++) {
      if (!mask[start] || visited[start]) continue;
      var qHead = 0, qTail = 0;
      queue[qTail++] = start;
      visited[start] = 1;

      var minGx = gw, minGy = gh, maxGx = 0, maxGy = 0;
      var sumW = 0, sumCx = 0, sumCy = 0;
      var sumDl = 0, sumAbsDl = 0, maxAbsDl = 0, sumChroma = 0;
      var sumRefL = 0, sumTestL = 0;
      var sumGx = 0, sumGy = 0, sumLap = 0, interiorCells = 0;
      var refEdgeCells = 0, perimCells = 0;

      while (qHead < qTail) {
        var cur = queue[qHead++];
        var cx = cur % gw;
        var cy = (cur - cx) / gw;
        if (cx < minGx) minGx = cx;
        if (cx > maxGx) maxGx = cx;
        if (cy < minGy) minGy = cy;
        if (cy > maxGy) maxGy = cy;

        var dlv = dLArr[cur];
        var adl = Math.abs(dlv);
        var ev = errArr[cur];
        sumW += ev;
        sumCx += (cx + 0.5) * scale * ev;
        sumCy += (cy + 0.5) * scale * ev;
        sumDl += dlv;
        sumAbsDl += adl;
        if (adl > maxAbsDl) maxAbsDl = adl;
        sumChroma += chromaArr[cur];
        sumRefL += refL[cur];
        sumTestL += testL[cur];

        var leftI = cx > 0 ? cur - 1 : cur;
        var rightI = cx + 1 < gw ? cur + 1 : cur;
        var upI = cy > 0 ? cur - gw : cur;
        var downI = cy + 1 < gh ? cur + gw : cur;

        // Compute interior texture/grain gradients & Laplacian only on interior cells
        // so sharp blob boundaries do not masquerade as high-frequency grain.
        if (cx > 0 && cx + 1 < gw && cy > 0 && cy + 1 < gh &&
            mask[leftI] && mask[rightI] && mask[upI] && mask[downI]) {
          var gxDiff = Math.abs(dLArr[rightI] - dLArr[leftI]) * 0.5;
          var gyDiff = Math.abs(dLArr[downI] - dLArr[upI]) * 0.5;
          sumGx += gxDiff;
          sumGy += gyDiff;
          var lap = Math.abs(4 * dlv - (dLArr[leftI] + dLArr[rightI] + dLArr[upI] + dLArr[downI]));
          sumLap += lap;
          interiorCells++;
        }

        var refGrad = Math.abs(refL[rightI] - refL[leftI]) * 0.5 + Math.abs(refL[downI] - refL[upI]) * 0.5;
        if (refGrad > 16.0) refEdgeCells++;

        var isBoundary = false;
        for (var ndy = -1; ndy <= 1; ndy++) {
          var nny = cy + ndy;
          for (var ndx = -1; ndx <= 1; ndx++) {
            if (ndx === 0 && ndy === 0) continue;
            var nnx = cx + ndx;
            if (nnx < 0 || nnx >= gw || nny < 0 || nny >= gh) {
              isBoundary = true;
              continue;
            }
            var ni = nny * gw + nnx;
            if (!mask[ni]) {
              if (ndx === 0 || ndy === 0) isBoundary = true;
            } else if (!visited[ni]) {
              visited[ni] = 1;
              queue[qTail++] = ni;
            }
          }
        }
        if (isBoundary) perimCells++;
      }

      var cellCount = qTail;
      var area = cellCount * scale * scale;
      if (area < minArea) continue;

      var bx0 = minGx * scale;
      var by0 = minGy * scale;
      var bx1 = Math.min(width, (maxGx + 1) * scale);
      var by1 = Math.min(height, (maxGy + 1) * scale);
      var bw = Math.max(1, bx1 - bx0);
      var bh = Math.max(1, by1 - by0);
      var fillRatio = Math.min(1, area / (bw * bh));
      var aspectRatio = Math.max(bw, bh) / Math.max(1, Math.min(bw, bh));
      var perimeter = Math.max(1, perimCells * scale);
      var circularity = Math.min(1, (4 * Math.PI * area) / (perimeter * perimeter));

      // Ring/hollow score: fraction of inner 40% box cells NOT in this flaw mask
      var innerEmpty = 0, innerTotal = 0;
      var rx0 = minGx + Math.floor((maxGx - minGx) * 0.3);
      var rx1 = maxGx - Math.floor((maxGx - minGx) * 0.3);
      var ry0 = minGy + Math.floor((maxGy - minGy) * 0.3);
      var ry1 = maxGy - Math.floor((maxGy - minGy) * 0.3);
      for (var ry = ry0; ry <= ry1; ry++) {
        for (var rx = rx0; rx <= rx1; rx++) {
          innerTotal++;
          if (!mask[ry * gw + rx]) innerEmpty++;
        }
      }
      var ringScore = innerTotal > 0 ? innerEmpty / innerTotal : 0;

      var invC = 1 / cellCount;
      var blob = {
        x0: bx0,
        y0: by0,
        x1: bx1,
        y1: by1,
        w: bw,
        h: bh,
        cx: sumW > 0 ? sumCx / sumW : (bx0 + bx1) * 0.5,
        cy: sumW > 0 ? sumCy / sumW : (by0 + by1) * 0.5,
        radius: Math.max(6, Math.hypot(bw, bh) * 0.5),
        area: area,
        fillRatio: fillRatio,
        aspectRatio: aspectRatio,
        circularity: circularity,
        ringScore: ringScore,
        meanDl: sumDl * invC,
        meanAbsDl: sumAbsDl * invC,
        maxAbsDl: maxAbsDl,
        meanChromaErr: sumChroma * invC,
        refMeanLuma: sumRefL * invC,
        testMeanLuma: sumTestL * invC,
        hfEnergy: interiorCells > 0 ? sumLap / interiorCells : 0,
        dirAnisotropy: Math.abs(sumGx - sumGy) / (sumGx + sumGy + 1e-4),
        edgeRatio: refEdgeCells * invC,
        severity: area * (sumAbsDl * invC),
        scale: scale,
        cells: (function () {
          var packed = new Uint16Array(qTail * 2);
          for (var pk = 0; pk < qTail; pk++) {
            var pIdx = queue[pk];
            var pgx = pIdx % gw;
            packed[pk * 2] = pgx;
            packed[pk * 2 + 1] = (pIdx - pgx) / gw;
          }
          return packed;
        })()
      };
      blob.type = classifyFlawBlob(blob, width, height);
      var st = FLAW_STYLE[blob.type] || FLAW_STYLE.luma_blob;
      blob.label = st.label;
      blob.color = st.color;
      blob.shape = st.shape;
      blob.dash = st.dash;
      candidates.push(blob);
    }

    candidates.sort(function (a, b) { return b.severity - a.severity; });
    if (candidates.length > maxFlaws) candidates.length = maxFlaws;

    var flaws = [];
    for (var fi = 0; fi < candidates.length; fi++) {
      var c = candidates[fi];
      flaws.push({
        id: 'F' + (fi + 1),
        type: c.type,
        label: c.label,
        color: c.color,
        shape: c.shape,
        dash: c.dash,
        x0: c.x0,
        y0: c.y0,
        x1: c.x1,
        y1: c.y1,
        w: c.w,
        h: c.h,
        cx: c.cx,
        cy: c.cy,
        radius: c.radius,
        area: c.area,
        fillRatio: c.fillRatio,
        aspectRatio: c.aspectRatio,
        circularity: c.circularity,
        ringScore: c.ringScore,
        meanDl: c.meanDl,
        meanAbsDl: c.meanAbsDl,
        maxAbsDl: c.maxAbsDl,
        meanChromaErr: c.meanChromaErr,
        refMeanLuma: c.refMeanLuma,
        testMeanLuma: c.testMeanLuma,
        hfEnergy: c.hfEnergy,
        dirAnisotropy: c.dirAnisotropy,
        edgeRatio: c.edgeRatio,
        severity: c.severity,
        scale: c.scale,
        cells: c.cells
      });
    }
    return flaws;
  }

  /**
   * Compare two same-sized RGBA Uint8ClampedArray / Uint8Array buffers.
   * Returns objective metrics, spatial zone breakdown, 3x amplified signed diff
   * heatmap RGBA buffer, and CV-detected flaw regions.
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

    var flawOpts = opts;
    if (opts.detectFlaws !== false) {
      flawOpts = Object.assign({}, opts, { refLuma: refLuma, testLuma: testLuma });
    }
    var flaws = opts.detectFlaws === false ? [] : detectFlawRegions(refRgba, testRgba, width, height, flawOpts);

    return {
      width: width,
      height: height,
      gridCols: gridCols,
      gridRows: gridRows,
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
      flaws: flaws,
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
   *   cancelPt: () => void,
   *   resetPt: () => void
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
      runId: 0,
      prevMode: 'cad',
      targetSpp: 32,
      tab: 'wipe',        // 'wipe' | 'triptych' | 'diff'
      pair: 'pt_vs_photo', // 'pt_vs_photo' | 'pt_vs_slicer' | 'photo_vs_slicer'
      wipePos: 0.5,
      swapSides: false,
      showDiff: false,
      showZones: false,
      showFlaws: true,
      frames: {
        pt: null,     // { canvas, rgba, w, h, ms, spp, label }
        photo: null,
        slicer: null
      },
      metrics: {}
    };

    var byId = function (id) { return document.getElementById(id); };
    var elStatus = byId('clab-status');
    var elProgress = byId('clab-progress-bar');
    var elStage = byId('clab-stage-canvas');
    var elSummary = byId('clab-metrics-summary');
    var elFlawTable = byId('clab-flaw-tbody');
    var elTable = byId('clab-zone-tbody');
    var elSpp = byId('clab-spp-select');
    var elPair = byId('clab-pair-select');
    var elDiffChk = byId('clab-chk-diff');
    var elZonesChk = byId('clab-chk-zones');
    var elFlawsChk = byId('clab-chk-flaws');
    var elCopyFlaws = byId('clab-btn-copy-flaws');
    var elWipeBottomTab = byId('clab-wipe-bottom-tab');
    var elSwapBtn = byId('clab-swap-btn');

    function getHeatmapCanvas(m) {
      if (!m || !m.heatmapRgba) return null;
      if (!m.heatmapCanvas) {
        var c = document.createElement('canvas');
        c.width = m.width;
        c.height = m.height;
        c.getContext('2d').putImageData(new ImageData(m.heatmapRgba, m.width, m.height), 0, 0);
        m.heatmapCanvas = c;
      }
      return m.heatmapCanvas;
    }

    function setStatus(txt, pct) {
      if (elStatus) elStatus.textContent = txt;
      if (elProgress && pct != null) elProgress.style.width = Math.max(0, Math.min(100, pct)) + '%';
    }

    function grabCanvasFrame(label, ms, spp) {
      var src = hooks.getCanvas();
      if (!src || !src.width || !src.height) return null;
      var w = src.width;
      var h = src.height;
      // Cap internal compare resolution to 960px wide so CPU diff + CV runs in <15ms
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
        state.metrics[key] = compareImageBuffers(a.rgba, b.rgba, a.w, a.h, {
          gridCols: 8,
          gridRows: 8,
          heatmapGain: 3.0
        });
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

    function drawLabelPill(ctx, x, y, text, color, opts) {
      var padX = opts.padX || 3;
      var w = opts.maxWidth ? Math.min(opts.maxWidth, ctx.measureText(text).width + padX * 2) : ctx.measureText(text).width + padX * 2;
      if (w <= 14) return;
      ctx.fillStyle = opts.bg || 'rgba(10, 15, 22, 0.82)';
      ctx.fillRect(x, y, w, opts.h);
      if (opts.border) {
        ctx.strokeStyle = color;
        ctx.lineWidth = 1;
        ctx.strokeRect(x + 0.5, y + 0.5, w - 1, opts.h - 1);
      }
      ctx.fillStyle = color;
      ctx.fillText(text, x + padX, y + opts.textY);
    }

    function drawZonesOverlay(ctx, ox, oy, m) {
      if (!state.showZones || !m) return;
      ctx.save();
      ctx.font = '700 9px ui-monospace, SFMono-Regular, monospace';
      for (var i = 0; i < m.zones.length; i++) {
        var z = m.zones[i];
        var col = badgeColor(z.badge);
        var zw = z.x1 - z.x0;
        var zh = z.y1 - z.y0;
        if (z.badge === 'green') {
          ctx.strokeStyle = 'rgba(60, 232, 122, 0.28)';
          ctx.lineWidth = 0.8;
          ctx.strokeRect(ox + z.x0 + 0.5, oy + z.y0 + 0.5, zw - 1, zh - 1);
          continue;
        }
        ctx.strokeStyle = col;
        ctx.lineWidth = 1.25;
        ctx.strokeRect(ox + z.x0 + 0.75, oy + z.y0 + 0.75, zw - 1.5, zh - 1.5);
        if (zh >= 14) {
          drawLabelPill(ctx, ox + z.x0 + 2, oy + z.y0 + 2, z.id + ' ' + fmtSigned(z.dL, 1), col, {
            padX: 2, h: 12, textY: 9, maxWidth: zw - 4, bg: 'rgba(10, 15, 22, 0.80)'
          });
        }
      }
      ctx.restore();
    }

    function drawFlawsOverlay(ctx, ox, oy, m) {
      if (!state.showFlaws || !m || !m.flaws || !m.flaws.length) return;
      ctx.save();
      ctx.font = '700 10px ui-monospace, SFMono-Regular, monospace';
      for (var i = 0; i < m.flaws.length; i++) {
        var f = m.flaws[i];
        if (f.cells && f.cells.length) {
          ctx.save();
          ctx.fillStyle = f.color;
          ctx.globalAlpha = 0.22;
          var sc = f.scale || 1;
          for (var k = 0; k < f.cells.length; k += 2) {
            ctx.fillRect(ox + f.cells[k] * sc, oy + f.cells[k + 1] * sc, sc, sc);
          }
          ctx.restore();
        }
        ctx.save();
        ctx.strokeStyle = f.color;
        ctx.lineWidth = 1.75;
        if (f.dash) ctx.setLineDash(f.dash);
        if (f.shape === 'circle') {
          ctx.beginPath();
          ctx.arc(ox + f.cx, oy + f.cy, Math.max(8, f.radius * 1.04), 0, Math.PI * 2);
          ctx.stroke();
        } else {
          ctx.strokeRect(ox + f.x0 + 0.5, oy + f.y0 + 0.5, Math.max(2, f.w - 1), Math.max(2, f.h - 1));
        }
        ctx.restore();

        var tag = f.id + ' ' + f.label + ' ' + fmtSigned(f.meanDl, 1);
        var tw = ctx.measureText(tag).width + 8;
        var lx = Math.max(ox + 2, Math.min(ox + m.width - tw - 2, ox + f.x0));
        var ly = oy + f.y0 - 16;
        if (ly < oy + 2) ly = Math.min(oy + m.height - 16, oy + f.y0 + 2);
        drawLabelPill(ctx, lx, ly, tag, f.color, {
          padX: 4, h: 14, textY: 10.5, border: true, bg: 'rgba(10, 15, 22, 0.86)'
        });
      }
      ctx.restore();
    }

    function renderMetricsPanel(m, a, b) {
      if (!elSummary || !elTable) return;
      if (!m || !a || !b) {
        elSummary.innerHTML = '<div style="color:#8fa4bd;">Capture views to compute objective metrics.</div>';
        if (elFlawTable) elFlawTable.innerHTML = '';
        elTable.innerHTML = '';
        return;
      }
      var maeBadge = badgeForDelta(m.zoneMeanAbsDl);
      var flawCount = m.flaws ? m.flaws.length : 0;
      var kpi = function (lbl, val, style) {
        return '<div class="clab-kpi"><span class="clab-kpi-lbl">' + lbl + '</span><span class="clab-kpi-val"' + (style ? ' style="' + style + '"' : '') + '>' + val + '</span></div>';
      };
      elSummary.innerHTML =
        kpi(m.zones.length + '-Zone Mean |dL|', m.zoneMeanAbsDl.toFixed(2), 'color:' + badgeColor(maeBadge)) +
        kpi('Full-Frame MAE', m.fullMae.toFixed(2)) +
        kpi('Signed Bias', fmtSigned(m.signedBias, 2)) +
        kpi('PSNR / Flaws', m.psnrDb.toFixed(1) + ' dB / ' + flawCount) +
        kpi('Zones Pass/Warn/Fail', '<span style="color:#3ce87a">' + m.greenCount + '</span> / <span style="color:#facd41">' + m.yellowCount + '</span> / <span style="color:#ff5864">' + m.redCount + '</span>') +
        kpi('Frame Time (A vs B)', a.ms.toFixed(0) + ' ms vs ' + b.ms.toFixed(1) + ' ms');

      if (elFlawTable) {
        if (!flawCount) {
          elFlawTable.innerHTML = '<tr><td colspan="5" style="text-align:center;color:#3ce87a;">No structural flaws above threshold</td></tr>';
        } else {
          var fHtml = '';
          for (var fi = 0; fi < m.flaws.length; fi++) {
            var f = m.flaws[fi];
            fHtml += '<tr>' +
              '<td style="color:' + f.color + ';font-weight:700">' + f.id + '</td>' +
              '<td style="color:' + f.color + ';text-align:left">' + f.label + '</td>' +
              '<td>' + f.x0 + ',' + f.y0 + ' ' + f.w + '&times;' + f.h + '</td>' +
              '<td>' + f.area + 'px</td>' +
              '<td style="color:' + f.color + ';font-weight:700">' + fmtSigned(f.meanDl, 1) + '</td>' +
              '</tr>';
          }
          elFlawTable.innerHTML = fHtml;
        }
      }

      var sortedZones = m.zones.slice().sort(function (u, v) { return Math.abs(v.dL) - Math.abs(u.dL); });
      var html = '';
      for (var i = 0; i < sortedZones.length; i++) {
        var z = sortedZones[i];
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

      if (elWipeBottomTab) {
        var showTab = state.tab === 'wipe' && !!(fa && fb);
        elWipeBottomTab.classList.toggle('visible', showTab);
        if (showTab) {
          var pct = Math.max(0, Math.min(100, state.wipePos * 100));
          elWipeBottomTab.style.left = pct.toFixed(2) + '%';
          // Keep the compact bottom handle icon inside the frame at 0% and 100%
          var tx = pct < 4 ? 0 : (pct > 96 ? -100 : -50);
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
        // Independent layered overlays on Split Wipe: visual diff heatmap, fine grid zones, exact CV flaw outlines
        if (state.showDiff && m && m.heatmapRgba) {
          var ovCanvas = getHeatmapCanvas(m);
          if (ovCanvas) {
            ctx.save();
            ctx.globalAlpha = 0.55;
            ctx.drawImage(ovCanvas, 0, hdr);
            ctx.restore();
          }
        }
        if (state.showZones && m) {
          drawZonesOverlay(ctx, 0, hdr, m);
        }
        if (state.showFlaws && m) {
          drawFlawsOverlay(ctx, 0, hdr, m);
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
      } else if (state.tab === 'side') {
        // Pure raw side-by-side view (respects Swap sides, zero diff color overlays)
        var sw = fa.w, sh = fa.h;
        elStage.width = sw * 2 + 4;
        elStage.height = sh + hdr;
        ctx.fillStyle = '#0b0f17';
        ctx.fillRect(0, 0, elStage.width, elStage.height);
        drawBanner(ctx, 0, 0, sw, hdr, 'LEFT (RAW): ' + fa.label, fa.ms.toFixed(1) + ' ms' + (fa.spp ? ' (' + fa.spp + ' SPP)' : ''), '#5ab0ff');
        drawBanner(ctx, sw + 4, 0, sw, hdr, 'RIGHT (RAW): ' + fb.label, fb.ms.toFixed(1) + ' ms' + (fb.spp ? ' (' + fb.spp + ' SPP)' : ''), '#3ce87a');
        ctx.drawImage(fa.canvas, 0, hdr);
        ctx.drawImage(fb.canvas, sw + 4, hdr);
      } else if (state.tab === 'triptych') {
        var fSl = state.frames.slicer, fPh = state.frames.photo, fPt = state.frames.pt;
        if (!fSl || !fPh || !fPt) return;
        var tw = fPt.w, th = fPt.h;
        elStage.width = tw * 3;
        elStage.height = th + hdr;
        var mPh = ensureMetrics('pt_vs_photo', fPt, fPh);
        var mSl = ensureMetrics('pt_vs_slicer', fPt, fSl);
        drawBanner(ctx, 0, 0, tw, hdr, 'VIEW 1: SLICER / CAD (60 FPS)', fSl.ms.toFixed(1) + ' ms  |  Role Colors + Shared PEI Shadows (MAE ' + mSl.fullMae.toFixed(1) + ')', '#6ec8ff');
        drawBanner(ctx, tw, 0, tw, hdr, 'VIEW 2: FAST PHOTO (60 FPS)', fPh.ms.toFixed(1) + ' ms  |  Zone |dL|=' + mPh.zoneMeanAbsDl.toFixed(2) + '  |  ' + mPh.greenCount + '/' + mPh.zones.length + ' Green', '#3ce87a');
        drawBanner(ctx, tw * 2, 0, tw, hdr, 'VIEW 3: RENDER PHOTO (' + fPt.spp + ' SPP)', fPt.ms.toFixed(0) + ' ms path-traced target', '#5ab0ff');
        ctx.drawImage(fSl.canvas, 0, hdr);
        ctx.drawImage(fPh.canvas, tw, hdr);
        ctx.drawImage(fPt.canvas, tw * 2, hdr);
      } else {
        // 'diff': 4-panel objective view (A: Reference | B: Candidate + Overlays | C: 3x Heatmap | D: Slicer)
        var dw = fa.w, dh = fa.h;
        elStage.width = dw * 2;
        elStage.height = (dh + hdr) * 2;
        ctx.fillStyle = '#0e121a';
        ctx.fillRect(0, 0, elStage.width, elStage.height);

        drawBanner(ctx, 0, 0, dw, hdr, 'A. REFERENCE: ' + fa.label, fa.ms.toFixed(0) + ' ms' + (fa.spp ? ' (' + fa.spp + ' SPP)' : ''), '#5ab0ff');
        ctx.drawImage(fa.canvas, 0, hdr);

        drawBanner(ctx, dw, 0, dw, hdr, 'B. CANDIDATE: ' + fb.label, 'Zone Mean |dL|=' + m.zoneMeanAbsDl.toFixed(2) + '  |  ' + m.greenCount + '/' + m.zones.length + ' Green, ' + (m.flaws ? m.flaws.length : 0) + ' Flaws', '#3ce87a');
        ctx.drawImage(fb.canvas, dw, hdr);
        drawZonesOverlay(ctx, dw, hdr, m);
        drawFlawsOverlay(ctx, dw, hdr, m);

        drawBanner(ctx, 0, dh + hdr, dw, hdr, 'C. 3x AMPLIFIED SIGNED DIFF HEATMAP', 'Red/Orange = Candidate Brighter  |  Cyan/Blue = Candidate Darker', '#faaf3c');
        var hmCanvas = getHeatmapCanvas(m);
        if (hmCanvas) ctx.drawImage(hmCanvas, 0, dh + hdr * 2);
        drawZonesOverlay(ctx, 0, dh + hdr * 2, m);
        drawFlawsOverlay(ctx, 0, dh + hdr * 2, m);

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
      // Preempt any in-flight capture/PT run immediately when Recapture/Reslice is clicked.
      var myRun = ++state.runId;
      var isStale = function () { return state.cancelled || state.runId !== myRun; };
      state.capturing = true;
      state.cancelled = false;
      state.metrics = {};
      state.targetSpp = elSpp ? Number(elSpp.value) || 32 : 32;
      hooks.cancelPt();

      try {
        setStatus('Capturing 60 FPS Slicer view...', 10);
        hooks.setMode('cad');
        await nextFrame();
        if (isStale()) return;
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
        if (isStale()) return;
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
        while (!isStale() && spp < state.targetSpp && guard < maxSteps) {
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
        if (isStale()) return;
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
        if (!isStale()) setStatus('Capture failed: ' + String((err && err.message) || err), 0);
      } finally {
        if (state.runId === myRun) state.capturing = false;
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
      state.runId++;
      state.cancelled = true;
      state.open = false;
      hooks.cancelPt();
      modal.classList.remove('open');
      modal.setAttribute('aria-hidden', 'true');
      hooks.setMode(state.prevMode);
      hooks.renderNow();
    }

    // Wire UI controls
    var btnClose = byId('clab-btn-close');
    if (btnClose) btnClose.addEventListener('click', close);
    var btnRecap = byId('clab-btn-recapture');
    if (btnRecap) btnRecap.addEventListener('click', runCapture);
    var btnExport = byId('clab-btn-export');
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
    var bindToggle = function (el, key) {
      if (!el) return;
      el.addEventListener('change', function () {
        state[key] = !!el.checked;
        renderStage();
      });
    };
    bindToggle(elDiffChk, 'showDiff');
    bindToggle(elZonesChk, 'showZones');
    bindToggle(elFlawsChk, 'showFlaws');
    if (elCopyFlaws) {
      elCopyFlaws.addEventListener('click', function () {
        var pairInfo = activePairFrames();
        var m = ensureMetrics(pairInfo[2], pairInfo[0], pairInfo[1]);
        if (!m || !m.flaws) return;
        var payload = {
          pair: pairInfo[2],
          width: m.width,
          height: m.height,
          fullMae: Number(m.fullMae.toFixed(3)),
          signedBias: Number(m.signedBias.toFixed(3)),
          flaws: m.flaws.map(function (f) {
            return {
              id: f.id,
              type: f.type,
              label: f.label,
              shape: f.shape,
              bbox: [f.x0, f.y0, f.x1, f.y1],
              centroid: [Math.round(f.cx), Math.round(f.cy)],
              radius: Math.round(f.radius),
              areaPx: f.area,
              meanDl: Number(f.meanDl.toFixed(2)),
              meanAbsDl: Number(f.meanAbsDl.toFixed(2)),
              maxAbsDl: Number(f.maxAbsDl.toFixed(2)),
              hfEnergy: Number(f.hfEnergy.toFixed(2)),
              dirAnisotropy: Number(f.dirAnisotropy.toFixed(2)),
              edgeRatio: Number(f.edgeRatio.toFixed(2)),
              ringScore: Number(f.ringScore.toFixed(2))
            };
          })
        };
        var txt = JSON.stringify(payload, null, 2);
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(txt).then(function () {
            setStatus('Copied ' + payload.flaws.length + ' structured CV flaw regions to clipboard');
          }).catch(function () {});
        }
      });
    }
    var updateWipeFromClientX = function (clientX) {
      if (!elStage || state.tab !== 'wipe') return;
      var rect = elStage.getBoundingClientRect();
      if (!rect.width) return;
      state.wipePos = Math.max(0.0, Math.min(1.0, (clientX - rect.left) / rect.width));
      renderStage();
    };
    // Bottom wipe handle / swap button: drag moves the wipe bar, clean tap flips sides
    var swapHandleTarget = elWipeBottomTab || elSwapBtn;
    if (swapHandleTarget) {
      var handleActive = false;
      var handlePointerId = null;
      var handleStartX = 0;
      var handleStartY = 0;
      var handleMoved = false;
      var handleStartedOnSwap = false;
      var suppressSwapClick = false;
      var clearHandleDrag = function () {
        if (handlePointerId != null && swapHandleTarget.releasePointerCapture) {
          try { swapHandleTarget.releasePointerCapture(handlePointerId); } catch (_) {}
        }
        handleActive = false;
        handlePointerId = null;
        handleMoved = false;
        handleStartedOnSwap = false;
      };
      swapHandleTarget.addEventListener('pointerdown', function (ev) {
        if (state.tab !== 'wipe') return;
        ev.stopPropagation();
        handleActive = true;
        handlePointerId = ev.pointerId != null ? ev.pointerId : null;
        handleStartX = ev.clientX;
        handleStartY = ev.clientY;
        handleMoved = false;
        handleStartedOnSwap = !!(elSwapBtn && (ev.target === elSwapBtn || elSwapBtn.contains(ev.target)));
        suppressSwapClick = false;
        if (handlePointerId != null && swapHandleTarget.setPointerCapture) {
          try { swapHandleTarget.setPointerCapture(handlePointerId); } catch (_) {}
        }
      });
      swapHandleTarget.addEventListener('pointermove', function (ev) {
        if (!handleActive) return;
        if (handlePointerId != null && ev.pointerId != null && ev.pointerId !== handlePointerId) return;
        if (!handleMoved && Math.hypot(ev.clientX - handleStartX, ev.clientY - handleStartY) > 4) {
          handleMoved = true;
        }
        if (handleMoved) {
          ev.preventDefault();
          ev.stopPropagation();
          updateWipeFromClientX(ev.clientX);
        }
      });
      swapHandleTarget.addEventListener('pointerup', function (ev) {
        if (!handleActive) return;
        if (handlePointerId != null && ev.pointerId != null && ev.pointerId !== handlePointerId) return;
        var wasMoved = handleMoved;
        var wasSwapTap = !wasMoved && handleStartedOnSwap;
        clearHandleDrag();
        if (wasMoved || wasSwapTap) {
          suppressSwapClick = true;
        }
        if (wasSwapTap) {
          state.swapSides = !state.swapSides;
          renderStage();
        }
      });
      swapHandleTarget.addEventListener('pointercancel', clearHandleDrag);
      if (elSwapBtn) {
        elSwapBtn.addEventListener('click', function (ev) {
          ev.preventDefault();
          ev.stopPropagation();
          if (suppressSwapClick) {
            suppressSwapClick = false;
            return;
          }
          // Keyboard activation (Enter/Space) fires click without pointerdown
          state.swapSides = !state.swapSides;
          renderStage();
        });
      }
    }
    // Interactive canvas drag for split-screen wipe (mouse + touch via pointer capture)
    if (elStage) {
      var dragging = false;
      var dragPointerId = null;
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
    FLAW_STYLE: FLAW_STYLE,
    computeLuma: computeLuma,
    badgeForDelta: badgeForDelta,
    classifyFlawBlob: classifyFlawBlob,
    detectFlawRegions: detectFlawRegions,
    compareImageBuffers: compareImageBuffers,
    mountCompareLab: mountCompareLab
  };
});
