# Audit Tooling Flaws — Deep Audit 2026-10-31 / 2026-11-01

Catalog of logic flaws found in the audit/diagnostic tooling itself while chasing the
missing top/bottom outer-wall bug (fixed in commit `308becc`, `pipeline.rs:1749-1814`).
The slicer bug was real, but every audit gate was also blind to it — for the reasons
below. Date of audit: 2026-10-31 / 2026-11-01. Author: AUTO.

See also: `docs/audit/ROOT_CAUSE_TOP_BOTTOM_WALLS.md` (why the layer-by-layer audit
missed the missing outer wall) and the addendum in
`docs/audit/LAYER_AUDIT_VS_SLICERS.md` (finding F11).

---

## A. `benchmark_runner.rs` (crates/vectra-cli/examples/benchmark_runner.rs)

1. **Coverage was computed as `deposited / (deposited + travel)`** — always ≤ 1, so the
   over-extrusion counters derived from it were always 0. The true mesh cross-section
   area (`true_area`) was computed but never used.
2. **`travel_ratio` mixed units**: filament-consumption mm (extrusion mm) in the
   numerator with path mm (travel mm) in the denominator.
3. **`peak_memory_mb` hardcoded to `0.0`** — never measured (fix: read VmHWM from
   `/proc/self/status`).
4. **Duplicate `write_csv_summary`** — two definitions/writers of the same CSV.
5. **Benchmark models were sliced with a hardcoded in-example profile** instead of the
   production path (`run_automated_slice_to_packets`), so benchmark numbers did not
   represent what ships.
6. (Related) packet lengths are chords `p(0)→p(1)`, not arc length — see F and
   CLAIM-035.

## B. Role codes (`crates/tessera-slicer/src/mesh_slicer.rs`, 2 sites + consumers)

1. **Code 1 mixed outer walls with overhang walls** — `Perimeter::Outer` and overhang
   walls both landed in reserved_pad = 1, so an audit could not tell "the outer wall is
   missing" from "there is an overhang wall".
2. **Unknown roles silently fell through to code 2** (inner wall) — typos/new roles were
   invisible.
3. **Hole/brick walls were merged into code 2** as well.
4. **The doc table in `crates/tessera-export/src/vir_container.rs` disagreed with the
   code** — the documented code table did not match what `mesh_slicer.rs` emitted.
5. **Viewer/agent mismatch**: the viewer mapped overhang → 7 via the `feedforward_flags`
   bit while audit tools read `reserved_pad` → 1, so the viewer legend and the audit
   output disagreed about the same bead.

(Fix: role-code split — overhang→7, hole→11, brick→12, unknown→0; doc table corrected;
viewer mapping aligned. CLAIM-029.)

## C. `statistical_slice_analysis.rs` (crates/vectra-cli/examples/)

1. **Prusa adapter never attached**: the only vs-PrusaSlicer code path used
   `StubPrusaAdapter`, which returns empty data, so every `prusa_*` field was always
   `None` — the "compare against PrusaSlicer" analysis silently compared against
   nothing.
2. **SkinGap guard required `skin_area > 0`**, so a layer with *zero* skin was never
   flagged; and it only checked the bottom 3 layers, so top solid layers were never
   inspected.
3. **No outer-wall invariant anywhere** in this tool (see root-cause doc).
4. **Improvement detectors fired on mere role presence** (false positives): e.g.
   ScarfSeam / BetterWallOrdering / ReducedTravel detectors triggered just because a role
   code existed, not because the geometry improved.
5. Used `IntentVector::new(0.5, ...)` (a generic midpoint intent) instead of the NL
   intent profile actually used for the slice, so "optimal" reference values were
   computed against the wrong intent.

## D. `audit_print.rs` (crates/vectra-cli/examples/)

1. **Per-layer roles printed as raw codes with no assertion or legend** — the reader had
   to know the code table by heart; nothing failed loudly.
2. **Coverage stays ≈ 1.0 even with a missing outer wall**, because skin fills the
   area — coverage is a quantity, not a wall-presence check.
3. **Chord instead of arc length**: packet length `p(0)→p(1)` under-measures curved
   moves (fix: arc length via `eval_position` sampling, CLAIM-035).
4. **Travel includes the inter-layer Z hop** (`.vir` stores no travel moves; audits
   derive travel from packet-to-packet jumps, which include the Z hop).
5. **True-area depth required ALL vertices inside the container** — one vertex outside
   (e.g. adhesion) disqualified the whole layer's true area.
6. **`width = area / h` assumes `area_poly` coefficients a2/a3 are 0** — true today,
   but unasserted.

## E. `audit_layer.rs` / `dump_layer.rs` (crates/vectra-cli/examples/)

1. **`layer_beads` is a bounded sample: first 16 layers + the last printable layer only**
   (`crates/vectra-cli/src/lib.rs` ~line 908) — `audit_layer`/`dump_layer` panic on any
   middle/top layer, so the affected layers (top/bottom solid layers of the boat) were
   not inspectable. (Fix: `VECTRA_FULL_LAYER_BEADS=1`, CLAIM-033.)
2. **`outside_hull` tested against the largest contour only** — multi-island layers
   produced false positives (beads legitimately outside the largest island but inside
   another). (Fix: test vs all depth-0 contours, CLAIM-034.)
3. **`dump_layer` used a different entry point than `audit_print`**, so the two tools
   could disagree about the same layer.

## F. `diag_holes.rs` / `probe_offset.rs` (crates/vectra-cli/examples/)

1. **Parent detection skips boundary-touching contours** — a hole touching the outer
   boundary was not recognized as a child of any island.
2. **Unsampled-layer Z interpolation assumes a constant layer step** — variable layer
   heights break the interpolated Z.
3. **`intrudes()` samples only vertices + segment midpoints** — a bead can cross a
   boundary between samples without being flagged.

---

## Root-cause chain

No real PrusaSlicer artifact in this environment + quantity-only gating (coverage /
extrusion / travel) + coarse role codes (1 mixed outer+overhang, unknown→2) + no
per-layer wall-presence invariant + bounded bead sample (first 16 + last layer) =
**a missing top/bottom outer wall was invisible to every gate.**

Fix committed as `308becc` (`pipeline.rs:1749-1814`). Detection closed by the role-code
split, the per-layer outer-wall invariant with non-zero exit in `audit_print`
(CLAIM-030), full `layer_beads` via `VECTRA_FULL_LAYER_BEADS=1` (CLAIM-033), and a real
G-code adapter in `statistical_slice_analysis` (CLAIM-031).
