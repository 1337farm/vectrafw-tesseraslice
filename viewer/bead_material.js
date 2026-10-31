/**
 * GPU-instanced extrusion bead renderer.
 *
 * Every visible extrusion chord becomes ONE instance of a 7-point rounded
 * profile swept between two rings. The vertex shader performs the sweep,
 * per-side width, height, bulge and lateral smear, and builds an analytic
 * surface normal. The CPU therefore never writes per-vertex geometry: it only
 * writes ~20 floats per segment into instanced attributes, which is what keeps
 * the full 200+ layer preview small and fast.
 *
 * Lighting is delegated to THREE.MeshStandardMaterial (via onBeforeCompile) so
 * the beads shade identically to the rest of the scene and keep tone mapping,
 * shadows and the PBR pipeline for free. The material is built once and shared
 * by every layer.
 */
(function (root, factory) {
  'use strict';
  if (typeof module === 'object' && module.exports) {
    module.exports = factory();
  } else {
    root.BeadMaterial = factory();
  }
}(typeof globalThis !== 'undefined' ? globalThis : this, function () {
  'use strict';

  // Cross-section of a squashed FDM bead: vertical wall at the base, rounded
  // shoulder, broad crown. u is lateral (-1..+1 of the half-width), v is the
  // height (0 = layer bottom, 1 = nozzle plane).
  var PROFILE = [
    [-1.00, 0.00],
    [-1.00, 0.52],
    [-0.62, 0.92],
    [0.00, 1.00],
    [0.62, 0.92],
    [1.00, 0.52],
    [1.00, 0.00]
  ];

  var PROFILE_POINTS = PROFILE.length;
  var VERTEX_COUNT = PROFILE_POINTS * 2;
  var TRIANGLES = (PROFILE_POINTS - 1) * 2;
  var INDEX_COUNT = TRIANGLES * 3;

  var INSTANCE_ATTRS = [
    ['iP0', 3],
    ['iP1', 3],
    ['iNrm', 4],
    ['iWid', 4],
    ['iHgt', 2],
    ['iBulge', 2],
    ['iSmear', 2]
  ];

  /** Per-profile smooth normal in (lateral, up) space. */
  function profileNormals() {
    var segN = [];
    for (var i = 0; i < PROFILE_POINTS - 1; i++) {
      var du = PROFILE[i + 1][0] - PROFILE[i][0];
      var dv = PROFILE[i + 1][1] - PROFILE[i][1];
      var l = Math.sqrt(du * du + dv * dv) || 1;
      segN.push([-dv / l, du / l]);
    }
    var out = [];
    for (var k = 0; k < PROFILE_POINTS; k++) {
      var a = segN[Math.max(0, k - 1)];
      var b = segN[Math.min(segN.length - 1, k)];
      var nx = a[0] + b[0];
      var ny = a[1] + b[1];
      var nl = Math.sqrt(nx * nx + ny * ny) || 1;
      out.push([nx / nl, ny / nl]);
    }
    return out;
  }

  var NORMALS = profileNormals();

  function createTemplate(THREE) {
    var pos = new Float32Array(VERTEX_COUNT * 3);
    var pn = new Float32Array(VERTEX_COUNT * 2);
    for (var st = 0; st < 2; st++) {
      for (var k = 0; k < PROFILE_POINTS; k++) {
        var vi = st * PROFILE_POINTS + k;
        pos[vi * 3] = PROFILE[k][0];
        pos[vi * 3 + 1] = st;               // station: 0 = start ring, 1 = end ring
        pos[vi * 3 + 2] = PROFILE[k][1];
        pn[vi * 2] = NORMALS[k][0];
        pn[vi * 2 + 1] = NORMALS[k][1];
      }
    }

    var idx = PROFILE_POINTS > 65535 ? new Uint32Array(INDEX_COUNT) : new Uint16Array(INDEX_COUNT);
    var w = 0;
    for (var k2 = 0; k2 < PROFILE_POINTS - 1; k2++) {
      var a = k2;
      var b = k2 + 1;
      var c = PROFILE_POINTS + k2 + 1;
      var d = PROFILE_POINTS + k2;
      idx[w++] = a; idx[w++] = b; idx[w++] = c;
      idx[w++] = a; idx[w++] = c; idx[w++] = d;
    }

    return { position: pos, pn: pn, index: idx };
  }

  /**
   * Build an InstancedBufferGeometry with capacity instances.
   * The position attribute stores the profile template (u, station, v).
   */
  function createGeometry(THREE, capacity) {
    var cap = Math.max(1, capacity | 0);
    var tpl = createTemplate(THREE);

    var geom = new THREE.InstancedBufferGeometry();
    geom.setAttribute('position', new THREE.BufferAttribute(tpl.position, 3));
    geom.setAttribute('pn', new THREE.BufferAttribute(tpl.pn, 2));
    geom.setIndex(new THREE.BufferAttribute(tpl.index, 1));

    for (var i = 0; i < INSTANCE_ATTRS.length; i++) {
      var name = INSTANCE_ATTRS[i][0];
      var size = INSTANCE_ATTRS[i][1];
      var attr = new THREE.InstancedBufferAttribute(new Float32Array(cap * size), size);
      if (attr.setUsage) attr.setUsage(THREE.DynamicDrawUsage);
      attr.setUsage = attr.setUsage || function () { return this; };
      geom.setAttribute(name, attr);
    }

    var col = new THREE.InstancedBufferAttribute(new Uint8Array(cap * 3), 3, true);
    if (col.setUsage) col.setUsage(THREE.DynamicDrawUsage);
    col.setUsage = col.setUsage || function () { return this; };
    geom.setAttribute('color', col);

    geom.instanceCount = 0;
    geom.userData = { capacity: cap };
    return geom;
  }

  /**
   * MeshStandardMaterial with the bead sweep injected into the vertex shader.
   * A single material is shared by every layer (and by the live nozzle bead).
   */
  function createMaterial(THREE) {
    var mat = new THREE.MeshStandardMaterial({
      vertexColors: true,
      roughness: 0.32,
      metalness: 0.05,
      side: THREE.DoubleSide,
      dithering: true
    });

    mat.onBeforeCompile = function (shader) {
      shader.vertexShader = shader.vertexShader.replace(
        '#include <common>',
        [
          '#include <common>',
          'attribute vec3 iP0;',
          'attribute vec3 iP1;',
          'attribute vec4 iNrm;',
          'attribute vec4 iWid;',
          'attribute vec2 iHgt;',
          'attribute vec2 iBulge;',
          'attribute vec2 iSmear;',
          'attribute vec2 pn;'
        ].join('\n')
      );

      shader.vertexShader = shader.vertexShader.replace(
        '#include <beginnormal_vertex>',
        [
          'float _bt = position.y;',
          'float _bu = position.x;',
          'float _bv = position.z;',
          'vec2 _bn = normalize(mix(iNrm.xy, iNrm.zw, _bt) + vec2(1e-6));',
          'float _bw = _bu < 0.0 ? mix(iWid.x, iWid.z, _bt) : mix(iWid.y, iWid.w, _bt);',
          'float _bh = max(1e-4, mix(iHgt.x, iHgt.y, _bt));',
          'float _bb = mix(iBulge.x, iBulge.y, _bt);',
          'vec2 _bpn = normalize(vec2(pn.x / max(1e-4, _bw), pn.y / _bh) + vec2(1e-6));',
          'vec3 objectNormal = normalize(vec3(_bn.x * _bpn.x, _bn.y * _bpn.x, _bpn.y));'
        ].join('\n')
      );

      shader.vertexShader = shader.vertexShader.replace(
        '#include <begin_vertex>',
        [
          'vec3 _bp = mix(iP0, iP1, _bt);',
          'float _bs = mix(iSmear.x, iSmear.y, _bt);',
          'float _bz = (_bv - 0.5) * _bh * _bb - 0.5 * _bh;',
          'vec3 transformed = _bp',
          '  + vec3(_bn.x, _bn.y, 0.0) * (_bu * _bw * _bb + _bs)',
          '  + vec3(0.0, 0.0, _bz);'
        ].join('\n')
      );
    };
    mat.customProgramCacheKey = function () { return 'vectra-bead-v1'; };
    return mat;
  }

  function copyInstance(dstGeom, dstIdx, srcGeom, srcIdx) {
    for (var i = 0; i < INSTANCE_ATTRS.length; i++) {
      var name = INSTANCE_ATTRS[i][0];
      var size = INSTANCE_ATTRS[i][1];
      copyAttr(dstGeom, srcGeom, name, size, dstIdx, srcIdx);
    }
    copyAttr(dstGeom, srcGeom, 'color', 3, dstIdx, srcIdx);
  }

  function copyAttr(dstGeom, srcGeom, name, size, dstIdx, srcIdx) {
    var da = dstGeom.attributes[name];
    var sa = srcGeom.attributes[name];
    if (!da || !sa) return;
    var d = da.array;
    var s = sa.array;
    var so = srcIdx * size;
    var dof = dstIdx * size;
    for (var k = 0; k < size; k++) d[dof + k] = s[so + k];
    da.needsUpdate = true;
  }

  function setInstanceEndpoint(geom, idx, x, y, z) {
    var attr = geom.attributes.iP1;
    var a = attr.array;
    a[idx * 3] = x;
    a[idx * 3 + 1] = y;
    a[idx * 3 + 2] = z;
    attr.needsUpdate = true;
    // Upload only the 12 bytes that changed instead of the whole layer buffer.
    if (attr.updateRange) {
      attr.updateRange.offset = idx * 3;
      attr.updateRange.count = 3;
    }
  }

  function setInstanceColor(geom, idx, r, g, b) {
    var a = geom.attributes.color.array;
    a[idx * 3] = r;
    a[idx * 3 + 1] = g;
    a[idx * 3 + 2] = b;
    geom.attributes.color.needsUpdate = true;
  }

  return {
    PROFILE: PROFILE,
    PROFILE_POINTS: PROFILE_POINTS,
    VERTEX_COUNT: VERTEX_COUNT,
    TRIANGLES: TRIANGLES,
    INDEX_COUNT: INDEX_COUNT,
    INSTANCE_FLOATS: 20,
    BYTES_PER_INSTANCE: 20 * 4 + 3,
    createGeometry: createGeometry,
    createMaterial: createMaterial,
    copyInstance: copyInstance,
    setInstanceEndpoint: setInstanceEndpoint,
    setInstanceColor: setInstanceColor
  };
}));
