# Deck skin-vs-pattern triage: why +293 mm skin AND +182 mm sparse (read-only)

## Scope / method

Read-only triage (no code changes, no benchy run). Line numbers below are as
read 2026-11-01; the brief's pins drifted (`combine_*` is in
`solid_layers.rs`, not `infill_patterns.rs`; the pipeline call is at
`pipeline.rs:1875`, not `1724-1739`).

Role vocabulary (audit DS rule, `crates/vectra-cli/examples/layer_proof_audit.rs:80-91`):
n3 = `Skin::*` / `Infill::Solid*` / `Ironing::*`; n4 = `Infill::*` except
`Infill::Solid*`.

## 1. Masking flow: who clips whom

Order is **pattern over full `infill_poly` first, mask second, skin first**:

1. `pipeline.rs:1866-1875` — pattern beads are generated over the **full**
   `infill_poly`, NOT over the sparse core only:
   ```rust
   // pipeline.rs:1863-1875
   // The pattern generator owns the sparse core; clip it to the
   // classifier even if the skin scanline pass happened to miss a
   // narrow solid patch and emitted no beads.
   let pattern_beads = MultiPatternInfillGenerator::generate_sparse_infill(
       infill_pattern,
       &infill_poly,   // <-- full inset polygon, unmasked at this point
       ...
   );
   combine_skin_and_sparse_infill(classified, pattern_beads, &classifier)
   ```
2. `solid_layers.rs:622-629` — the combine step is skin + **masked** sparse
   (masking, not union):
   ```rust
   // solid_layers.rs:618-629
   /// Combines generated skin beads with sparse pattern beads clipped to the region
   /// classifier. The mask is applied even when the skin scanline pass emitted none:
   /// sparse infill must never fill a classified solid region simply because a narrow
   /// solid patch fell between skin scanlines.
   pub fn combine_skin_and_sparse_infill(
       mut skin_beads: Vec<ExtrusionBeadComponent>,
       sparse_beads: Vec<ExtrusionBeadComponent>,
       classifier: &SolidRegionClassifier<'_>,
   ) -> Vec<ExtrusionBeadComponent> {
       skin_beads.extend(mask_solid_regions(sparse_beads, classifier));
       skin_beads
   }
   ```
3. `solid_layers.rs:472-475` + `499-521` + `604-612` — `mask_solid_regions`
   splits every sparse segment at **exact** above/below contour intersections
   and keeps only classified-sparse sub-intervals (role_tag preserved, so a
   surviving fragment still counts as n4):
   ```rust
   // solid_layers.rs:431-434 (sparse_intervals doc) + 458-463 (keep rule)
   /// Appends the sparse intervals of a segment after splitting it at every
   /// relevant contour boundary. Classification is constant between consecutive
   /// edge intersections, so midpoint classification of those intervals cannot
   /// skip a narrow solid feature.
   ...
   if !self.is_solid(midpoint) {
       intervals.push((t0, t1));
   }
   // solid_layers.rs:514-521 — fully-solid intervals are dropped, breaking the run
   if intervals.is_empty() { ... continue; }
   ```
4. Single source of truth: `SolidRegionClassifier::kind_at`
   (`solid_layers.rs:380-424`) is used by **both** the skin scanline pass
   (`solid_layers.rs:821: let sample_kind = classifier.kind_at(pt);`) and the
   mask (`solid_layers.rs:460: if !self.is_solid(midpoint)` via
   `solid_layers.rs:427-429: kind_at(pt) != SparseInternal`). The classifier is
   built once and shared (`solid_layers.rs:661-676 build_classifier`,
   doc at `705-706`: "reusing a classifier ... so the same regions can also
   mask pattern infill").
5. Coverage basis: the classifier's above/below stacks are **full hull
   contours**, not the inset infill polygon — `pipeline.rs:2828`
   (`let contours = all_contours[layer_idx].clone()`), stacked at
   `pipeline.rs:2832-2842` / `2843-2853` (empties preserved as air). The beads
   live in the inset `effective_infill_poly` (`pipeline.rs:1541-1553`: innermost
   perimeter or contour clone). `contains_solid` itself is depth-parity over
   those hulls (`solid_layers.rs:310-323`), so holes/voids (cockpit) read as air.
6. Scanline drop points where skin emits nothing for solid (`solid_layers.rs`):
   `799-800` (`chord_len <= 0.05 → continue`), `806-808`
   (`!point_in_polygon → continue`), `835` (`sub_chord >= 0.05` gate),
   `842` (`SparseInternal => None`, i.e. sparse emits nothing from the skin
   pass — "the sparse core is classified but not filled", `solid_layers.rs:11-12`).

Net: **skin owns solid, pattern owns everything-then-mask-keeps-core**.
There is no code path in the `enable_solid_skin_detection` branch that emits
pattern unmasked; the only unmasked-pattern path is the detection-disabled
`else` at `pipeline.rs:1876-1886`, and the top/bottom branches
(`pipeline.rs:1784-1813`) emit skin only, never skin+sparse.

## 2. Why n4 rose alongside n3 — candidates (strongest last)

**C1. Unmasked pattern (union instead of mask). RULED OUT by reading.**
`pipeline.rs:1875` always funnels through `mask_solid_regions`
(`solid_layers.rs:627`), which drops solid intervals (`514-521`) and rebuilds
only sparse runs (`604-612`, `role_tag: bead.role_tag` preserved). Double-fill
would additionally need a skin+sparse co-emit; top/bottom branches emit skin
only (`1784-1813`), the disabled-detection branch emits sparse only
(`1876-1886`). If detection were off on deck layers the signature would be
n3≈0 + n4 high — the opposite of observed. Pin: `solid_layers.rs:622-629`,
`pipeline.rs:1875`.

**C2. Scanline miss + pattern backfill. RULED OUT as an n4-rise mechanism;
predicts a GAP, not sparse.** A narrow solid patch can fall between skin
scanlines (drops at `solid_layers.rs:799-800`, `806-808`, `835`) so skin emits
nothing there — but the mask still blocks pattern there by design
(`solid_layers.rs:618-621` doc quote in §1; mask splits at exact intersections
`435-464`, no sampling, so the mask is strictly finer than the scanline's
`sample_step_mm`-quantised sampling at `solid_layers.rs:752`). Skin-miss
region ⇒ neither skin nor sparse ⇒ phantom/underfill in audit, never +182 mm
sparse. If layer 42 shows phantoms co-located with skin gaps, C2 is the gap
explainer, not the sparse explainer. Pins: `solid_layers.rs:799-800`,
`835`, `842`, `618-621`, `752`.

**C3. Mask boundary built from outer contours, beads clipped to inset poly —
boundary-disagreement fringe (WEAK for +length, STRONG for +bead-count).**
Classifier coverage comes from full hulls (`pipeline.rs:2828-2842`) while
`kind_at` is evaluated at inset-poly points; near cabin/deck walls the
solid/sparse boundary in full-hull space sits up to ~perimeter-widths away
from the inset-poly edge, and the above/below hulls shift every layer on
slopes. Two sub-effects:
  (a) bead-count inflation: n4 in `layer_proof_audit.rs:289-296` counts
      **beads, not mm** (`n4 += 1` per bead). Every new solid island the mask
      cuts through a sparse line splits one bead into ≥2 fragments
      (`solid_layers.rs:604-612`), so n4-beads can rise while sparse mm falls.
      This explains a count rise but **not** a +182 mm length rise.
  (b) fringe reclassification: points whose coverage flips between layers
      (roof lookahead `solid_layers.rs:392-404`, floor lookbehind `406-413`)
      change mask side without the skin scanline necessarily emitting there
      (C2 drops). Net length effect should be ~zero-sum skin↔sparse, so C3
      alone does not predict skin AND sparse both up in mm.
  Pins: `pipeline.rs:2828-2842` vs `1541-1553`, `solid_layers.rs:310-323`,
  `604-612`, `layer_proof_audit.rs:289-296`.

**C4. Expanded solid classification from the `kind_at` gate fix (BEST FIT for
+n3; n4 rise needs the probe).** `kind_at` gate 1
(`solid_layers.rs:392-394`: `!self.above.is_empty() &&
!self.above[0].contains_solid(pt)`) deliberately classifies "air at i+1,
geometry at i+2..i+N" as solid — the comment at `380-386` says the old
`!above[0].is_empty()` guard misclassified exactly this as `SparseInternal`.
Any deck-adjacent region matching that profile flipped sparse→solid, adding
skin mm (+293 mm) and *removing* sparse mm on those layers. For sparse mm to
still net +182 mm, one of these must hold: (i) the deck layer set being
summed grew (more layers classified solid ⇒ more layers carry both roles);
(ii) previously-gapped true-sparse (C2 gaps from before the mask-hardening at
`618-621`) now fills with pattern where the mask says sparse; or (iii) a
profile change (solid N_top/N_bottom, infill density ⇒ `spacing_mm =
width/density` at `infill_patterns.rs:541-542`, pattern kind) moved both
lengths independently of the mask. The probe below separates (i)/(ii)/(iii)
in one run. Pins: `solid_layers.rs:380-404`, `406-413`,
`infill_patterns.rs:541-542`, `pipeline.rs:1815-1818` (N_top/N_bottom feed).

## 3. Decisive probe (do NOT implement — quote only)

Run the existing per-layer dump on the deck layer and census lengths per role
(mm, not bead counts), which separates bead-split inflation (C3a) from true
length growth (C4) and locates gaps (C2):

```sh
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 42 > /tmp/opencode/layer42.tsv
awk -F'\t' '{role[$2]+=1} END {for (r in role) print r, role[r]}' /tmp/opencode/layer42.tsv
```

`dump_layer.rs:36-44` already prints the per-role bead census to stderr; the
quoted *temporary* diagnostic (to be added only when executing the probe, then
reverted) extends that loop to lengths so mm-deltas are attributable:

```rust
// QUOTE ONLY — temporary census, do not commit:
// inside dump_layer.rs after `for lb in &r.layer_beads {`, when lb.layer_index == want:
let mut len_by_role: std::collections::BTreeMap<&str, f64> = Default::default();
for b in &lb.beads {
    let mut l = 0.0;
    for w in b.vertices.windows(2) {
        let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
        l += (dx * dx + dy * dy).sqrt();
    }
    *len_by_role.entry(b.role_tag).or_default() += l;
}
eprintln!("LENGTHS layer {}: {:?}", lb.layer_index, len_by_role);
```

Verdict rule: if `Skin::*` mm ↑ and `Infill::*` mm ↓ on layer 42 → C4(i)
(layer-set/sum effect) or C3a (count-only n4 inflation) — recheck whether the
+182 mm came from bead counts vs summed layers. If both roles' mm ↑ on the
same layer → C4(ii)/(iii): diff `solid_layers_top/bottom`, `infill_density`,
pattern kind in the resolving profile, then check for C2 phantoms via
`layer_proof_audit`. If solid-classified xy carries sparse beads → mask
bypass, reopen C1 with the producing branch.
