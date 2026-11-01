# BROKEN-004 Fix Plan — Boat deck solid layers (design only, no code changed)

- **Status**: design / read-only. No slicing code was modified in this session.
- **Sources**: `crates/tessera-slicer/src/pipeline.rs:1656-1747`,
  `crates/tessera-slicer/src/solid_layers.rs:357-430`,
  `docs/audit/BROKEN-004_TRIAGE.md`,
  `crates/vectra-cli/src/lib.rs:803-836`,
  `crates/tessera-slicer/src/lib.rs:1522-1597` (test contract),
  `crates/tessera-slicer/src/pipeline.rs:1334-1366,1756-1772` (wall source).
- **Ledger**: `docs/development/CLAIMS_LEDGER.md:582-589` (BROKEN-004, CLAIMED/broken),
  CLAIM-030 invariant gate (`CLAIMS_LEDGER.md:465ff`, `BROKEN-004_TRIAGE.md:§4`).

## 1. Root cause

Two compounding defects, both *above* `kind_at` — the classifier predicates
themselves are consistent given correct inputs (TRIAGE §2 tree):

### 1a. Model-global gate vs geometric deck

`pipeline.rs:1656-1658`:

```rust
let is_top_layer =
    (layer_index + self.profile.solid_layers_top as u32) >= total_layers;
let is_bottom_layer = layer_index < self.profile.solid_layers_bottom as u32;
```

This gate is **model-global, not geometric**: it fires only for the last
`solid_layers_top` layers of the whole model (first `solid_layers_bottom` for
the bottom). A benchy deck at layers ~41–45 with cabin geometry above reaches
`total_layers` much later, so `is_top_layer == false` there. The unconditional
full-solid path (`Skin::SolidTop` / `Skin::TopSurface` monotonic skin,
`pipeline.rs:1674-1691`) never serves the deck. The deck depends entirely on the
`enable_solid_skin_detection` branch (`pipeline.rs:1692-1743`). Any deck sliced
with `enable_solid_skin_detection == false` takes the `pipeline.rs:1744-1753`
fallthrough — pure `generate_sparse_infill(...)` — sparse by construction
(TRIAGE tree gate A). Default profiles normally keep the `kind_at` N_top gate
open (`intent_solver.rs:467-468`: `solid_layers_top >= 4`), so a closed gate
means a profile override — check the `dump_layer` stderr profile line (TRIAGE
tree gate B).

### 1b. Fallback `default_above = [current]` forces Sparse when stacks are absent

`pipeline.rs:1697-1712`:

```rust
let default_above = [contours.to_vec()];
let above_stack: &[Vec<PolygonContour2D>] =
    if !self.next_contours_stack.is_empty() {
        self.next_contours_stack.as_slice()
    } else {
        match self.next_contours {
            Some(ref nc) => core::slice::from_ref(nc),
            // No lookahead (direct unit-test calls): assume covered
            // (same as current) so isolated layers classify sparse,
            // preserving `test_pipeline_solid_skin_detection_cross_layer`.
            // Production paths (lib.rs two-pass, automated two-pass)
            // always provide indexed stacks (empties preserved), so
            // this fallback never hides real roofs there.
            None => &default_above,
        }
    };
```

With both `next_contours_stack` empty and `next_contours == None`
(TRIAGE tree branch C3), `above[0]` is the current layer's own contours, so for
any interior deck point `above[0].contains(pt)` is true → `kind_at` gate 1
(`solid_layers.rs:364-366`) is false; gate 2 (`solid_layers.rs:372-375`) needs
`k < above.len() == 1` with `k` starting at 1 → always false → `SparseInternal`
**by design**. Any deck sliced on a path that supplies NO lookahead (direct
pipeline calls, single-layer tools, some tests) renders sparse here — TRIAGE
prime suspect #1. The sibling fidelity limits are C2 (single `next_contours`
lookahead only: truncated to `i+1`, misses air at `i+2`) and D (a caller that
compresses empties out of the stack shifts `above[k] ≠ layer i+1+k` and hides
air gaps behind far-future geometry, e.g. cabin roof over deck air — TRIAGE
prime suspect #2).

The stray specks/lines half of BROKEN-004 is downstream of a *correct*
classification: E1 boundary disagreement (skin scanline vs `kind_at` at region
edges; `combine_skin_and_sparse_infill` unions skin + masked sparse) or E2 mask
failure (`mask_solid_regions` fails to clip a sparse bead). Per-role dump
distinguishes them (role-3 speck in sparse field = E1; role-4 line crossing
solid field = E2). See `solid_layers.rs:402-430` (`sparse_intervals` midpoint
rule) and TRIAGE tree branch E.

## 2. Fix sketch

### 2a. Keep the two-pass stacks with empties preserved (do not touch)

`crates/vectra-cli/src/lib.rs:803-836` is correct and must stay exactly as-is:
`next_stack` pushes `all_contours[next_idx]` positionally for `k in 1..=n_top`
(`Vec::new()` = air past the top of the mesh), `prev_stack` mirrors below the
bottom. The in-code comment states the invariant:

> Preserve empty planes: an empty contour means air (exposed roof). Filtering
> them out shifts indices so above[k] no longer corresponds to layer i+k …

`SolidRegionClassifier::kind_at` (`solid_layers.rs:358-395`) depends on this
positionality: gate 1 reads `above[0]` as layer `i+1`, gate 2 scans
`above[1..N_top]` as layers `i+2..i+N_top`, gated by `solid_layers_top > 0` so
`solid_layers_top = 0` never yields solid. Constructor context
(`solid_layers.rs:341-355`): no re-indexing inside — positional correctness of
the input slices is everything. **Any future caller (audit tools included) must
go through this same two-pass fill**; verify `run_stl_to_vectra_ir_slice_job`
and any new audit slice path hits it rather than calling
`execute_full_layer_with_infill_and_supports` directly with empty stacks.

### 2b. The fallback dilemma: `default_above = [current]` (assume covered) vs air

Two candidate changes, only one recommended:

- **Option A (REJECTED): change fallback `None => &default_above` to air
  (`&[]`) whenever `solid_layers_top > 0` and stacks are truly absent.**
  Rationale: an isolated geometric roof with no lookahead would then read solid
  instead of sparse, which "feels" right for a deck. Fatal problems:
  1. It breaks the pinned test contract
     `test_pipeline_solid_skin_detection_cross_layer`
     (`crates/tessera-slicer/src/lib.rs:1522-1597`): that test calls
     `execute_full_layer_with_infill_and_supports` directly three times with NO
     stacks set and asserts Layer 5 (intermediate, `total_layers = 10`, so
     neither `is_top_layer` nor `is_bottom_layer`) emits `Infill::Gyroid`
     (sparse). Today that sparse outcome comes *from* the assume-covered
     fallback. Under Option A, `above.is_empty()` → `kind_at`
     `solid_layers.rs:365` vacuous-true edge (`self.above.is_empty() || …`,
     gated only by `N_top > 0`, which the test sets to default ≥ 4) classifies
     EVERYTHING on layer 5 as `TopSurface` → solid. The test goes red by design,
     not by accident.
  2. The vacuous-true edge cuts the other way for every other stack-less
     caller: a single-layer tool or unit caller passing `&[]` directly as
     `above_stack` gets the opposite extreme (all-solid) that only the
     `default_above` length-1 wrapper saves them from today (TRIAGE §4 note 3).
     Option A trades systematic-sparse for systematic-solid on exactly the
     lowest-fidelity paths.
  3. It masks caller bugs: a production path that *should* have filled stacks
     but didn't would silently render solid instead of surfacing as missing
     lookahead.

- **Option B (RECOMMENDED): keep the assume-covered fallback; require callers
  to set stacks; make the contract loud.**
  The fallback's current behavior is a deliberate test pin ("assume covered so
  isolated layers classify sparse, preserving
  `test_pipeline_solid_skin_detection_cross_layer`"). Production paths
  (`lib.rs` two-pass, automated two-pass) always provide indexed stacks with
  empties preserved, so the fallback never hides real roofs there — the deck
  fix belongs in caller fidelity (gates A/C2/C3/D), not in `kind_at`. Concrete
  steps for the implementing session:
  1. Leave `pipeline.rs:1697-1712` semantics unchanged.
  2. Add a loud-but-nonbreaking signal on the fallback path only (e.g.
     `debug_assert!` / `log::warn!` / stderr line when `solid_layers_top > 0`
     AND both `next_contours_stack` and `next_contours` are absent on a
     non-terminal layer), so audit/single-layer tools surface "no lookahead —
     deck reads sparse by design" instead of filing it as a classifier bug.
  3. Route every slice path that must see decks (including audit tools that
     slice via `run_stl_to_vectra_ir_slice_job`) through the `lib.rs:803-836`
     two-pass fill. If a caller genuinely can only supply single lookahead
     (`next_contours == Some`, TRIAGE C2), document it as truncated lookahead
     (only gate 1 fires), not a `kind_at` bug.
  4. If a future session still wants Option A, it must (i) gate on
     `solid_layers_top > 0` AND `is_bottom_zone == false` AND truly-absent
     stacks, (ii) update `test_pipeline_solid_skin_detection_cross_layer` with
     evidence (give layer 5 explicit `next_contours_stack` cover so it stays
     sparse for the right reason), and (iii) handle the `above.is_empty()`
     vacuous-true edge — otherwise the cure is worse than the disease.

### 2c. Skin-wall source: must stay full contour, never `infill_poly`

- Perimeters are generated from the EFC-compensated full contour:
  `pipeline.rs:1334-1340` builds `eff_contour` (inward EFC shrink for
  non-holes), `pipeline.rs:1366` `gen_walls(&eff_contour)`.
- `effective_infill_poly` (`pipeline.rs:1421-1433`) is the *inset remainder*
  after walls (or the innermost wall / contour fallback) — already inset by
  `perimeter_count * outer_wall_width`.
- The top/bottom skin-wall block (`pipeline.rs:1756-1772`) carries an explicit
  warning comment: walls must be based on the FULL island contour (`contour`,
  the same polygon `spawn_contour_perimeters` walls from / the `eff_contour`
  family), NOT on `infill_poly` — walling the inset polygon would place the
  `Perimeter::Outer` ring inside the true exterior boundary (the
  missing-outer-wall defect on decks/boxes, cf. commit 308becc). Current code
  correctly calls `generate_multiwall_perimeters(contour, …)` at line 1768-1772
  and tags ring 0 `Perimeter::Outer`.
- **Fix-session rule**: when the deck classifier changes how much of a layer is
  solid, do NOT "fix" wall placement by re-sourcing skin walls from
  `infill_poly` or from a classifier-clipped polygon. Keep sourcing from the
  full contour (`eff_contour` / `contour`); let the *infill-region* change flow
  through `classified` + `combine_skin_and_sparse_infill`. Any wall-source
  change re-opens the 308becc outer-wall defect and must re-pass the CLAIM-030
  `audit_print` outer-wall gate.

## 3. Invariant (CLAIM-030 extension, still unimplemented)

From the BROKEN-004 ledger entry (`CLAIMS_LEDGER.md:582-589`):

> every solid top/bottom layer must be ~100% skin role (no `Infill::Sparse`
> beads, no isolated specks). Verify: `audit_print` on benchy top layers —
> role 3 (skin) must dominate, role 4 ≈ 0.

Role table: `crates/tessera-export/src/vir_container.rs` — 3 = skin/solid,
4 = infill. Proposed gate (for the implementing session to add alongside
CLAIM-030): on any layer the classifier marks solid (geometric roof/floor via
`kind_at`, plus model-global `is_top_layer`/`is_bottom_layer`), assert
`role4_bead_count ≈ 0` and `role3_fraction ≈ 100%` of infill-region beads
(outer/inner walls excluded from the denominator); isolated role-3 specks in a
sparse field (E1) and role-4 crossings of a solid field (E2) both fail the gate
with a per-layer report. The three repro steps in TRIAGE §3 produce exactly the
numbers this invariant needs.

## 4. Three-step verification (QUOTED — NOT run in this session)

Benchy release-profile slices are slow (`lto="fat", codegen-units=1`,
`panic="abort"` per root `Cargo.toml`; TRIAGE §3 header). No heavy benchy
slice was run here. The implementing session runs, in order:

**Step 1 — unit cross-layer contract (fast, debug profile):**

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo test test_pipeline_solid_skin_detection_cross_layer -p tessera-slicer -- --nocapture
```

Must stay green under Option B (fallback unchanged). Layer 0 →
`Skin::SolidBottom`, layer 5 → `Infill::Gyroid` (sparse, via assume-covered
fallback with no stacks — sparse for the pinned reason, not a deck regression),
layer 9 → `Skin::SolidTop`/`Skin::TopSurface` (via model-global gate).

**Step 2 — cube control (dimension / regression guard):**

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/calibration_cube.stl
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/calibration_cube.stl
```

Both must exit 0 (CLAIM-030 `audit_print` OW invariant + CLAIM-036 segment-vs-mesh
PASS). Cube has no mid-model deck, so this guards against the fix breaking
normal solid top/bottom while the deck behavior is being changed.

**Step 3 — deck layers 41–45 role audit (the BROKEN-004 verdict, release):**

```bash
export PATH=/home/dan/.cargo/bin:$PATH
for L in 41 42 43 44 45; do
  VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl $L | tail -n 25
done
for L in 41 42 43 44 45; do
  VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl $L > /tmp/opencode/deck_layer_${L}.tsv 2> /tmp/opencode/deck_layer_${L}.profile.log
done
column -t /tmp/opencode/deck_layer_42.tsv | awk '{print $1}' | sort | uniq -c
```

(`audit_layer`/`dump_layer` self-set `VECTRA_FULL_LAYER_BEADS=1`; env var quoted
explicitly per CLAIM-033 convention. Deck layer reference:
`docs/audit/FINAL_AUDIT_SUMMARY.md:79` — "High travel on deck layers (42-45)".)
BROKEN-004 fixed iff: open-deck layers show dominant role 3 with role 4 ≈ 0
(the §3 invariant), `outside_hull`/`in_void` clean, and stderr profile logs pin
`solid_top >= 4`, detection on. Speck direction (E1 vs E2) comes from which role
the isolated beads carry. Note: no `layer_proof_audit` tool exists in this repo
(TRIAGE §3 note) — `audit_segments_vs_mesh` is the substituted 3D check; the
benchy release slice itself was NOT run in this design session.
