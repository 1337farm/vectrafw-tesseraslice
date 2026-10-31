# Viewer rendering & streaming audit

Scope: the WebGL preview in `viewer/index.html` (Three.js r128), its bead
physics/shader modules, and the HTTP streaming path in `viewer/server.py`.

--------------------------------------------------------------------------------
## 1. Why it looked segmented

1. **Every extrusion chord was drawn as an independent 3-quad box** (flat top,
   vertical walls, face normals). On a curve, adjacent boxes have different
   orientations, so the silhouette is a chain of notched rectangles and the
   lighting changes abruptly at every chord. That is the "many segments" look,
   even when the underlying path is smooth.
2. Curves were originally decoded as one straight chord per spline packet
   (`0.885 mm` worst deviation). Adaptive quintic tessellation fixed the path
   (`0.048 mm` residual) but left the box-per-chord rendering.
3. **The browser was being served a stale `benchy.vir.gz`.** The file on disk
   decompressed to 28,060,480 bytes while the current `benchy.vir` is
   11,349,676 bytes — a completely different, older slice. The Node harness
   reads the `.vir` directly, which is why measurements and visuals disagreed.
   The server now rebuilds the gzip whenever the source is newer.

--------------------------------------------------------------------------------
## 2. New bead renderer (GPU instancing + shader)

| Piece | Implementation |
| --- | --- |
| `viewer/bead_material.js` | One 7-point rounded cross-section (`-1,0 → -1,.52 → -.62,.92 → 0,1 → …`) swept between two ring stations. A 14-vertex / 12-triangle template is instanced once per visible chord. |
| Vertex shader | Injected into `MeshStandardMaterial` via `onBeforeCompile`: it mixes the two ring centres, applies per-side half-width, height, radial bulge and lateral smear, and builds an analytic normal from the profile normal corrected for anisotropic scaling. Lighting, tone mapping and the PBR pipeline stay in Three.js. |
| Instance attributes | `iP0`, `iP1` (vec3), `iNrm` (vec4 = two ring normals), `iWid` (vec4 = left/right half-width at each ring), `iHgt` (vec2), `iBulge` (vec2), `iSmear` (vec2), `color` (Uint8×3 normalized) = **83 bytes/segment** (plus the shared 14-vertex template). |
| Watertight joints | Junctions are computed once and shared by both adjacent instances: bisector normal, miter-scaled half-widths, averaged height and identical bulge/smear. No gaps or double-shaded seams at joins. |
| Progressive playback | The static instance buffer is the only source of truth. The in-flight move extends its instance's `iP1` to the nozzle position (one 12-byte `updateRange` upload) and restores it afterwards. No second mesh, no per-frame vertex rebuild. |
| Progressive layer range | `setExtrusionProgress()` writes `geometry.instanceCount` for bead meshes and `setDrawRange()` for line meshes, so all existing layer/scrub logic is unchanged. |
| Travel / ooze / stringing | Travel is still one line batch per layer, but its colour and sag come from the ooze model: bright and sagging when hot and un-retracted, dull steel when clean. |

CPU cost is O(segments) scalar arithmetic. Nothing per-vertex is written in JS,
and there are no per-segment objects, closures or `THREE.Color` allocations in
the build loop.

--------------------------------------------------------------------------------
## 3. Physics model (`viewer/bead_physics.js`)

All parameters come from the machine profile (defaults mirror
`crates/vectra-core/tests/fixtures/ad5m_klipper_base.cfg` and the shaper table):
0.40 mm nozzle, 1.75 mm filament, 15 mm³/s flow ceiling, 20 000 mm/s² accel,
0.035 s pressure advance, 0.8 mm retract, MZV 45/42 Hz, ζ = 0.05.

- **Flow / under-extrusion** — commanded area × speed is capped by the hotend's
  volumetric limit; the deficit shrinks the bead instead of stretching it.
- **Squish** — area-preserving widening/flattening as a function of speed, so
  slow perimeters read wider and flatter, fast infill thinner.
- **Melt-pressure lag** — first-order lag (`meltTau − pressureAdvance`), seeded
  low at each layer and reset by retracted travels. Produces the seam bump and
  the slightly thin first millimetre.
- **Seam blobs** — run-start/run-end pressure bumps decaying over 0.8/0.5 mm.
- **Corner blob + scrub** — at a junction the inside of the turn gains width and
  the outside stretches thinner; a pressure bump scales with turn angle and how
  far below the corner speed limit the move is.
- **Input-shaper ringing** — a decaying lateral oscillation after corners with
  wavelength `v / f₀` and amplitude from `0.45·a / (2πf)²`, clamped to 0.05 mm.
  This is the visible "wave" on walls after direction changes.
- **Ooze / stringing** — travel tint and catenary sag from nozzle temperature,
  travel distance and whether the move is long enough to have been retracted.

--------------------------------------------------------------------------------
## 4. Measured results (`benchy.vir`, 211 layers, 111,458 tessellated moves)

Reproduce: `node viewer/tests/mesh_bench.js`,
`node viewer/tests/bead_physics_test.js`,
`node viewer/tests/tessellation_bench.js`.

| Metric | Box-per-chord (previous) | Instanced rounded beads |
| --- | --- | --- |
| Bead instances | — | 100,361 |
| Triangles | 611,000 | 1,204,332 (12/instance) |
| Extrusion GPU buffers | 31.5 MB | **8.9 MB** (−72 %) |
| Bytes per bead | 18 B × 18 verts = 324 B | **83 B** + shared template |
| Draw-call objects (full model) | 840 | 840 |
| Full-model build | ~2.58 s | 2.55 s |
| Median layer build | 6.5–6.9 ms | 6.4 ms |
| Worst first-layer build (JIT) | — | 89 ms |
| Profile | flat top, 3 quads | 7-point rounded crown, smooth normals |
| Path deviation | 0.048 mm | 0.048 mm |

The GPU triangle count rises because the bead now has a rounded, continuously
shaded crown. Vertex data is no longer duplicated per triangle: each segment is
14 template vertices plus 83 bytes of instance data, which is why memory falls
by 72 %.

--------------------------------------------------------------------------------
## 5. Streaming audit (`server.py` + `streamVirContainerFromUrl`)

| Finding | Evidence | Fix |
| --- | --- | --- |
| **Stale gzip served to browsers** | `benchy.vir.gz` decompressed to 28,060,480 B; current `.vir` is 11,349,676 B. Bytes differ (SHA-256 prefixes `2fef4990…` vs `44be52c4…`). | `ensure_gzip()` rebuilds the `.gz` atomically at gzip level 6 whenever it is missing or older than the source. |
| Oversized gzip | Existing `.gz` was 9,042,757 B (80 % of raw) and stale. | Fresh gzip-6 is **4,528,210 B (39.9 % of raw)**, a **50 % transfer reduction** vs the old asset. gzip-9 gets 4,442,892 B but takes 5.5 s; level 6 takes 0.8 s. |
| No revalidation | `Cache-Control: no-store` forced every refresh to re-download the ~4.5 MB stream. | `Cache-Control: no-cache` + `ETag` + `If-None-Match`; verified `304 Not Modified` with curl. |
| No Vary | Proxies could mix gzip and identity responses. | `Vary: Accept-Encoding` on compressed responses. |
| No throughput visibility | The pill only showed connected MB. | Pill now reports decoded MB and MB/s; completion log reports `encodedBodySize` vs `decodedBodySize` from Resource Timing. |
| Reader could overflow the fixed buffer | `fullBuffer.set(value, receivedBytes)` throws if the server ever sends more bytes than the header advertises. | Guarded copy clamps to the remaining capacity. |
| Double copy of the header | Chunks were copied into `tempBuf` then into `fullBuffer`. | Only the 24-byte header + layer table take this path; data chunks are copied once, directly into the final buffer. |

Wire sizes for `benchy.vir` (211 layers, 85,931 packets):

```
raw                        11,349,676 B   100.0 %
old .gz (stale, wrong file)  9,042,757 B    79.7 %   ← removed
new gzip-6                   4,528,210 B    39.9 %   ← served
gzip-9                       4,442,892 B    39.1 %   (not used: 5.5 s CPU)
```

The `.vir` packet record is 132 B for a 108 B payload (24 B padding). Stripping
that padding would save another 18 % on the wire but is a container-format change
(header/footer CRC, every reader), so it was not attempted here.

--------------------------------------------------------------------------------
## 6. Remaining known limits

- Layer architecture is still one group with up to 4 draw calls per layer.
  Merging layers would require per-layer draw ranges in a single instanced
  buffer and would complicate the "show layers ≤ N" logic.
- 1.2 M triangles is the cost of the rounded crown. The scene only renders on
  demand (`needsRender`), so idle cost is zero; a profile-detail LOD for distant
  cameras would be the next lever.
- Ooze uses the temperature/retraction model, not real G-code retraction events
  (the packet stream does not carry them).
- 100 k move objects are still retained per model for scrubbing/seams. Moving
  those to typed arrays is the main remaining JS-heap reduction.
- Browser visual confirmation was not possible on this host (no Chrome). The
  Node harness boots the real viewer script, builds all 211 layers, and the
  physics module is unit tested; the shader injection was validated against the
  actual Three.js r128 chunk text (`beginnormal_vertex` → `begin_vertex` order).
