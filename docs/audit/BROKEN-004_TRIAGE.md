# BROKEN-004 Triage — Boat deck has no solid layers; stray solid-infill dots/lines

- **Ledger claim**: `docs/development/CLAIMS_LEDGER.md:582-589` — BROKEN-004 (CLAIMED, broken — pending fix).
  > "deck (top surface) shows sparse infill instead of 3–5 solid layers, plus stray specks of solid infill
  > that make no sense. Related to 308becc (outer-wall fix) but the solid-layer *detection* itself is still
  > flawed. New invariant to add with CLAIM-030: every solid top/bottom layer must be ~100% skin role
  > (no `Infill::Sparse` beads, no isolated specks). Verify: `audit_print` on benchy top layers —
  > role 3 (skin) must dominate, role 4 ≈ 0."
- **Scope of this file**: read-only triage. No slicing code was modified. No heavy benchy slice was run
  (commands below are quoted for a future session; release-profile benchy is slow — root `Cargo.toml`
  uses `lto="fat", codegen-units=1, panic="abort"`).
- **Deck layer reference**: `docs/audit/FINAL_AUDIT_SUMMARY.md:79` —
  "High travel on deck layers (42-45): 2700-4500mm travel on multi-island deck." Deck repro targets
  layers **41–45** of `tests/fixtures/3d_benchy.stl`.

## 1. Exact code quotes

### 1a. `pipeline.rs` — `is_top_layer` / `is_bottom_layer` gate + classifier stacks

File: `crates/tessera-slicer/src/pipeline.rs:1656-1658`:

```rust
let is_top_layer =
    (layer_index + self.profile.solid_layers_top as u32) >= total_layers;
let is_bottom_layer = layer_index < self.profile.solid_layers_bottom as u32;
```

Key fact: this gate is **model-global, not geometric**. It fires only for the last `solid_layers_top`
layers of the whole model (and first `solid_layers_bottom` layers for the bottom). A benchy deck at
layers ~41–45 with cabin geometry above reaches `total_layers` much later, so `is_top_layer == false`
there — the deck depends entirely on the `enable_solid_skin_detection` branch below. The unconditional
full-solid path (`Skin::SolidTop` / `Skin::TopSurface` monotonic skin, lines 1674–1691) never serves the deck.

File: `crates/tessera-slicer/src/pipeline.rs:1692-1743` (solid-skin detection branch, abridged to the
stack-selection logic at 1697–1722):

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
let below_stack = if !self.previous_contours_stack.is_empty() {
    self.previous_contours_stack.as_slice()
} else {
    match self.previous_contours {
        Some(ref pc) => core::slice::from_ref(pc),
        None => &[],
    }
};
let classifier =
    solid_pass.build_classifier(above_stack, below_stack, layer_index);
```

And the merge that decides what the user finally sees (lines 1731–1743):

```rust
// The pattern generator owns the sparse core; clip it to the
// classifier even if the skin scanline pass happened to miss a
// narrow solid patch and emitted no beads.
let pattern_beads = MultiPatternInfillGenerator::generate_sparse_infill(...);
combine_skin_and_sparse_infill(classified, pattern_beads, &classifier)
```

with the fallthrough when detection is off (lines 1744–1753): pure
`generate_sparse_infill(...)` — any deck sliced with `enable_solid_skin_detection == false` is sparse
by construction.

### 1b. `solid_layers.rs` — `kind_at`, the single source of truth

File: `crates/tessera-slicer/src/solid_layers.rs:357-395` (`SolidRegionClassifier::kind_at`):

```rust
pub fn kind_at(&self, pt: [f64; 2]) -> InfillRegionKind {
    // 1. Direct exposed top surface check (immediately above, layer i+1).
    // Proof: a roof point has air at i+1, i.e. above[0] empty or
    // non-containing. above[k] must be layer i+1+k (empties preserved);
    // filtering empties shifts k and hides air gaps. Gated by N_top>0 so
    // solid_layers_top=0 never yields solid.
    let is_top_surface = self.solid_layers_top > 0
        && (self.above.is_empty()
            || (!self.above[0].is_empty() && !self.above[0].contains(pt)));

    // 2. Multi-layer roof lookahead (layers i+1 .. i+N_top)
    let needs_top = if is_top_surface {
        true
    } else {
        (1..self.solid_layers_top).any(|k| {
            k < self.above.len() && (self.above[k].is_empty() || !self.above[k].contains(pt))
        })
    };

    // 3. Multi-layer floor lookbehind (layers i-1 .. i-N_bottom)
    let needs_bottom = if self.is_bottom_zone {
        true
    } else {
        (0..self.solid_layers_bottom).any(|k| {
            k < self.below.len() && (self.below[k].is_empty() || !self.below[k].contains(pt))
        })
    };

    if is_top_surface {
        InfillRegionKind::TopSurface
    } else if needs_top {
        InfillRegionKind::SolidTop
    } else if needs_bottom {
        InfillRegionKind::SolidBottom
    } else {
        InfillRegionKind::SparseInternal
    }
}
```

Constructor context (`solid_layers.rs:341-355`): `above`/`below` are `LayerCoverage` indexes built
positionally from the passed slices; `is_bottom_zone = layer_index < solid_layers_bottom`. There is no
re-indexing inside — **positional correctness of the input slices is everything**.

### 1c. `vectra-cli/src/lib.rs` — stacks preserve empties (production path)

File: `crates/vectra-cli/src/lib.rs:803-819`:

```rust
let mut next_stack = Vec::with_capacity(n_top);
for k in 1..=n_top {
    let next_idx = (layer_idx as usize) + k;
    if next_idx < all_contours.len() {
        // Preserve empty planes: an empty contour means air (exposed
        // roof). Filtering them out shifts indices so above[k] no
        // longer corresponds to layer i+k, hiding air gaps under far
        // future geometry (e.g. cabin roof over deck air) and turning
        // true TopSurface into SparseInternal.
        next_stack.push(all_contours[next_idx].clone());
    } else {
        // Past the top of the mesh: air.
        next_stack.push(Vec::new());
    }
}
pipeline.next_contours_stack = next_stack;
pipeline.next_contours = pipeline.next_contours_stack.first().cloned();
```

And the mirror for below (`lib.rs:821-836`): `prev_stack` pushes `all_contours[prev_idx]` positionally,
`Vec::new()` (air/floor) below the bottom of the mesh.

### 1d. Profile defaults (why the N_top gate is normally open)

File: `crates/tessera-slicer/src/intent_solver.rs:467-468`:

```rust
solid_layers_top: (4 + (w.quality * 2.0) as u8).max(4),
solid_layers_bottom: (3 + (w.quality * 1.5) as u8).max(3),
```

So `solid_layers_top >= 4` in practice — the `solid_layers_top > 0` gate in `kind_at` passes unless a
caller overrides the profile to 0.

## 2. Decision tree — when does a deck point become Sparse vs SolidTop?

Applies to a mid-model deck layer `i` (benchy ~41–45): `is_top_layer == false`, `is_bottom_layer == false`,
so the outcome is `kind_at(pt)` on the stacks actually supplied, then the skin/sparse merge.

```
deck layer i, point pt on the deck
│
├─ A. enable_solid_skin_detection == false?
│   └─ YES → pure Sparse branch (pipeline.rs:1744) → SPARSE. No classifier consulted.
│
├─ B. solid_layers_top == 0 in the active profile?
│   └─ YES → kind_at gate 1 forced false; loop (1..0) is empty → needs_top=false
│            → SPARSE (unless is_bottom_zone). Default profiles give >=4, so a 0
│            here means a profile override — check dump_layer's stderr profile line.
│
├─ C. Which above_stack reached build_classifier? (pipeline.rs:1698-1712)
│   │
│   ├─ C1. next_contours_stack non-empty (production lib.rs two-pass):
│   │       above[k] == layer i+1+k exactly, empties preserved (lib.rs:803-818).
│   │       ├─ pt in open deck air: above[0] non-empty (cabin walls exist
│   │       │  somewhere) but !contains(pt) → TopSurface.  ✔ SOLID
│   │       ├─ pt directly under a cabin wall: above[0].contains(pt) → gate 1 false;
│   │       │  gate 2 scans k=1..N_top for the first air gap → SolidTop if any
│   │       │  above[k] is empty or non-containing within N_top. ✔ SOLID (roof stack)
│   │       └─ pt covered by geometry for ALL of i+1..i+N_top → SparseInternal. ✔ correct
│   │          (it is genuinely internal, not a roof).
│   │
│   ├─ C2. stack empty, next_contours == Some (single-lookahead callers):
│   │       above.len()==1; only gate 1 can fire. pt under next-layer geometry at i+1
│   │       → SPARSE even if layer i+2 is air (lookahead truncated, not a code bug
│   │       in kind_at — a caller-fidelity limit).
│   │
│   └─ C3. both empty (None → default_above = [current contours]):
│           above[0] contains(pt) for interior pt → gate 1 false; gate 2 needs
│           k < above.len()==1, but k starts at 1 → always false → SPARSE.
│           Deliberate (comment: "assume covered so isolated layers classify sparse").
│           Any deck sliced on a path that supplies NO lookahead (direct pipeline
│           calls, single-layer tools, some tests) renders sparse BY DESIGN here.
│           ⚠ PRIME SUSPECT #1 for "deck has no solid layers" if the repro path
│           bypasses the lib.rs two-pass stack fill.
│
├─ D. Were empties COMPRESSED out of the stack by some caller? (kind_at comment:
│      "above[k] must be layer i+1+k (empties preserved); filtering empties shifts k")
│      └─ YES → indices shift: above[k] no longer means layer i+k. An air gap at i+1
│         hidden behind a far-future cabin roof at i+N reads as "covered" → TopSurface
│         degrades to SparseInternal. ⚠ PRIME SUSPECT #2. lib.rs preserves empties
│         today, so a guilty caller would be a NEW/different path (audit tools slice
│         via run_stl_to_vectra_ir_slice_job — verify it hits the same two-pass fill).
│
└─ E. Stray solid-infill dots/lines (second half of BROKEN-004) — two sub-hypotheses,
      both downstream of a CORRECT Sparse/Solid classification:
      ├─ E1. Boundary disagreement: skin scanline pass emits a solid bead where kind_at
      │      says sparse (or vice versa) at region edges; combine_skin_and_sparse_infill
      │      (solid_layers.rs:593-600) unions skin + masked sparse, so a skin-side
      │      false-positive survives as an isolated speck. Check sparse_intervals
      │      midpoint rule (solid_layers.rs:402+) vs kind_at point queries.
      └─ E2. Mask failure: mask_solid_regions fails to clip a sparse bead inside a solid
             region → sparse line crossing solid skin (or a clipped fragment reading as
             a "dot"). Per-role dump (repro step 2) distinguishes E1 (role-3 speck in
             sparse field) from E2 (role-4 line crossing solid field).
```

**Reading the tree for the benchy deck**: with default profile (N_top ≥ 4), detection on, and the
lib.rs production stacks, open-deck points MUST classify TopSurface (gate 1: cabin-wall layer above is
non-empty but non-containing at those XY). If repro shows sparse on open deck, the fault is above `kind_at`
— in which stack was supplied (C3/C2/D) or whether detection was even on (A) — not in the `kind_at`
predicates themselves. If repro shows *mostly* solid with *isolated specks/lines*, the fault is below
`kind_at` — in the scanline/mask/merge (E1/E2).

## 3. Reproduction steps (quoted — DO NOT RUN the release benchy slice casually)

All three target benchy deck layers 41–45 (`FINAL_AUDIT_SUMMARY.md:79`). `audit_layer`/`dump_layer`
self-set `VECTRA_FULL_LAYER_BEADS=1` (their `main()` does `std::env::set_var(...)` — see
`crates/vectra-cli/examples/audit_layer.rs:21`, `dump_layer.rs:7`), so middle layers are present in
`report.layer_beads`; the env var is quoted explicitly anyway per CLAIM-033 convention. Each command is
a full benchy slice in the release profile — slow to build and run; budget accordingly and prefer running
all deck layers in one session.

**Note on tool names**: the task statement lists `audit_layer` / `dump_layer` / `layer_proof_audit`.
No `layer_proof_audit` example or binary exists in this repo (repo-wide grep for `layer_proof_audit`
returns zero matches; `crates/vectra-cli/examples/` contains `audit_layer.rs`, `dump_layer.rs`,
`audit_print.rs`, `audit_segments_vs_mesh.rs`, …). Step 3 substitutes the closest existing 3D-level
detector, `audit_segments_vs_mesh` (CLAIM-036, the BROKEN-005 stray-line detector), which answers the
same question for the stray-specks half of BROKEN-004.

Step 1 — 2D parity/void audit per deck layer (does the deck read sparse? are beads in voids?):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
for L in 41 42 43 44 45; do
  VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl $L | tail -n 25
done
```

Expected read: per-role `outside_hull` / `in_void` counts and coverage. BROKEN-004 positive iff deck
layers show dominant sparse role with ~zero skin role on what the mesh cross-section shows as roof
(cross-check the same layer's raw contour: open deck with cabin walls only at the front).

Step 2 — per-role bead dump (Sparse vs SolidTop decision + E1-vs-E2 speck attribution):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
for L in 41 42 43 44 45; do
  VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl $L > /tmp/opencode/deck_layer_${L}.tsv 2> /tmp/opencode/deck_layer_${L}.profile.log
done
column -t /tmp/opencode/deck_layer_42.tsv | awk '{print $1}' | sort | uniq -c
```

Expected read: role-code histogram per layer (role table: `crates/tessera-export/src/vir_container.rs` —
3 = skin/solid, 4 = infill). BROKEN-004 positive iff role 4 dominates where role 3 is expected; speck
direction (E1 vs E2 in the tree) comes from which role the isolated beads carry. The stderr profile log
pins `solid_top=… solid_bottom=…` (decision-tree gates A/B) — `dump_layer.rs:18-20` prints it.

Step 3 — 3D segment-vs-mesh check on the same deck layers (are the specks real protrusions/void intrusions?):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl 2>&1 | grep -E 'layer *(4[1-5])\b|SEGMENT-VS-MESH|violation'
```

Expected read: per-layer/per-role violation report restricted to layers 41–45. If this PASSes while
steps 1–2 show sparse deck, the defect is misclassification *within* the mesh (wrong pattern, still inside
the solid) rather than geometry violation — i.e. the `kind_at`/stack half (C/D), not stray extrusion.
If it FAILs on those layers, the specks are physical (E1/E2 or BROKEN-005 overlap) — attach the
per-layer violation lines to the BROKEN-004 ledger entry.

## 4. Handoff notes for the fixing session

1. First check the repro path, not `kind_at`: confirm the deck slice goes through the `lib.rs:803-836`
   two-pass stack fill with empties preserved, `enable_solid_skin_detection == true`, and
   `solid_layers_top >= 4`. The classifier predicates are consistent given correct inputs; all three
   prime suspects (C3 fallback, C2 truncated lookahead, D compressed empties) are input-fidelity issues.
2. Do not "fix" the `default_above` fallback to assume air: its assume-covered behavior pins
   `test_pipeline_solid_skin_detection_cross_layer`. Any change needs that test's contract updated with evidence.
3. Watch the `above.is_empty() → TopSurface` vacuous-true edge (`solid_layers.rs:365`): an actually
   zero-length above slice classifies EVERYTHING solid. Only the `default_above` wrapper (len 1) saves
   the None path today — a caller passing `&[]` directly as above_stack gets the opposite extreme.
4. The CLAIM-030 gate invariant (from the BROKEN-004 ledger entry) is still unimplemented: role 3 ≈ 100%,
   role 4 ≈ 0 on solid layers. These three repro steps produce exactly the numbers that invariant needs.
