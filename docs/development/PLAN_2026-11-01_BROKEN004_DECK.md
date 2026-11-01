# Plan 2026-11-01 — BROKEN-004 deck solid layers (+ chosen options for BROKEN-001/002/005)

Chosen after re-verifying the logic in the current tree (not just the triage docs).
Sources: `docs/audit/BROKEN-004_TRIAGE.md`, `BROKEN-004_FIX_PLAN.md`, `DECK_INVARIANT_GATE.md`,
and direct reads of `pipeline.rs`, `solid_layers.rs`, `lib.rs` (post-2d05653 line numbers).

## 1. Logic chain as it exists NOW (verified)

1. `pipeline.rs:1770-1772` — `is_top_layer = (layer_index + solid_layers_top) >= total_layers` is
   **model-global**: only the last N layers of the whole model. A mid-model deck (benchy ~41–45 of ~240)
   never qualifies; decks rely entirely on the `enable_solid_skin_detection` branch (`pipeline.rs:1806+`).
2. Production slice paths already fill the classifier stacks correctly with empties preserved:
   `run_automated_slice_to_packets` two-pass (`pipeline.rs:2768-2810`) and `lib.rs:803-836`.
   The old single-pass hole ("leaves next_contours_stack empty … hid every roof", `pipeline.rs:2770`)
   is closed in the current tree.
3. `SolidRegionClassifier::kind_at` (`solid_layers.rs:358-395`) is the single source of truth.

## 2. NEW finding — deeper than the triage: `kind_at` gate-1 off-by-one

`LayerCoverage::contains` on an empty plane returns `false` (`solid_layers.rs:295-301`), so
`above[0].is_empty()` already means "air at i+1 / non-containing". But gate 1 reads:

```rust
let is_top_surface = self.solid_layers_top > 0
    && (self.above.is_empty()
        || (!self.above[0].is_empty() && !self.above[0].contains(pt)));   // line 364-366
```

The `!self.above[0].is_empty() &&` guard **excludes exactly the air-plane case** the comment
describes ("above[0] empty or non-containing"). Gate 2 scans `k in 1..N_top` — skipping `above[0]`.
Net effect: **air at i+1 (empty plane) + geometry at i+2..i+N_top → SparseInternal** (should be
TopSurface/SolidTop). The floor gate uses `0..N_bottom` (includes k=0) — the asymmetry is the bug.
This hits any deck separated from upper geometry by a fully-empty plane (Z gaps between sub-features).

Also the `above.is_empty()` vacuous-true edge: a direct `&[]` above-slice classifies EVERYTHING solid
today. Flipping it to sparse (symmetric with empty-below on the floor side) is the safe default for
unknown inputs; no current test pins the all-solid behavior with a non-empty current contour
(`test_empty_contour`/`test_degenerate_contour` use an empty *current* contour → no scanlines anyway;
`test_pipeline_solid_skin_detection_cross_layer` layer 5 goes through the `default_above = [current]`
fallback, whose `above[0]` contains interior points → stays sparse under the fix).

## 3. Chosen option

**BROKEN-004: fix-plan Option B + the kind_at off-by-one fix + invariant gate.**
- Do NOT change the `default_above = [current]` fallback semantics (Option A rejected in the fix plan:
  it breaks the pinned cross-layer test contract and trades systematic-sparse for systematic-solid on
  low-fidelity paths). Instead: keep fallback, add a loud signal when it fires, and fix the real
  predicate bug in `kind_at` (gate 1 includes empty `above[0]`; gate 2 range starts at 0 semantics via
  `!contains`, which subsumes empties).
- Add the solid-layer invariant to the audit gate (CLAIM-030 extension / `DECK_INVARIANT_GATE.md`):
  on classifier-solid layers, role-4 (infill) fraction ≈ 0 and role-3 (skin) ≈ 100% of infill-region
  beads (walls excluded from denominator); exit 1 on violation. Use the new
  `crates/vectra-cli/examples/layer_proof_audit.rs` + `tessera-export/src/layer_proof.rs` if it already
  implements the per-layer fractions; otherwise extend `audit_print`.

**BROKEN-001 (skirt not first):** triage verdict = ordering defect at emission, not rank — fix the
layer-0 emission order so purge → skirt/brim → walls; verify with `dump_layer … 0` role order.
**BROKEN-002 (skirt silhouette):** design doc's **Option A (bbox-chaining union hull, tight offset)** —
outer silhouette of all models only, never inner features, never intersecting bottom-layer toolpath
(assert via `audit_layer` void/outside checks).
**BROKEN-005 (stray lines):** veto at the generating pass; gate = `audit_segments_vs_mesh` (CLAIM-036)
model-role violations must be 0.

## 4. Tasks (minimal; `[P]` = parallel-safe, disjoint files)

| ID | Task | Files | Dep |
|---|---|---|---|
| T1 | `kind_at` fix: gate 1 `N_top>0 && !above.is_empty() && !above[0].contains(pt)`; gate 2 `!above[k].contains(pt)` (empty ≡ non-containing); keep `default_above` fallback | `crates/tessera-slicer/src/solid_layers.rs` | — [P] |
| T2 | Unit tests for T1: air plane at i+1 → TopSurface; air at i+2 (geometry at i+1) → SolidTop; fully-covered → Sparse; `&[]` above → sparse (documented); floor symmetry | same file | T1 |
| T3 | Loud fallback signal (stderr/`debug_assert!`) when `default_above` fires on a non-terminal layer with N_top>0 | `pipeline.rs` | — [P] |
| T4 | Solid-layer invariant gate (role4≈0, role3≈100% on classifier-solid layers, exit 1) — prefer extending `layer_proof_audit.rs` | `crates/vectra-cli/examples/layer_proof_audit.rs`, maybe `audit_print.rs` | T1 [P with T3] |
| T5 | BROKEN-001: skirt/adhesion emitted first on layer 0 | `pipeline.rs` emission order, `adhesion.rs` | — [P] |
| T6 | BROKEN-002: skirt = bbox-chained union outer hull + outward offset; assert no intersection with bottom-layer toolpath | `adhesion.rs`, `polygon_clipper.rs` | — [P] |
| T7 | BROKEN-005: stray-line veto at generating pass | `pipeline.rs`, `travel_planner.rs` | — [P] |
| T8 | Verification + ledger: full gate below; flip BROKEN-00x via appended addendum | docs | T1–T7 |

## 5. Verification gate (run in order, before any VERIFIED claim)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion -p tessera-export   # unit incl. T2
cargo test test_pipeline_solid_skin_detection_cross_layer -p tessera-slicer -- --nocapture      # pinned contract stays green
node viewer/tests/comparison_ui_test.js && node viewer/tests/bead_physics_test.js && node viewer/tests/tessellation_bench.js && node viewer/tests/mesh_bench.js
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/calibration_cube.stl          # exit 0 (OW invariant)
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/calibration_cube.stl  # PASS
# deck verdict (release, slow — benchy):
for L in 41 42 43 44 45; do VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl $L > /tmp/deck_$L.tsv 2>/tmp/deck_$L.prof; done
# BROKEN-004 fixed iff deck layers show dominant role 3, role 4 ≈ 0; profile logs pin solid_top>=4, detection on
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl          # OW=ok all, exit 0
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl # PASS, 0 model-role violations
# UI re-check after any viewer change:
NODE_PATH=/home/fff/pw/pwtest/node_modules LD_LIBRARY_PATH=/home/fff/pw/pwlibs/usr/lib/aarch64-linux-gnu FONTCONFIG_FILE=/home/fff/pw/fonts.conf node viewer/tests/ui_automation.js
```

## 6. Ledger handling

Append-only: add fix claims CLAIM-037+ as work lands; flip BROKEN-00x via an appended verification
addendum with the gate outputs above (never edit existing entries). Mark [P] tasks in TODO.md.
