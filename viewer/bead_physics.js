/**
 * VectraFW extrusion-bead physics.
 *
 * The preview used to draw every tessellated chord as a rigid rectangular
 * ribbon with a constant width. Real FDM beads are *round*, wider and flatter
 * when the nozzle is close to the part, thinner when the hotend cannot keep up,
 * blobby where the planner dumps pressure, and they ooze while travelling.
 *
 * This module computes, for every visible extrusion segment, the parameters a
 * GPU shader needs to sweep a rounded bead profile:
 *
 *   - half-widths on each side (inside/outside of a turn),
 *   - bead height (flow-limited; squish only widens),
 *   - start/end radial bulge (pressure blobs + seam), and
 *   - start/end lateral smear (input-shaper ringing / nozzle drag).
 *
 * Everything is derived from the machine profile (nozzle, layer height, flow
 * limit, pressure advance, retraction, shaper frequencies) plus the per-move
 * speed/duration already stored in the `.vir` stream. The functions are pure
 * and dependency-free so they can be unit tested under Node.
 *
 * No allocation happens in the per-segment loop: scratch arrays are reused
 * across layers and the caller supplies the instance buffers to fill.
 */
(function (root, factory) {
  'use strict';
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.BeadPhysics = factory();
  }
}(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  /**
   * FlashForge Adventurer 5M / Klipper profile.
   * Values mirror crates/vectra-core/tests/fixtures/ad5m_klipper_base.cfg and
   * the shaper table in vectra-mcu-main/src/settings_store.rs.
   */
  var MACHINE_AD5M = {
    id: 'flashforge-ad5m',
    name: 'FlashForge Adventurer 5M (Klipper)',
    nozzleDiameterMm: 0.40,
    filamentDiameterMm: 1.75,
    layerHeightMm: 0.20,
    maxVelocityMmS: 600,
    maxAccelMmS2: 20000,
    squareCornerVelocityMmS: 25,
    pressureAdvanceS: 0.035,
    pressureSmoothTimeS: 0.040,
    retractLengthMm: 0.8,
    retractSpeedMmS: 35,
    maxVolumetricFlowMm3S: 15.0,
    shaperFreqXHz: 45.0,
    shaperFreqYHz: 42.0,
    dampingZeta: 0.05,
    // Effective melt/compression time constant, minus the pressure-advance
    // precompensation. Controls how quickly a seam blob settles.
    meltTauS: 0.075,
    oozeOnsetC: 170.0,
    oozeFullC: 225.0,
    oozeDecayMm: 9.0
  };

  var ROLE_FLOW = {
    outerWall: 1.00,
    innerWall: 1.00,
    solidSkin: 1.00,
    infill: 1.00,
    bridge: 0.90,
    overhang: 0.94,
    support: 0.96,
    brim: 1.00,
    skirt: 1.00,
    aero: 1.00,
    travel: 0
  };

  function clamp(v, lo, hi) {
    return v < lo ? lo : (v > hi ? hi : v);
  }

  function resolveMachine(overrides) {
    var m = {};
    for (var k in MACHINE_AD5M) {
      if (Object.prototype.hasOwnProperty.call(MACHINE_AD5M, k)) m[k] = MACHINE_AD5M[k];
    }
    if (overrides) {
      for (var k2 in overrides) {
        if (Object.prototype.hasOwnProperty.call(overrides, k2) && overrides[k2] !== undefined) {
          m[k2] = overrides[k2];
        }
      }
    }
    m.shaperFreqMeanHz = 0.5 * (m.shaperFreqXHz + m.shaperFreqYHz);
    return m;
  }

  /**
   * Lateral spreading of a bead squashed between the nozzle and the layer
   * below. Slow moves dwell longer and flatten/widen the bead; bridges and
   * overhangs are not squashed (they hang in free air).
   */
  function squishFactor(speedMmS, role) {
    if (role === 'bridge' || role === 'overhang') return 1.0;
    var s = 1.0 + 0.12 * Math.pow(42.0 / Math.max(6.0, speedMmS), 1.1);
    return clamp(s, 1.0, 1.12);
  }

  /** Fraction of the commanded flow the hotend can actually melt. */
  function volumetricCap(areaMm2, speedMmS, machine) {
    var q = areaMm2 * speedMmS;
    if (!(q > machine.maxVolumetricFlowMm3S)) return 1.0;
    return machine.maxVolumetricFlowMm3S / q;
  }

  /** 0..1 residual ooze for a travel move (hot nozzle + no retraction). */
  function travelOoze(move, lengthMm, machine) {
    var temp = move && move.nozzleTemp ? move.nozzleTemp : 215.0;
    var tempF = clamp((temp - machine.oozeOnsetC) / Math.max(1, machine.oozeFullC - machine.oozeOnsetC), 0, 1);
    if (tempF <= 0) return 0;
    var distF = Math.exp(-Math.max(0, lengthMm) / machine.oozeDecayMm);
    // Retraction is assumed for anything longer than the configured retract
    // length. Residual pressure still leaves a faint wisp.
    var retractF = lengthMm > machine.retractLengthMm * 1.5 ? 0.30 : 1.0;
    return clamp(tempF * distF * retractF, 0, 1);
  }

  /** Amplitude (mm) of post-corner ringing from the configured shaper. */
  function ringingAmplitude(turnRad, speedMmS, machine) {
    var omega = 2.0 * Math.PI * machine.shaperFreqMeanHz;
    var accel = machine.maxAccelMmS2 * 0.25;
    var amp = 0.45 * accel / (omega * omega);
    var speedF = clamp(speedMmS / 60.0, 0.4, 1.5);
    return Math.min(0.050, amp * Math.min(1, Math.abs(turnRad)) * speedF);
  }

  // ---------------------------------------------------------------- scratch
  var S = null;

  function scratch(n) {
    if (S && S.n >= n) return S;
    S = {
      n: n,
      dirX: new Float32Array(n),
      dirY: new Float32Array(n),
      len: new Float32Array(n),
      hw: new Float32Array(n),
      hh: new Float32Array(n),
      speed: new Float32Array(n),
      isExt: new Uint8Array(n),
      vis: new Uint8Array(n),
      runDist: new Float32Array(n),
      runRemain: new Float32Array(n),
      ooze: new Float32Array(n),
      contig: new Uint8Array(n),
      jNx: new Float32Array(n + 1),
      jNy: new Float32Array(n + 1),
      jWl: new Float32Array(n + 1),
      jWr: new Float32Array(n + 1),
      jH: new Float32Array(n + 1),
      jB: new Float32Array(n + 1),
      jS: new Float32Array(n + 1),
      jOk: new Uint8Array(n + 1)
    };
    return S;
  }

  function alwaysVisible() { return true; }

  /**
   * Compute the bead instance stream for one layer.
   *
   * @param {Array} moves Render moves (tessellated chords) for the layer.
   * @param {Object} machine Machine profile (see MACHINE_AD5M).
   * @param {Object} opts { physics, squish, ringing, visible, nominalWidthMm, nominalHeightMm, layerIdx }
   * @param {Object} out Destination buffers:
   *        { p0, p1, nrm, wid, hgt, bulge, smear, instOf, offsets, moveOf }
   * @returns {{count:number, instOf:Int32Array, offsets:Int32Array, moveOf:Int32Array, ooze:Float32Array}}
   */
  function computeLayer(moves, machine, opts, out) {
    opts = opts || {};
    var n = moves ? moves.length : 0;
    var phys = opts.physics !== false;
    var ringOn = phys && opts.ringing !== false;
    var squishOn = opts.squish !== false;
    var visFn = opts.visible || alwaysVisible;
    var defW = opts.nominalWidthMm > 0 ? opts.nominalWidthMm : machine.nozzleDiameterMm * 1.05;
    var defH = opts.nominalHeightMm > 0 ? opts.nominalHeightMm : machine.layerHeightMm;
    var maxWidth = machine.nozzleDiameterMm * 1.75;

    if (!n) {
      return {
        count: 0,
        instOf: out && out.instOf ? out.instOf : new Int32Array(0),
        offsets: out && out.offsets ? out.offsets : new Int32Array(0),
        moveOf: out && out.moveOf ? out.moveOf : new Int32Array(0),
        ooze: out && out.ooze ? out.ooze : new Float32Array(0)
      };
    }

    var s = scratch(n + 1);
    var dirX = s.dirX, dirY = s.dirY, len = s.len, hw = s.hw, hh = s.hh;
    var speed = s.speed, isExt = s.isExt, vis = s.vis;
    var runDist = s.runDist, runRemain = s.runRemain, ooze = s.ooze, contig = s.contig;

    // ---------------------------------------------------------- pass 1: moves
    var pressure = phys ? 0.72 : 1.0;
    var prevX = 0, prevY = 0, prevZ = 0;

    for (var i = 0; i < n; i++) {
      var m = moves[i];
      var dx = m.x2 - m.x1;
      var dy = m.y2 - m.y1;
      var dz = m.z2 - m.z1;
      var L = Math.sqrt(dx * dx + dy * dy + dz * dz);
      len[i] = L;
      if (L > 1e-9) {
        dirX[i] = dx / L;
        dirY[i] = dy / L;
      } else {
        dirX[i] = 0;
        dirY[i] = 0;
      }

      contig[i] = (i > 0 && L > 1e-9) ? (Math.abs(m.x1 - prevX) < 1e-3 && Math.abs(m.y1 - prevY) < 1e-3 && Math.abs(m.z1 - prevZ) < 1e-3 ? 1 : 0) : 0;
      prevX = m.x2; prevY = m.y2; prevZ = m.z2;

      var isExtrusion = !!(m.isExtrude && m.role !== 'travel' &&
        !(m.nominalWidthMm !== undefined && m.nominalWidthMm <= 0));
      isExt[i] = isExtrusion ? 1 : 0;
      vis[i] = visFn(m, i) ? 1 : 0;

      var dur = m.durationS;
      if (!(dur > 1e-6)) {
        var feed = (m.f && m.f > 0) ? m.f / 60.0 : 50.0;
        dur = L / Math.max(1.0, feed);
      }
      var vCmd = L / Math.max(1e-6, dur);
      var v = clamp(vCmd > 1.0 ? vCmd : ((m.f && m.f > 0) ? m.f / 60.0 : 50.0), 1.0, machine.maxVelocityMmS);
      speed[i] = v;
      ooze[i] = 0;

      if (!isExtrusion) {
        var travelling = !m.isExtrude || m.role === 'travel';
        if (travelling) {
          ooze[i] = phys ? travelOoze(m, L, machine) : 0;
          pressure *= Math.exp(-Math.max(0.0005, dur) / 0.06);
          if (L > machine.retractLengthMm * 1.5) pressure = Math.min(pressure, 0.30);
        }
        hw[i] = 0;
        hh[i] = 0;
        continue;
      }

      var wNom = (m.nominalWidthMm > 0) ? m.nominalWidthMm : defW;
      var hNom = (m.nominalHeightMm > 0) ? m.nominalHeightMm : defH;

      // Melt pressure: a first-order lag. Pressure advance removes most of the
      // lag, so the effective time constant is short; what remains is what you
      // actually see as a seam blob and a thin first millimetre.
      var pStart = pressure;
      var tau = Math.max(0.012, machine.meltTauS - machine.pressureAdvanceS);
      pressure += (1.0 - pressure) * (1.0 - Math.exp(-Math.max(0.0005, dur) / tau));
      var pEnd = pressure;
      var fStart = phys ? clamp(1.0 + (pStart - 1.0) * 0.35, 0.80, 1.18) : 1.0;
      var fEnd = phys ? clamp(1.0 + (pEnd - 1.0) * 0.35, 0.80, 1.18) : 1.0;
      var cap = phys ? volumetricCap(wNom * hNom, v, machine) : 1.0;
      var roleFlow = ROLE_FLOW[m.role] !== undefined ? ROLE_FLOW[m.role] : 1.0;
      var areaFactor = 0.5 * (fStart + fEnd) * cap * roleFlow;
      var sq = squishOn ? squishFactor(v, m.role) : 1.0;

      // The nozzle gap fixes the bead height at the commanded layer height;
      // squish only spreads the bead sideways. Under-extrusion is the only
      // thing that makes the bead shorter (and therefore leaves a visible
      // inter-layer gap, which is physically what happens).
      var w = clamp(wNom * Math.sqrt(Math.max(0.05, areaFactor)) * sq, wNom * 0.30, maxWidth);
      var h = clamp(hNom * areaFactor, hNom * 0.35, hNom * 1.70);

      hw[i] = w * 0.5;
      hh[i] = h;
    }

    // ------------------------------------------- run distances (seam blobs)
    var acc = 0;
    for (var a = 0; a < n; a++) {
      if (!isExt[a]) continue;
      if (!contig[a]) acc = 0;
      runDist[a] = acc;
      acc += len[a];
    }
    acc = 0;
    for (var b = n - 1; b >= 0; b--) {
      if (!isExt[b]) continue;
      if (b === n - 1 || !contig[b + 1]) acc = 0;
      runRemain[b] = acc;
      acc += len[b];
    }

    // ------------------------------------------------------- pass 2: junctions
    var jNx = s.jNx, jNy = s.jNy, jWl = s.jWl, jWr = s.jWr;
    var jH = s.jH, jB = s.jB, jS = s.jS, jOk = s.jOk;
    var sSince = 0;
    var amp0 = 0;
    var f0 = Math.max(8.0, machine.shaperFreqMeanHz);

    for (var j = 0; j <= n; j++) {
      jOk[j] = 0;
      var prev = j - 1;
      var next = j;
      var prevOk = prev >= 0 && isExt[prev] && vis[prev];
      var nextOk = next < n && isExt[next] && vis[next];
      if (!prevOk && !nextOk) continue;
      var hasPrev = prevOk;
      var hasNext = nextOk;
      // Only miter when the two segments actually share the junction point.
      var linked = prevOk && nextOk && contig[next] === 1;

      var nx, ny, miter = 1.0, turn = 0.0, hJ, wBase;

      // Junction frame: iNrm carries the LEFT normal (-dirY, dirX), never the
      // tangent. The vertex shader offsets width along this vector, so
      // writing the tangent here collapses every bead into a vertical
      // ribbon (height x length, no width). Miter from the two normals.
      if (linked) {
        var nxP = -dirY[prev], nyP = dirX[prev];
        var nxN = -dirY[next], nyN = dirX[next];
        var bx = nxP + nxN;
        var by = nyP + nyN;
        var bl = Math.sqrt(bx * bx + by * by);
        if (bl > 1e-6) {
          nx = bx / bl; ny = by / bl;
          miter = 1.0 / Math.max(0.55, (nx * nxN + ny * nyN));
        } else {
          nx = nxN; ny = nyN;
        }
        turn = dirX[prev] * dirY[next] - dirY[prev] * dirX[next];
        wBase = 0.5 * (hw[prev] + hw[next]);
        hJ = 0.5 * (hh[prev] + hh[next]);
      } else if (hasNext) {
        nx = -dirY[next]; ny = dirX[next];
        wBase = hw[next];
        hJ = hh[next];
      } else {
        nx = -dirY[prev]; ny = dirX[prev];
        wBase = hw[prev];
        hJ = hh[prev];
      }

      var wl = wBase * miter;
      var wr = wl;

      var vJ = hasNext ? speed[next] : speed[prev];
      if (phys) {
        var at = Math.min(1.0, Math.abs(turn));
        if (linked && at > 1e-4) {
          if (turn > 0) {
            wl *= 1.0 + 0.12 * at;   // inside of a left turn: material bunches
            wr *= 1.0 - 0.15 * at;   // outside stretches thinner
          } else {
            wl *= 1.0 - 0.15 * at;
            wr *= 1.0 + 0.12 * at;
          }
        }
        var dStart = hasNext ? runDist[next] : 0;
        var dEnd = hasPrev ? runRemain[prev] : 0;
        var b = 1.0;
        if (linked) {
          b += 0.22 * at * clamp(1.0 - vJ / 140.0, 0, 1);
        }
        b += 0.10 * Math.exp(-dStart / 0.60);
        b += 0.07 * Math.exp(-dEnd / 0.40);
        jB[j] = clamp(b, 0.70, 1.45);
      } else {
        jB[j] = 1.0;
      }

      // Input-shaper ghosting: a decaying lateral oscillation after corners.
      var sm = 0;
      if (ringOn) {
        if (linked && Math.abs(turn) > 0.10) {
          sSince = 0;
          amp0 = ringingAmplitude(turn, vJ, machine);
        } else if (hasPrev) {
          sSince += len[prev];
        } else {
          sSince = 0;
          amp0 = 0;
        }
        if (amp0 > 1e-6) {
          var lambda = clamp(vJ / f0, 0.30, 3.0);
          sm = amp0 * Math.exp(-sSince / (lambda * 2.5)) * Math.sin(2.0 * Math.PI * sSince / lambda);
        }
      }

      jNx[j] = nx;
      jNy[j] = ny;
      jWl[j] = wl;
      jWr[j] = wr;
      jH[j] = hJ;
      jS[j] = sm;
      jOk[j] = 1;
    }

    // ---------------------------------------------------------- pass 3: output
    var p0 = out.p0, p1 = out.p1, nrm = out.nrm, wid = out.wid;
    var hgt = out.hgt, bulge = out.bulge, smear = out.smear;
    var instOf = out.instOf;
    var offsets = out.offsets;
    var moveOf = out.moveOf;
    var count = 0;

    for (var k = 0; k < n; k++) {
      instOf[k] = -1;
      if (!isExt[k] || !vis[k] || len[k] < 1e-6 || !jOk[k] || !jOk[k + 1]) {
        offsets[k] = count;
        continue;
      }

      var mv = moves[k];
      var sx = 0, sy = 0;
      if (mv.ffFlags && (mv.ffFlags & 0x08)) {
        // Brick-stacked perimeters alternate their radial key offset per layer.
        var stagger = ((opts.layerIdx || 0) % 2 === 0) ? 0.035 : -0.035;
        sx = stagger * -dirY[k];
        sy = stagger * dirX[k];
      }

      var c3 = count * 3;
      var c4 = count * 4;
      var c2 = count * 2;

      p0[c3] = mv.x1 + sx; p0[c3 + 1] = mv.y1 + sy; p0[c3 + 2] = mv.z1;
      p1[c3] = mv.x2 + sx; p1[c3 + 1] = mv.y2 + sy; p1[c3 + 2] = mv.z2;

      nrm[c4] = jNx[k]; nrm[c4 + 1] = jNy[k]; nrm[c4 + 2] = jNx[k + 1]; nrm[c4 + 3] = jNy[k + 1];
      wid[c4] = jWl[k]; wid[c4 + 1] = jWr[k]; wid[c4 + 2] = jWl[k + 1]; wid[c4 + 3] = jWr[k + 1];
      hgt[c2] = jH[k]; hgt[c2 + 1] = jH[k + 1];
      bulge[c2] = jB[k]; bulge[c2 + 1] = jB[k + 1];
      smear[c2] = jS[k]; smear[c2 + 1] = jS[k + 1];

      moveOf[count] = k;
      instOf[k] = count;
      count++;
      offsets[k] = count;
    }

    return { count: count, instOf: instOf, offsets: offsets, moveOf: moveOf, ooze: ooze };
  }

  return {
    MACHINE_AD5M: MACHINE_AD5M,
    ROLE_FLOW: ROLE_FLOW,
    resolveMachine: resolveMachine,
    squishFactor: squishFactor,
    volumetricCap: volumetricCap,
    travelOoze: travelOoze,
    ringingAmplitude: ringingAmplitude,
    computeLayer: computeLayer
  };
}));
