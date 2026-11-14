# PLAN — CLAIM-297: SlicerAdhesion bridge round 5 (skirt/brim offset conventions resolved)

**Date**: 2026-11-13 · **Author**: AUTO · **Status**: CLAIMED
**Depends**: CLAIM-288 (bridge), CLAIM-296 (round 4), CLAIM-290 (winding pins — brim/skirt reuse `PolygonContour2D` + `offset_polygon_contour`)

## Survey findings (round-5 target: SlicerAdhesion — the recorded "offset conventions not fully verified" open item)

1. **Skirt: VERIFIED matching.** `AdhesionPass::generate_skirt`
   (`crates/tessera-slicer/src/adhesion.rs:95`): the innermost skirt footprint
   is offset once to `skirt_distance + 0.5·W` from the part silhouette
   (convex hull + union chain), then loop `i` expands by `i·W`
   (`let offset = loop_idx as f64 * width_mm`). So loop `i` sits at
   `D + 0.5·W + i·W` = Lean `skirtOffset (D + 0.5·W) W i` — **exact match**,
   no restatement needed.
2. **Brim: half-width convention mismatch (genuine model bug).**
   `generate_brim` (adhesion.rs:276): `let offset = (loop_idx as f64 + 0.5) * width_mm`
   — loop `i`'s centerline is `(i + 0.5)·W` outward. Lean's `brimOffset line i = i·line`
   models `0, W, 2W…` — off by half a line width, same family as the
   SlicerIroning half-spacing finding. Restate Lean: `brimOffset line half i = i·line + half`
   with `half = W/2` (210 µm at W = 420 µm); the width bound becomes
   "outer edge of loop `i` (centerline + half) ≤ brim", provable without
   division (`2·half ≤ line`).
3. **Print-order phases: VERIFIED matching.** `print_order_rank`
   (pipeline.rs:814): `Adhesion::Skirt`=1, `Raft::`=2, `Adhesion::Brim`=3,
   `Perimeter::`=5 — exactly Lean's `adhesionPhase` 1/2/3/5.
4. **Raft: implemented but richer than the model.** `generate_raft`
   (adhesion.rs:347) is a 3-tier sacrificial raft (Base/Interface/Surface);
   Lean's `raftLayer` models layer membership only. Noted as a documented
   abstraction gap, not a bug — no restatement.

## Restatement (Lean side, `lean/SlicerAdhesion.lean`)

- Keep `skirtOffset` and both skirt theorems unchanged; add concrete pins with
  D = 4000 µm, W = 420 µm (gap = 4210): loops 0/1/2 → 4210/4630/5050.
- Restate `brimOffset (line half : Int) (i : Nat) := (i : Int) * line + half`;
  restate `brim_width_bounded` as the outer-edge bound
  (`brimOffset line half i + half ≤ brim` given `2·half ≤ line`,
  `count·line ≤ brim`, `i < count`). Add pins: loops 0/1/2 → 210/630/1050.
- Keep raft + phase defs; add phase pins (`adhesionPhase 1/2/3/5`).

## Bridge stitches (Rust side, `crates/vectra-cli/tests/lean_contract_bridge.rs`)

- New stitch fn `adhesion_offset_pins(&pins)`:
  1. **Real call** `AdhesionPass::new(AdhesionConfig { skirt_loops: 3, skirt_distance_mm: 4.0, brim_loops: 3, ..Default::default() }).generate_skirt(&[rect(0,0,100,100)], 0.2, 0.2, 0.42)`:
     assert 3 beads, all `Adhesion::Skirt`; per-loop bbox expansion from the
     part bbox (100×100 at the origin) → µm offsets [4210, 4630, 5050] match
     the Lean skirt pins. (Mouse-ear/corner effects cannot touch the bbox:
     edge midpoints are ~50 mm from the corner ear centers.)
  2. **Real call** `generate_brim(...)` on the same rect: 3 beads, per-loop
     bbox expansion → [210, 630, 1050] µm match the restated Lean brim pins
     (centerline = (i+0.5)·W; bbox expansion of an outward offset polygon
     equals the centerline offset).
  3. **Real call** `print_order_rank`: `Adhesion::Skirt`→1, `Raft::Base`→2,
     `Adhesion::Brim`→3, `Perimeter::OuterWall`→5 — match the Lean phase pins.
- Add `SlicerAdhesion` to the `run_lean_dump` roots array.

## Verification gates

1. `lake build` exit 0; golden regenerated; diff = only new pin lines.
2. `cargo test -p vectra-cli --test lean_contract_bridge` debug + release green.
3. `cargo test -p tessera-slicer --test lean_formal_verification` 5/5;
   `cargo test -p tessera-slicer --lib` 384/384.
4. Ledger VERIFIED addendum + WORK_LOG; commit `lean+test: CLAIM-297 …`; push; PR #45 body updated.
