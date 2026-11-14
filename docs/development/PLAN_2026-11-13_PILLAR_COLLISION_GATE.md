# PLAN — CLAIM-294: implement the `pillarPlacementOK` solid-collision gate in `run_pass`

**Status**: CLAIMED (owner sign-off received: "build it" — this is the signed-off `.vir` output change)
**Date**: 2026-11-13
**Author**: AUTO
**Branch**: `vibe/lean-bridge-round2-1d74d0` (rebased onto master `de58666`)

## Goal

CLAIM-286 delivered the Lean collision gate
`pillarPlacementOK isSolid zMin h l = pillarOnLayer zMin h l && !isSolid (l·h)`
(SlicerSupports.lean:84) but `OverhangSupportPass::run_pass` never consulted
material solidity — pillars were spawned at every scheduled layer even where the
model itself occupies the pillar's z-span start (wasted extrusion, possible
nozzle-model intersection). This claim implements the gate.

## Design

**`isSolid` instantiation**: the Lean spec keeps `isSolid : Int → Bool` abstract
(z-only). The faithful 3-D instantiation for `run_pass` is *column solidity at the
pillar's own (cx, cy)*: the model is solid at `(x, y, z)` iff a vertical ray from
`(x, y, z)` in `+z` crosses the mesh surface an odd number of times (even-odd
rule — the same parity family the bridge already proved equivalent to Lean's
`countP (· ≤ x)` scanline rule under even total crossings).

**New public seams** (CLAIM-289/293 precedent; `overhang_support.rs`):
- `pub fn vertical_surface_crossings_z(triangles, x_mm, y_mm) -> Vec<f64>` — sorted
  z-values of mesh surface crossings of the vertical line at `(x_mm, y_mm)`.
  Near-vertical triangles (`|n_z| < 1e-9`) are skipped (zero-area projection);
  2-D containment is edge-inclusive barycentric sign test.
- `pub fn model_solid_at_z(crossings_sorted, z_mm) -> bool` — `(count strictly
  above z + 1e-9) % 2 == 1`.

**Gate in `run_pass`**: per overhang triangle, compute `crossings` once (O(T)),
sort once, then per layer `l` skip spawning when
`model_solid_at_z(&crossings, z_layer)` — the bead's z-span start `(l+1)·h`
corresponds to the Lean layer `l+1` at `z = l·h` (CLAIM-289 layer-index
convention finding). Per-layer query is O(log T) via `partition_point`.

**Behavior change (signed off)**: pillars whose z-span start lies inside model
material are no longer spawned → `.vir` output changes for models with
overhang-above-solid geometry; pillar counts can only shrink.

## Lean-side strengthening (same claim)

Add `pillarPlacementOK` pins with a *solid-interval* `isSolid`
(`fun z => decide (6000 ≤ z ∧ z < 8000)`, i.e. a slab spanning [6, 8) mm) that a
real mesh can reproduce:
- `pillarPlacementOK_slab6to8_10000_2000_3 = false` (z-span start 6.0 mm inside slab)
- `pillarPlacementOK_slab6to8_10000_2000_2 = true` (4.0 mm below slab)
- `pillarPlacementOK_slab6to8_10000_2000_4 = true` (8.0 mm at/above slab top —
  boundary convention: strictly-above crossings, slab is half-open [6, 8))

## Rust stitches (bridge test upgrade)

- Replace the synthetic `is_solid`/`placement_ok` formula mirror in
  `support_pillar_layers` with the real seams: closed box mesh spanning
  z ∈ [6, 8] mm around the query column → `model_solid_at_z(6.0) = true`,
  `model_solid_at_z(4.0) = false`, composed with `pillarOnLayer` parity to
  reproduce both the old synthetic pins and the new slab pins.
- End-to-end `run_pass` gate proof (new test): a closed floating box
  z ∈ [10, 12] mm (bottom face = overhang, 2 triangles, h = 2 mm → 4 layers ×
  2 = 8 pillars) spawns 8; adding a closed collision box z ∈ [2, 4] mm under the
  pillar columns blocks exactly the two z = 2.0 beads (inside [2, 4] material)
  → 6. The collision box's own bottom face at z = 2 mm has
  `supportMaxLayer(2000, 2000) = 0` → spawns nothing.

## Verification gates

1. `lake build` — exit 0; `ContractDump` golden regenerated and matched.
2. `cargo test -p vectra-cli --test lean_contract_bridge` — debug + release green.
3. `cargo test -p tessera-slicer --lib overhang` (existing 9) + new gate test — green.
4. `cargo test -p tessera-slicer --test lean_formal_verification` — 5/5.

## Non-goals

- No changes to `generate_organic_tree_support_branches` (separate pass).
- No seam-placement or pillar-geometry changes beyond the gate skip.
