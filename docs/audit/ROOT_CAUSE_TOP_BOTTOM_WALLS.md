# Root Cause: How Did We Miss the Missing Top/Bottom Outer Wall?

Question: *"How did we miss this if we are testing layer by layer against the
PrusaSlicer output?"* — deep audit 2026-10-31 / 2026-11-01, author AUTO.

The bug: solid top/bottom layers were emitted **without a `Perimeter::Outer` loop around
the skin polygon** (visible as the missing wall in the box at the back of the boat and
on the deck). Fix committed as **`308becc`** (`crates/tessera-slicer/src/pipeline.rs:1749-1814`).

Five independent reasons the layer-by-layer audit did not catch it:

1. **No real PrusaSlicer artifact in this environment.** There is no PrusaSlicer
   binary/artifact here, and the only vs-Prusa code path
   (`statistical_slice_analysis.rs`) was a **stub that never ran** —
   `StubPrusaAdapter` returns empty data, so all `prusa_*` fields were always `None`.
   The "comparison against PrusaSlicer" was silently a comparison against nothing.
2. **Per-layer audit measured quantities, not structure.** `audit_print` measured
   coverage / extrusion / travel per layer. **Coverage stays ≈ 1.0 with a missing outer
   wall because the skin fills the area** — the area is the same whether or not a
   perimeter loop surrounds it.
3. **No assertion that solid top/bottom layers contain a `Perimeter::Outer` loop.**
   Nothing in any gate checked wall *presence*, only amounts.
4. **Role code 1 mixed outer with overhang walls, and unknown roles hid in code 2**
   (`mesh_slicer.rs`, 2 sites) — so "outer wall missing" was indistinguishable from
   "overhang wall present" in the audit output, and the viewer disagreed anyway
   (overhang→7 via `feedforward_flags` vs `reserved_pad`→1).
5. **The `layer_beads` sample could not reach the affected layers.**
   `SliceJobReport.layer_beads` is bounded to the first 16 layers + the last printable
   layer (`crates/vectra-cli/src/lib.rs` ~line 908); `audit_layer`/`dump_layer` panic on
   any other layer, and the top/bottom solid layers of the benchy boat sit outside that
   sample.

## Detection closed by

- **Role-code split** (CLAIM-029): overhang→7, hole→11, brick→12, unknown→0 in
  `mesh_slicer.rs` (both sites), doc table in `vir_container.rs` corrected, viewer
  mapping aligned.
- **Per-layer outer-wall invariant with non-zero exit in `audit_print`** (CLAIM-030):
  every solid top/bottom layer must contain a closed `Perimeter::Outer` loop; the audit
  prints `OW=ok` / `OW=FAIL` per layer and exits `1` on any FAIL.
- **Full `layer_beads` via `VECTRA_FULL_LAYER_BEADS=1`** (CLAIM-033, `lib.rs`), set in
  `audit_layer`/`dump_layer`, so middle/top layers are inspectable.
- **Real G-code adapter in `statistical_slice_analysis`** (CLAIM-031) replacing the
  stub, so `prusa_*` fields are actually populated when a reference G-code is present.

Related tooling flaws (coverage formula, travel_ratio units, stub adapter, bounded
sample, chord-vs-arc length, etc.) are cataloged in
`docs/audit/AUDIT_TOOLING_FLAWS.md`; the slicer-side finding is F11 in
`docs/audit/LAYER_AUDIT_VS_SLICERS.md` (addendum 2026-11-01).
