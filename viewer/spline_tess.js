/**
 * VectraIR quintic toolpath tessellation.
 *
 * The `.vir` stream stores every extrusion/travel move as a quintic polynomial
 * P(u) = c0 + c1*u + c2*u^2 + ... + c5*u^5. Rendering one straight chord per
 * packet throws away all curvature and is what made the preview look faceted.
 *
 * This module adaptively subdivides each polynomial until the chord-to-arc
 * deviation of every emitted segment is below `flatnessMm` (or a safety depth
 * cap is reached). Only genuinely curved packets pay for extra segments;
 * straight infill/travel chords still emit a single segment.
 *
 * Pure and dependency-free so it can be unit tested under Node (see
 * viewer/tests/tessellation_bench.js).
 */
(function (root, factory) {
  'use strict';
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.VectraSpline = factory();
  }
}(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  // Flatness threshold (mm) used by the adaptive subdivision test: every
  // emitted chord stays within ~0.05 mm of the true quintic (the 3-probe test
  // can under-read by ~10%, hence the margin). At normal preview zoom that is
  // well under a fifth of a pixel (a 220 mm model spans ~800 px), and it is
  // 8x finer than a 0.4 mm nozzle, so corners look smooth while straight infill
  // still costs exactly one segment.
  var DEFAULT_FLATNESS_MM = 0.045;

  // Hard cap: 2^5 = 32 segments for a pathological packet. Real benchmarks
  // need at most 11 and 99.9% need 4 or fewer.
  var MAX_SUBDIV_DEPTH = 5;

  // Segments shorter than this cannot show visible curvature at print scale.
  var MIN_CHORD_MM = 0.12;

  function horner6(c, u) {
    return ((((c[5] * u + c[4]) * u + c[3]) * u + c[2]) * u + c[1]) * u + c[0];
  }

  /**
   * Squared distance from point p to the chord p0-p1 (clamped at the ends).
   * Squared so the flatness test never needs a sqrt.
   */
  function pointChordDistanceSq(px, py, pz, x0, y0, z0, x1, y1, z1) {
    var abx = x1 - x0;
    var aby = y1 - y0;
    var abz = z1 - z0;
    var len2 = abx * abx + aby * aby + abz * abz;
    var apx = px - x0;
    var apy = py - y0;
    var apz = pz - z0;

    if (len2 < 1e-12) {
      return apx * apx + apy * apy + apz * apz;
    }

    var t = (apx * abx + apy * aby + apz * abz) / len2;
    if (t < 0) t = 0;
    else if (t > 1) t = 1;

    var dx = apx - t * abx;
    var dy = apy - t * aby;
    var dz = apz - t * abz;
    return dx * dx + dy * dy + dz * dz;
  }

  /**
   * Recursively tessellate one quintic packet.
   *
   * @param {ArrayLike<number>} cx 6 x-coefficients (c0..c5)
   * @param {ArrayLike<number>} cy 6 y-coefficients
   * @param {ArrayLike<number>} cz 6 z-coefficients
   * @param {Function} emit Called once per output segment, in path order:
   *        emit(x0, y0, z0, x1, y1, z1, u0, u1)
   * @param {{flatnessMm?: number, maxDepth?: number}} [opts]
   * @returns {number} number of emitted segments
   */
  function tessellate(cx, cy, cz, emit, opts) {
    var flatness = (opts && opts.flatnessMm > 0) ? opts.flatnessMm : DEFAULT_FLATNESS_MM;
    var maxDepth = (opts && opts.maxDepth >= 0) ? opts.maxDepth : MAX_SUBDIV_DEPTH;
    var flatness2 = flatness * flatness;

    var x0 = cx[0];
    var y0 = cy[0];
    var z0 = cz[0];
    var x1 = cx[0] + cx[1] + cx[2] + cx[3] + cx[4] + cx[5];
    var y1 = cy[0] + cy[1] + cy[2] + cy[3] + cy[4] + cy[5];
    var z1 = cz[0] + cz[1] + cz[2] + cz[3] + cz[4] + cz[5];

    var dx = x1 - x0;
    var dy = y1 - y0;
    var dz = z1 - z0;
    if (dx * dx + dy * dy + dz * dz < MIN_CHORD_MM * MIN_CHORD_MM) {
      emit(x0, y0, z0, x1, y1, z1, 0, 1);
      return 1;
    }

    var count = 0;

    function subdivide(a0, ax, ay, az, a1, bx, by, bz, depth) {
      // Three interior probes are enough to catch the S-shaped packets that a
      // midpoint-only flatness test misses.
      var u25 = a0 + (a1 - a0) * 0.25;
      var u50 = a0 + (a1 - a0) * 0.5;
      var u75 = a0 + (a1 - a0) * 0.75;

      var p25x = horner6(cx, u25);
      var p25y = horner6(cy, u25);
      var p25z = horner6(cz, u25);
      var p50x = horner6(cx, u50);
      var p50y = horner6(cy, u50);
      var p50z = horner6(cz, u50);
      var p75x = horner6(cx, u75);
      var p75y = horner6(cy, u75);
      var p75z = horner6(cz, u75);

      var dev = pointChordDistanceSq(p25x, p25y, p25z, ax, ay, az, bx, by, bz);
      var d50 = pointChordDistanceSq(p50x, p50y, p50z, ax, ay, az, bx, by, bz);
      if (d50 > dev) dev = d50;
      var d75 = pointChordDistanceSq(p75x, p75y, p75z, ax, ay, az, bx, by, bz);
      if (d75 > dev) dev = d75;

      if (dev <= flatness2 || depth >= maxDepth) {
        emit(ax, ay, az, bx, by, bz, a0, a1);
        count++;
        return;
      }

      subdivide(a0, ax, ay, az, u50, p50x, p50y, p50z, depth + 1);
      subdivide(u50, p50x, p50y, p50z, a1, bx, by, bz, depth + 1);
    }

    subdivide(0, x0, y0, z0, 1, x1, y1, z1, 0);
    return count;
  }

  /** Convenience wrapper used by tests/tuning: count segments without emitting. */
  function countSegments(cx, cy, cz, opts) {
    return tessellate(cx, cy, cz, function () {}, opts);
  }

  /** Evaluate the quintic at parameter u (0..1). */
  function evaluate(cx, cy, cz, u, out) {
    var p = out || [0, 0, 0];
    p[0] = horner6(cx, u);
    p[1] = horner6(cy, u);
    p[2] = horner6(cz, u);
    return p;
  }

  return {
    DEFAULT_FLATNESS_MM: DEFAULT_FLATNESS_MM,
    MAX_SUBDIV_DEPTH: MAX_SUBDIV_DEPTH,
    MIN_CHORD_MM: MIN_CHORD_MM,
    horner6: horner6,
    pointChordDistanceSq: pointChordDistanceSq,
    tessellate: tessellate,
    countSegments: countSegments,
    evaluate: evaluate
  };
}));
