/**
 * VizUtil — tiny pure helpers shared by the viewer UI and its node tests.
 *
 * UMD, zero dependencies, no DOM access: index.html calls these from event
 * handlers, viewer/tests/viz_util_test.js pins their behavior.
 */
(function (root, factory) {
  'use strict';
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.VizUtil = factory();
  }
}(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  // Parse a standalone ";Z:<height>" G-code comment row (PrusaSlicer emits it
  // on the line after ;LAYER_CHANGE). Returns mm, or null when absent/invalid.
  function parseStandaloneZ(comment) {
    if (typeof comment !== 'string') return null;
    var m = comment.match(/^\s*Z\s*:\s*([-+]?\d*\.?\d+(?:[eE][-+]?\d+)?)/i);
    if (!m) return null;
    var v = parseFloat(m[1]);
    return (typeof v === 'number' && isFinite(v) && v >= 0) ? v : null;
  }

  // Parse a ";HEIGHT:<h>" / ";LAYER_HEIGHT:<h>" tag. Returns mm, or null.
  function parseHeightTag(comment) {
    if (typeof comment !== 'string') return null;
    if (!/^(LAYER_)?HEIGHT\s*:/i.test(comment.trim())) return null;
    var m = comment.match(/:\s*([-+]?[\d.]+)/);
    if (!m) return null;
    var v = parseFloat(m[1]);
    return (v > 0 && isFinite(v)) ? v : null;
  }

  // Recenter reference moves from bed coordinates to the origin, in place.
  // Non-finite centers or missing move lists are no-ops. Returns layers.
  function recenterMoves(layers, cx, cy) {
    if (!isFinite(cx) || !isFinite(cy)) return layers;
    if (!layers) return layers;
    for (var l = 0; l < layers.length; l++) {
      var moves = layers[l] && layers[l].moves;
      if (!moves) continue;
      for (var i = 0; i < moves.length; i++) {
        var m = moves[i];
        if (typeof m.x1 === 'number') m.x1 -= cx;
        if (typeof m.x2 === 'number') m.x2 -= cx;
        if (typeof m.y1 === 'number') m.y1 -= cy;
        if (typeof m.y2 === 'number') m.y2 -= cy;
      }
    }
    return layers;
  }

  // Index of the reference layer whose z is nearest targetZ.
  // refLayers: [{z:number}...] ascending. Returns 0 when empty/unusable.
  function nearestRefIndex(refLayers, targetZ) {
    if (!refLayers || refLayers.length === 0) return 0;
    var best = 0, bd = Infinity, found = false;
    for (var i = 0; i < refLayers.length; i++) {
      var z = refLayers[i] && refLayers[i].z;
      if (typeof z !== 'number' || !isFinite(z)) continue;
      var d = Math.abs(z - targetZ);
      if (d < bd) { bd = d; best = i; found = true; }
    }
    return found ? best : 0;
  }

  // Reference index range covering [zMin,zMax] (inclusive, clamped).
  // Inverted inputs are swapped; an empty result falls back to one nearest
  // index so the caller never renders nothing when data exists.
  function refIndexRangeForZ(refLayers, zMin, zMax) {
    var n = (refLayers && refLayers.length) || 0;
    if (n === 0) return { rMin: 0, rMax: -1 };
    if (!(zMin <= zMax)) { var t = zMin; zMin = zMax; zMax = t; }
    var rMin = 0;
    while (rMin < n - 1) {
      var z = refLayers[rMin] && refLayers[rMin].z;
      if (typeof z === 'number' && isFinite(z) && z >= zMin) break;
      rMin++;
    }
    var rMax = n - 1;
    while (rMax > 0) {
      var z2 = refLayers[rMax] && refLayers[rMax].z;
      if (typeof z2 === 'number' && isFinite(z2) && z2 <= zMax) break;
      rMax--;
    }
    if (rMax < rMin) {
      var mid = Math.round((rMin + rMax) / 2);
      mid = Math.max(0, Math.min(n - 1, mid));
      rMin = mid; rMax = mid;
    }
    return { rMin: rMin, rMax: rMax };
  }

  // Clamp min/max into [0,total] with dual-slider push behavior, plus an
  // optional single-layer lock (min==max==driven handle).
  // changed: 'min' | 'max' | anything else. lock: boolean.
  function pinLayerRange(minVal, maxVal, total, changed, lock) {
    var t = Math.max(0, parseInt(total, 10) || 0);
    var lo = parseInt(minVal, 10);
    var hi = parseInt(maxVal, 10);
    lo = isFinite(lo) ? lo : 0;
    hi = isFinite(hi) ? hi : 0;
    lo = Math.max(0, Math.min(t, lo));
    hi = Math.max(0, Math.min(t, hi));
    if (lock) {
      if (changed === 'min') { hi = lo; } else { lo = hi; }
    } else if (lo > hi) {
      if (changed === 'min') { hi = lo; } else { lo = hi; }
    }
    return { min: lo, max: hi };
  }

  // Binary search: first index with cum[idx] >= targetDist (mirrors the
  // playhead lookup in updateNozzlePosition). Returns -1 when empty.
  function findActiveMoveIndex(cumArray, count, targetDist) {
    var n = Math.max(0, Math.min(count | 0, cumArray ? cumArray.length : 0));
    if (n <= 0) return -1;
    var lo = 0, hi = n - 1;
    while (lo < hi) {
      var mid = (lo + hi) >> 1;
      if (cumArray[mid] < targetDist) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  }

  function fmt(n, d) {
    var v = Number(n);
    if (!isFinite(v)) return 'n/a';
    return v.toFixed(d === undefined ? 2 : d);
  }

  // Build the copy-debug payload from a plain state object (no DOM access).
  // Every field is optional; missing pieces render as n/a, never throw.
  function buildDebugDetails(s) {
    s = s || {};
    var lines = [];
    var d = s.date || new Date().toISOString();
    lines.push('VectraFW viewer debug — ' + d);
    lines.push('file: ' + (s.file || 'n/a') + ' | layers total ' +
      (s.layersTotal != null ? s.layersTotal : 'n/a'));
    lines.push('range: ' + (s.minLayer != null ? s.minLayer : '?') + '..' +
      (s.maxLayer != null ? s.maxLayer : '?') +
      ' (z ' + (s.minZ != null ? fmt(s.minZ, 3) : '?') + '..' +
      (s.maxZ != null ? fmt(s.maxZ, 3) : '?') + ' mm)' +
      ' | intra ' + (s.intraPct != null ? s.intraPct : '?') + '%' +
      ' | ' + (s.playing ? ('playing @' + (s.speed || '?') + 'x') : 'paused'));
    if (s.nozzle) {
      lines.push('nozzle: (' + fmt(s.nozzle.x) + ', ' + fmt(s.nozzle.y) + ', ' +
        fmt(s.nozzle.z, 3) + ') mm');
    } else {
      lines.push('nozzle: n/a');
    }
    var m = s.move || null;
    if (m) {
      lines.push('move ' + (m.index != null ? m.index : '?') + '/' +
        (m.count != null ? m.count : '?') +
        ': role=' + (m.role || '?') +
        ' feed=' + (m.feed != null ? fmt(m.feed, 0) : '?') + 'mm/s' +
        ' speed=' + (m.speed != null ? fmt(m.speed, 1) : '?') + 'mm/s' +
        ' len=' + (m.len != null ? fmt(m.len, 3) : '?') + 'mm' +
        ' @(' + fmt(m.x) + ', ' + fmt(m.y) + ', ' + fmt(m.z, 3) + ')');
    } else {
      lines.push('move: n/a');
    }
    lines.push('visible: ' + (s.visibleLayers != null ? s.visibleLayers : '?') +
      ' layers | instances ' + (s.instances != null ? s.instances : '?') +
      ' | travel verts ' + (s.travelVerts != null ? s.travelVerts : '?') +
      ' | mode ' + (s.renderMode || '?'));
    if (s.camera) {
      lines.push('camera: pos(' + fmt(s.camera.px) + ', ' + fmt(s.camera.py) +
        ', ' + fmt(s.camera.pz) + ')' +
        ' target(' + fmt(s.camera.tx) + ', ' + fmt(s.camera.ty) +
        ', ' + fmt(s.camera.tz) + ')');
    } else {
      lines.push('camera: n/a');
    }
    lines.push('renderer: calls ' + (s.drawCalls != null ? s.drawCalls : '?') +
      ' tris ' + (s.tris != null ? s.tris : '?') +
      ' | errors ' + (s.errors != null ? s.errors : 0));
    return lines.join('\n');
  }

  return {
    parseStandaloneZ: parseStandaloneZ,
    parseHeightTag: parseHeightTag,
    recenterMoves: recenterMoves,
    nearestRefIndex: nearestRefIndex,
    refIndexRangeForZ: refIndexRangeForZ,
    pinLayerRange: pinLayerRange,
    findActiveMoveIndex: findActiveMoveIndex,
    buildDebugDetails: buildDebugDetails
  };
}));
