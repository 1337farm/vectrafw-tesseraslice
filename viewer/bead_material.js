/**
 * GPU-instanced extrusion bead renderer.
 *
 * Every visible extrusion chord becomes ONE instance of a profile swept between
 * two rings. The vertex shader performs the sweep, per-side width, height,
 * bulge and lateral smear, and builds an analytic surface normal. The CPU
 * therefore never writes per-vertex geometry: it only writes ~20 floats per
 * segment into instanced attributes, which is what keeps the full 200+ layer
 * preview small and fast.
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

  // ---------------------------------------------------------------------------
  // Anatomically Correct FDM Bead Profiles
  // ---------------------------------------------------------------------------
  // Each profile is an array of [u, v] points where u is lateral (-1..+1 of
  // half-width) and v is height (0 = layer bottom, 1 = nozzle plane).
  // Profiles are defined in (u, v) space where u is lateral (-1..1 of half-width)
  // and v is vertical (0 = layer bottom, 1 = nozzle plane).
  //
  // Real FDM beads have specific anatomical features:
  // - Flat bottom (contact with previous layer)
  // - Vertical walls with slight draft angle
  // - Rounded shoulders with specific radius
  // - Flat top (nozzle flattening)
  // - Rounded side corners with specific radius
  //
  // Different geometries (walls, infill, bridges, overhangs) have different
  // profiles due to different cooling, squish, and support conditions.

  /**
   * Standard FDM Wall Profile (outer/inner walls)
   * Anatomically accurate FDM wall cross-section:
   * - Flat bottom (contact with previous layer)
   * - Near-vertical walls with slight draft (0.5°)
   * - Rounded shoulder (radius ~0.15 * half-width)
   * - Flat top (nozzle flattening)
   * - Rounded side corners (radius ~0.05 * half-width)
   */
  var PROFILE_WALL = [
    [-1.000, 0.000],  // Left bottom corner
    [-1.000, 0.080],  // Left wall bottom
    [-1.000, 0.650],  // Left wall mid
    [-0.800, 0.920],  // Left shoulder start
    [-0.400, 0.980],  // Left shoulder curve
    [ 0.000, 1.000],  // Top center (nozzle plane)
    [ 0.400, 0.980],  // Right shoulder curve
    [ 0.800, 0.920],  // Right shoulder start
    [ 1.000, 0.650],  // Right wall mid
    [ 1.000, 0.080],  // Right wall bottom
    [ 1.000, 0.000]   // Right bottom corner
  ];

  /**
   * Infill Profile - Flatter, wider, less tall
   * Infill has less squish, cools faster, less vertical pressure
   */
  var PROFILE_INFILL = [
    [-1.000, 0.000],
    [-1.000, 0.050],
    [-1.000, 0.500],
    [-0.700, 0.850],
    [-0.300, 0.950],
    [ 0.000, 1.000],
    [ 0.300, 0.950],
    [ 0.700, 0.850],
    [ 1.000, 0.500],
    [ 1.000, 0.050],
    [ 1.000, 0.000]
  ];

  /**
   * Bridge Profile - Flatter, slight sag, narrower
   * Bridges sag slightly, cool rapidly, less squish
   */
  var PROFILE_BRIDGE = [
    [-1.000, 0.000],
    [-1.000, 0.030],
    [-1.000, 0.400],
    [-0.600, 0.750],
    [-0.200, 0.900],
    [ 0.000, 0.950],
    [ 0.200, 0.900],
    [ 0.600, 0.750],
    [ 1.000, 0.400],
    [ 1.000, 0.030],
    [ 1.000, 0.000]
  ];

  /**
   * Overhang Profile - Slight droop, wider base
   * Overhangs droop slightly, have wider base for adhesion
   */
  var PROFILE_OVERHANG = [
    [-1.000, 0.000],
    [-1.000, 0.040],
    [-1.000, 0.550],
    [-0.750, 0.800],
    [-0.350, 0.930],
    [ 0.000, 0.980],
    [ 0.350, 0.930],
    [ 0.750, 0.800],
    [ 1.000, 0.550],
    [ 1.000, 0.040],
    [ 1.000, 0.000]
  ];

  /**
   * Support Profile - Very flat, wide base
   * Supports are flat, wide, and low for easy removal
   */
  var PROFILE_SUPPORT = [
    [-1.000, 0.000],
    [-1.000, 0.020],
    [-1.000, 0.300],
    [-0.500, 0.600],
    [ 0.000, 0.700],
    [ 0.500, 0.600],
    [ 1.000, 0.300],
    [ 1.000, 0.020],
    [ 1.000, 0.000]
  ];

  /**
   * Top Surface / Ironing Profile - Extremely flat
   * Ironing passes are extremely flat and wide
   */
  var PROFILE_IRONING = [
    [-1.000, 0.000],
    [-1.000, 0.010],
    [-1.000, 0.200],
    [-0.300, 0.400],
    [ 0.000, 0.500],
    [ 0.300, 0.400],
    [ 1.000, 0.200],
    [ 1.000, 0.010],
    [ 1.000, 0.000]
  ];

  /**
   * Support Interface Profile - Special interface layer between support and model
   * Slightly textured for easier removal
   */
  var PROFILE_SUPPORT_INTERFACE = [
    [-1.000, 0.000],
    [-1.000, 0.015],
    [-1.000, 0.250],
    [-0.550, 0.550],
    [ 0.000, 0.650],
    [ 0.550, 0.550],
    [ 1.000, 0.250],
    [ 1.000, 0.015],
    [ 1.000, 0.000]
  ];

  // Profile index constants
  var PROFILE_INDEX = {
    WALL: 0,
    INFILL: 1,
    BRIDGE: 2,
    OVERHANG: 3,
    SUPPORT: 4,
    IRONING: 5,
    SUPPORT_INTERFACE: 6
  };

  var PROFILE_COUNT = 7;

  // Profile definitions mapped by index
  var PROFILE_DEFS = [
    PROFILE_WALL,
    PROFILE_INFILL,
    PROFILE_BRIDGE,
    PROFILE_OVERHANG,
    PROFILE_SUPPORT,
    PROFILE_IRONING,
    PROFILE_SUPPORT_INTERFACE
  ];

  // Profile definitions mapped by index
  var PROFILE_DEFS_ARRAY = [
    PROFILE_WALL,
    PROFILE_INFILL,
    PROFILE_BRIDGE,
    PROFILE_OVERHANG,
    PROFILE_SUPPORT,
    PROFILE_IRONING,
    PROFILE_SUPPORT_INTERFACE
  ];

  var PROFILE_KEYS = ['WALL', 'INFILL', 'BRIDGE', 'OVERHANG', 'SUPPORT', 'IRONING', 'SUPPORT_INTERFACE'];

  // Profile index constants
  var PROFILE_INDEX = {
    WALL: 0,
    INFILL: 1,
    BRIDGE: 2,
    OVERHANG: 3,
    SUPPORT: 4,
    IRONING: 5,
    SUPPORT_INTERFACE: 6
  };

  var PROFILE_COUNT = 7;

  // Profile definitions mapped by index
  var PROFILE_DEFS_ARRAY = [
    PROFILE_WALL,
    PROFILE_INFILL,
    PROFILE_BRIDGE,
    PROFILE_OVERHANG,
    PROFILE_SUPPORT,
    PROFILE_IRONING,
    PROFILE_SUPPORT_INTERFACE
  ];

  var PROFILE_KEYS = ['WALL', 'INFILL', 'BRIDGE', 'OVERHANG', 'SUPPORT', 'IRONING', 'SUPPORT_INTERFACE'];

  // Pre-computed profile data for all profile types
  var PROFILE_DATA = {};
  var PROFILE_DATA = {};

  function initProfileData() {
    for (var i = 0; i < PROFILE_COUNT; i++) {
      var profile = PROFILE_DEFS[i];
      var n = profile.length;
      var vertexCount = n * 2;
      var triangles = (n - 1) * 2;
      var indexCount = triangles * 3;

      var pos = new Float32Array(vertexCount * 3);
      var pn = new Float32Array(vertexCount * 2);
      var idx = n > 65535 ? new Uint32Array(indexCount) : new Uint16Array(indexCount);

      // Compute normals for this profile
      var segN = [];
      for (var i = 0; i < n - 1; i++) {
        var du = profile[i + 1][0] - profile[i][0];
        var dv = profile[i + 1][1] - profile[i][1];
        var l = Math.sqrt(du * du + dv * dv) || 1;
        segN.push([-dv / l, du / l]);
      }
      var normals = [];
      for (var k = 0; k < n; k++) {
        var a = segN[Math.max(0, k - 1)];
        var b = segN[Math.min(segN.length - 1, k)];
        var nx = a[0] + b[0];
        var ny = a[1] + b[1];
        var nl = Math.sqrt(nx * nx + ny * ny) || 1;
        normals.push([nx / nl, ny / nl]);
      }

      var pos = new Float32Array(vertexCount * 3);
      var pn = new Float32Array(vertexCount * 2);
      var idx = n > 65535 ? new Uint32Array(indexCount) : new Uint16Array(indexCount);

      for (var st = 0; st < 2; st++) {
        for (var k = 0; k < n; k++) {
          var vi = st * n + k;
          pos[vi * 3] = points[k][0];
          pos[vi * 3 + 1] = st;
          pos[vi * 3 + 2] = points[k][1];
          pn[vi * 2] = normals[k][0];
          pn[vi * 2 + 1] = normals[k][1];
        }
      }

      var w = 0;
      for (var k2 = 0; k2 < n - 1; k2++) {
        var a = k2;
        var b = k2 + 1;
        var c = n + k2 + 1;
        var d = n + k2;
        idx[w++] = a; idx[w++] = b; idx[w++] = c;
        idx[w++] = a; idx[w++] = c; idx[w++] = d;
      }

      PROFILE_DATA[i] = {
        position: pos,
        pn: pn,
        index: idx,
        points: n,
        vertexCount: vertexCount,
        indexCount: indexCount,
        triangleCount: triangles
      };
    }
  }

  // Backward compatibility - legacy PROFILE maps to PROFILE_WALL
  var PROFILE = PROFILE_WALL;

  var PROFILE_DATA = {};
  initProfileData();

  var PROFILE_POINTS = PROFILE_WALL.length;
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
    ['iSmear', 2],
    ['iProf', 1]  // Profile index for multi-profile support
  ];

  var PROFILE_COUNT = 7;
  var PROFILE_INDEX = {
    WALL: 0,
    INFILL: 1,
    BRIDGE: 2,
    OVERHANG: 3,
    SUPPORT: 4,
    IRONING: 5,
    SUPPORT_INTERFACE: 6
  };

  // Pre-computed profile data for all profile types
  var PROFILE_DATA = {};

  function initProfileData() {
    for (var i = 0; i < PROFILE_COUNT; i++) {
      var points = PROFILE_DEFS[i];
      var n = points.length;
      var vertexCount = n * 2;
      var triangles = (n - 1) * 2;
      var indexCount = triangles * 3;

      var pos = new Float32Array(vertexCount * 3);
      var pn = new Float32Array(vertexCount * 2);
      var idx = n > 65535 ? new Uint32Array(indexCount) : new Uint16Array(indexCount);

      // Compute normals for this profile
      var segN = [];
      for (var i = 0; i < n - 1; i++) {
        var du = points[i + 1][0] - points[i][0];
        var dv = points[i + 1][1] - points[i][1];
        var l = Math.sqrt(du * du + dv * dv) || 1;
        segN.push([-dv / l, du / l]);
      }
      var normals = [];
      for (var k = 0; k < n; k++) {
        var a = segN[Math.max(0, k - 1)];
        var b = segN[Math.min(segN.length - 1, k)];
        var nx = a[0] + b[0];
        var ny = a[1] + b[1];
        var nl = Math.sqrt(nx * nx + ny * ny) || 1;
        normals.push([nx / nl, ny / nl]);
      }

      var pos = new Float32Array(vertexCount * 3);
      var pn = new Float32Array(vertexCount * 2);
      var idx = n > 65535 ? new Uint32Array(indexCount) : new Uint16Array(indexCount);

      for (var st = 0; st < 2; st++) {
        for (var k = 0; k < n; k++) {
          var vi = st * n + k;
          pos[vi * 3] = points[k][0];
          pos[vi * 3 + 1] = st;
          pos[vi * 3 + 2] = points[k][1];
          pn[vi * 2] = normals[k][0];
          pn[vi * 2 + 1] = normals[k][1];
        }
      }

      var w = 0;
      for (var k2 = 0; k2 < n - 1; k2++) {
        var a = k2;
        var b = k2 + 1;
        var c = n + k2 + 1;
        var d = n + k2;
        idx[w++] = a; idx[w++] = b; idx[w++] = c;
        idx[w++] = a; idx[w++] = c; idx[w++] = d;
      }

      PROFILE_DATA[i] = {
        position: pos,
        pn: pn,
        index: idx,
        points: n,
        vertexCount: vertexCount,
        indexCount: indexCount,
        triangleCount: triangles
      };
    }
  }

  // Backward compatibility - legacy PROFILE maps to PROFILE_WALL
  var PROFILE = PROFILE_WALL;

  var PROFILE_DATA = {};
  initProfileData();

  var PROFILE_POINTS = PROFILE_WALL.length;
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
    ['iSmear', 2],
    ['iProf', 1]  // Profile index for multi-profile support
  ];

  /**
   * Build template geometry for a specific profile.
   */
  function createTemplate(THREE, profileIndex) {
    var data = PROFILE_DATA[profileIndex];
    var geom = new THREE.InstancedBufferGeometry();
    geom.setAttribute('position', new THREE.BufferAttribute(data.position, 3));
    geom.setAttribute('pn', new THREE.BufferAttribute(data.pn, 2));
    geom.setIndex(new THREE.BufferAttribute(data.index, 1));

    // Add profile index as a uniform (will be overridden by instance attribute)
    geom.setAttribute('profileIndex', new THREE.InstancedBufferAttribute(new Float32Array(1), 1));

    return geom;
  }

  /**
   * Build an InstancedBufferGeometry with capacity instances.
   * The position attribute stores the profile template (u, station, v).
   */
  function createGeometry(THREE, capacity) {
    var cap = Math.max(1, capacity | 0);

    // Create base geometry using the default wall profile (profile 0)
    var tpl = createTemplate(THREE, 0);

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
      // Build profile data as uniform arrays for shader
      var profileVertices = [];
      var profileNormals = [];
      var profileCounts = [];
      var profileOffsets = [];

      var offset = 0;
      for (var i = 0; i < PROFILE_COUNT; i++) {
        var points = PROFILE_DEFS[i];
        var n = points.length;
        profileCounts.push(n);
        profileOffsets.push(offset);
        for (var k = 0; k < n; k++) {
          profileVertices.push(points[k][0], points[k][1]);
        }
        // Compute normals for this profile
        var segN = [];
        for (var i2 = 0; i2 < points.length - 1; i2++) {
          var du = points[i2 + 1][0] - points[i2][0];
          var dv = points[i2 + 1][1] - points[i2][1];
          var hdenom = Math.sqrt(du * du + dv * dv) || 1;
          segN.push([-dv / hdenom, du / hdenom]);
        }
        for (var k = 0; k < n; k++) {
          var a = segN[Math.max(0, k - 1)];
          var b = segN[Math.min(segN.length - 1, k)];
          var nx = a[0] + b[0];
          var ny = a[1] + b[1];
          var nl = Math.sqrt(nx * nx + ny * ny) || 1;
          profileNormals.push(nx / nl, ny / nl);
        }
        offset += n;
      }

      // Upload profile data as uniforms
      shader.uniforms.profileVertices = { value: new Float32Array(profileVertices) };
      shader.uniforms.profileNormals = { value: new Float32Array(profileNormals) };
      shader.uniforms.profileCounts = { value: new Int32Array(profileCounts) };
      shader.uniforms.profileOffsets = { value: new Int32Array(profileOffsets) };
      shader.uniforms.profileCount = { value: 7 };

      // Add instance attribute for profile index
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
          'attribute vec2 pn;',
          'attribute float iProf;',  // Profile index
          'uniform vec2 profileVertices[' + (7 * 11) + '];',  // max 11 points per profile
          'uniform vec2 profileNormals[' + (7 * 11) + '];',
          'uniform int profileCounts[7];',
          'uniform int profileOffsets[7];',
          'uniform int profileCount;',
          'uniform sampler2D profileTexture;'  // Alternative: use texture for profile data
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
          'vec3 objectNormal = normalize(vec3(_bn.x * _bpn.x, _bn.y * _bpn.x, _bpn.y));',
          // Profile-aware normal computation
          'int _prof = int(iProf + 0.5);',
          'int _start = profileOffsets[_prof];',
          'int _count = profileCounts[_prof];',
          'vec2 _bn2 = normalize(vec2(',
          '  profileNormals[_start + int(float(_count - 1) * _bt)].x,',
          '  profileNormals[_start + int(float(_count - 1) * _bt)].y',
          ') + vec2(1e-6));',
          'vec3 objectNormal = normalize(vec3(_bn2.x * _bpn.x, _bn2.y * _bpn.x, _bpn.y));'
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
    mat.customProgramCacheKey = function () { return 'vectra-bead-v2'; };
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

  function setInstanceProfile(geom, idx, profileIndex) {
    var attr = geom.attributes.iProf;
    a[idx] = profileIndex;
    attr.needsUpdate = true;
    if (attr.updateRange) {
      attr.updateRange.offset = idx;
      attr.updateRange.count = 1;
    }
  }

  return {
    PROFILE: PROFILE,
    PROFILE_WALL: PROFILE_WALL,
    PROFILE_INFILL: PROFILE_INFILL,
    PROFILE_BRIDGE: PROFILE_BRIDGE,
    PROFILE_OVERHANG: PROFILE_OVERHANG,
    PROFILE_SUPPORT: PROFILE_SUPPORT,
    PROFILE_IRONING: PROFILE_IRONING,
    PROFILE_SUPPORT_INTERFACE: PROFILE_SUPPORT_INTERFACE,
    PROFILE_DEFS: PROFILE_DEFS,
    PROFILE_DEFS_ARRAY: PROFILE_DEFS_ARRAY,
    PROFILE_DATA: PROFILE_DATA,
    PROFILE_COUNT: PROFILE_COUNT,
    PROFILE_INDEX: PROFILE_INDEX,
    PROFILE_KEYS: PROFILE_KEYS,
    PROFILE_POINTS: PROFILE_POINTS,
    VERTEX_COUNT: VERTEX_COUNT,
    TRIANGLES: TRIANGLES,
    INDEX_COUNT: INDEX_COUNT,
    INSTANCE_FLOATS: 21,
    BYTES_PER_INSTANCE: 21 * 4 + 3,
    createGeometry: createGeometry,
    createMaterial: createMaterial,
    copyInstance: copyInstance,
    setInstanceEndpoint: setInstanceEndpoint,
    setInstanceColor: setInstanceColor,
    setInstanceProfile: setInstanceProfile
  };
}));