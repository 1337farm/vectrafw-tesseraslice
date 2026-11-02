# Rendering Triage — our viewer (primary + Prusa reference pane)

Date (UTC): 2026-11-01
Scope: reads only. No code modified, no slices run, no benchy. All line numbers
verified by read in this session.

## 1. What the error log actually shows

`viewer/viewer_errors.log` contains **only** `ResizeObserver loop completed with
undelivered notifications` client errors (bursts at 12:19–12:20 and 17:53, all
from `100.66.198.78`, plus `GET /api/errors` polls returning 200 with no
payload shown). No shader-compile errors, no WebGL context failures, no
`THREE` exceptions are logged. The ResizeObserver loop is benign (layout
thrash, already guarded per the 2026-11-01 addendum) — it does not explain bad
pixels. Implication: the 3D scene renders *without throwing*; it renders
*wrong*.

Log caveat: `bead_material.js` is served as `304 Not Modified` through the
11:20–11:56 sessions, so browsers kept the **pre-fix** shader (duplicate
`objectNormal` declaration → GLSL compile error → meshes render black or
vanish, depending on driver fallback). Any visual check before a hard refresh
(Ctrl+Shift+R) is testing stale code.

## 2. Bead shader — dynamic uniform indexing (primary pane)

`viewer/bead_material.js:441-446`:
`profileOffsets[_prof]` / `profileCounts[_prof]` /
`profileNormals[_start + int(float(_count-1) * _bt)]`, with `_prof` from the
`iProf` attribute. Non-constant indexing of uniform arrays in a vertex shader
is illegal in GLSL ES 1.0 (WebGL1/ANGLE/D3D) and driver-dependent even where
WebGL2 is advertised: observed outcomes are wrong normals (flat/black beads)
or outright program failure. The duplicate-`objectNormal` and unused-sampler
issues are fixed; this indexing is the remaining defect. Fix direction (not
applied here): replace with an `if`-chain over the 7 profiles or a
`DataTexture` lookup; keep `PROFILE_DEFS` as the single source.

## 3. Prusa reference pane — why it reads as black

Three independent causes stack:

1. **No reference data exists.** `/tmp/opencode/prusa` is gone (`/tmp` is
   volatile; the WORK_LOG install path no longer resolves) and the repo holds
   zero `.gcode` files, so there is nothing to load — an empty reference pane
   is the dark canvas background, i.e. "just black".
2. **Single flat color.** `buildRefLayerMesh` (`index.html:6161-6196`) paints
   every reference move with one `REF_COLOR` (`MeshBasicMaterial`,
   `vertexColors: true` but a single color per layer). Even loaded correctly,
   the pane shows one undifferentiated dark mass, not per-role colors.
3. **Role-map gaps.** `roleMap` (`index.html:6103-6112`) sends Prusa's plain
   `Perimeter` and `Overhang perimeter` to `Infill::Sparse` (no `OUTER`/
   `INNER`/`OVERHANG` substring match), so walls mis-color even after (2) is
   fixed. E-tracking itself is correct (`ne > e`, G92 baseline reset at
   `:6128-6142`), unlike the old `E>=0` bug in `diff_layer_toolpaths.py`.
4. **Z handling is approximate.** Same-line `Z:` is parsed (`:6121`), but
   Prusa's standalone `;Z:` line on the next row is ignored (`:6125-6127`
   fall through to `continue`), so layer Z is guessed as `cur.z + layerH`.
   Layer sync then maps by index fraction (`:6213-6214`), not Z, so mismatched
   layer heights show different heights side by side.

## 4. Diff/camera layering bugs (visible once data loads)

- `updateDiffOverlay` (`index.html:6241-6253`) steals `refToolpathGroup` from
  `refScene` into `scene` and never adds it back — after one diff cycle both
  panes can go empty.
- `syncCameraToReference` (`:6228-6233`) copies unconditionally every frame and
  fights `refControls`; layer sync key omits `diffSwap`.

## 5. What to fix, in order (not applied here)

1. Hard-refresh / cache-bust `bead_material.js` (immediate, zero risk).
2. Reference role-map gaps (`Perimeter`, `Overhang perimeter`) + per-role ref
   colors or a lighter single color on the dark background.
3. Bead-shader dynamic indexing → `if`-chain / texture (needs `node
   viewer/tests/*.js` + Playwright UI gate re-run).
4. Diff-group parenting (re-add to `refScene` on exit), camera-sync gating
   (only when primary moved), Z-based layer sync, standalone-`;Z:` parsing.
5. Reinstall PrusaSlicer 2.9.2 to a persistent path (not `/tmp`) if reference
   G-code regeneration is needed; check in one small reference `.gcode`
   fixture so the pane is testable without the binary.
