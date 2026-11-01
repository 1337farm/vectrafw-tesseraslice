# Benchy deck 41–45 stays sparse — root cause (reads-only, no benchy run)

Date: 2026-11-01. Scope: `supportless, fast prototype, structural` on
`tests/fixtures/3d_benchy.stl`, deck layers 41–45 (0-indexed `dump_layer` ids).
No code changed; no `benchy`/release run. All claims are code citations, not
measurements. Where a stack content is described it is a *code-implied*
prediction ("would contain"), not a measured stack.

## 1. Slicing entry (which `run_*`)

`crates/vectra-cli/examples/audit_print.rs:67` calls

```rust
vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(stl_path, &intent)
```

which funnels through `crates/vectra-cli/src/lib.rs:1126`
`slice_job_from_ingest` → `execute_slicing_pipeline_layers` (`lib.rs:735`).
Per-layer lookahead stacks are built there (`lib.rs:800-836`), then each
printable layer calls
`pipeline.execute_full_layer_with_infill_and_supports(..., LayerInfillSpec {
pattern: Gyroid, density: 0.20, ... })` (`lib.rs:841-851` — hardcoded, see §4).

`dump_layer.rs:17-28` uses the same solver plus
`run_stl_to_vectra_ir_slice_job_streaming` and prints the profile line
`profile: layer_h=... solid_top=... solid_bottom=...` (`dump_layer.rs:18-27`).

## 2. Profile for intent `"supportless, fast prototype, structural"`

`TwoStageIntentSolver::solve` = `parse_gbnf_json` → `solve_stage2_parameters`
(`vectra-cli/src/lib.rs:253-260`, `tessera-slicer/src/intent_solver.rs:413`).

Token mapping (`tessera-slicer/src/slm_gbnf_compiler.rs:95-146`):
initial `(speed, quality, strength, economy, support_free) = (0.5,0.5,0.5,0.5,0.5)`:

- `supportless` → `support_free = 0.85` (`:135-139`),
- `fast` → `speed = 0.85, quality = 0.35` (`:115-121`),
- `prototype` → no rule (ignored),
- `structural` → `strength = 0.75, speed = 0.85-0.10 = 0.75` (`:106-114`).

Result intent ≈ `(0.75, 0.35, 0.75, 0.50, 0.85)`.

`solutions_stage2` (`intent_solver.rs:451-490`) is unconditional on these flags:

- `enable_solid_skin_detection: true` (`:466` — no intent gate),
- `solid_layers_top = (4 + (0.35*2.0) as u8).max(4) = 4` (`:467`),
- `solid_layers_bottom = (3 + (0.35*1.5) as u8).max(3) = 3` (`:468`),
- `infill_pattern = Grid, infill_density = 0.15` (`:478-479`),
- `layer_height_mm = 0.24-0.12*0.35+0.04*0.75 ≈ 0.228` (`:417`),
- `perimeter_count = 3+(0.75*2.0) as u8 = 4` (`:423-424`),
- `enable_brick_stacking = strength(0.75) >= 0.45 = true` (`:415`).

Side effect of this intent: `support_free 0.85 >= 0.80` disables organic
supports (`pipeline.rs:2012` `if ... support_free < 0.80`), as requested by
"supportless". It does not affect the infill branch.

A fast dev-only evidence line (NOT run here; allowed but omitted) would be:

```text
cargo run -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 42 "supportless, fast prototype, structural"
# stderr expected: profile: layer_h=0.228 ... solid_top=4 solid_bottom=3
```

## 3. What `above_stack` actually contains for layer 42

`lib.rs:800-836` builds **positional** stacks, empties preserved:

- `n_top = profile.solid_layers_top` (`:800`), `n_bottom` (`:801`).
- `next_stack[k-1] = all_contours[layer_idx+k].clone()` for `k in 1..=n_top`
  (`:803-812`); past-the-top pushes `Vec::new()` ("air", `:813-816`).
- Comment `:807-811` is explicit: *"Preserve empty planes ... Filtering them
  out shifts indices so above[k] no longer corresponds to layer i+k, hiding air
  gaps under far future geometry ... and turning true TopSurface into
  SparseInternal."*
- `pipeline.next_contours_stack = next_stack` (`:818`),
  `previous_contours_stack` symmetric (`:821-836`, below-mesh = air).

So for this profile (`N_top=4`) layer 42 **would contain**, by code (not by
measurement — no probe was run per the task constraints):

```text
above_stack[0] = all_contours[43], [1] = all_contours[44],
[2] = all_contours[45], [3] = all_contours[46],
```

each either that layer's contour `Vec` or an empty `Vec` if the plane is empty
/ past-the-top. It is **not** compressed/filtered. The single-element
`next_contours = stack.first().cloned()` (`:819`) is only the legacy fallback
input; the classifier uses the full stack (`pipeline.rs:1820-1823`).

Do NOT read this as a measured stack dump: confirming the actual
empty-vs-covered pattern at 43–46 needs the probe in §6.

## 4. Profile flags that could force sparse (ruled out for this intent)

| Flag | Code | Effect if set | Value on this intent |
|---|---|---|---|
| `enable_solid_skin_detection = false` | `pipeline.rs:1814` gate; else-branch `pipeline.rs:1876-1885` | Skips classifier entirely; unconditional `generate_sparse_infill` | `true` → branch taken, not this |
| `solid_layers_top = 0` | `pipeline.rs:1778-1779` `is_top_layer`; `solid_layers.rs:370` `N_top>0` gate; `lib.rs:803` empty `next_stack` → `pipeline.rs:1819-1844` `default_above=[current]` fallback + `fallback_lookahead_used=true` | `kind_at` never solid; lookahead "assume covered" reads sparse by design | `4` → not this |
| `solid_layers_bottom = 0` | `pipeline.rs:1780`, `solid_layers.rs:385-391` | Floors never solid | `3` → not this |
| Sparse pattern/density | Profile `Grid 0.15` (`intent_solver.rs:478-479`) **is overridden** by the hardcoded call-site `LayerInfillSpec { pattern: Gyroid, density: 0.20 }` (`lib.rs:846-850`), destructured at `pipeline.rs:1353-1357` and fed to `generate_sparse_infill` (`pipeline.rs:1866-1874`) and the fallthrough (`:1877-1885`) | Whatever sparse *is* emitted is Gyroid-20%, not Grid-15% | Explains "Grid+20%?" confusion: the 20% comes from `lib.rs`, not the profile |

For this intent detection is ON and `N_top=4`, so neither the
`sparse-fallthrough` (`:1876`) nor the `N_top=0` path can explain decks 41–45.

## 5. Which branch deck layers 41–45 take

`pipeline.rs:1778-1780`:

```rust
let is_top_layer = (layer_index + solid_layers_top) >= total_layers;
let is_bottom_layer = layer_index < solid_layers_bottom;
```

Benchy at `h≈0.228` has `total_layers >> 45+4`, so for `layer_index ∈
{41..45}` both are `false` (conditional on total; exact total needs the probe).
Hence deck layers skip both unconditional skins:

- bottom monotonic (`:1784-1795`) — no,
- top monotonic / `Skin::TopSurface` (`:1796-1813`) — no,

and enter the classifier branch (`:1814`):

```rust
} else if self.profile.enable_solid_skin_detection {   // true here
    ... build_classifier(above_stack, below_stack, layer_index)  // :1853-1854
    ... generate_classified_infill_multilayer_with(...)          // :1855-1862 (scanline, solid_layers.rs:685+)
    ... generate_sparse_infill(Gyroid 20%)                       // :1866-1874
    combine_skin_and_sparse_infill(classified, pattern_beads, &classifier) // :1875 → solid_layers.rs:600-607
} else {
    generate_sparse_infill(...) // :1877-1885 sparse fallthrough — NOT taken
}
```

So the deck takes the **classifier branch**, not the unconditional-skin branch
and not the sparse fallthrough. Staying sparse therefore means the classifier
returned `SparseInternal` for (almost) all sample points, so `classified` is
empty (or edge slivers only) and `combine_skin_and_sparse_infill`
(`solid_layers.rs:600-607`: `skin + mask_solid_regions(sparse)`) returns
masked Gyroid-20% only.

## 6. Ranked causes (most likely first)

### #1 (most likely): interior-deck blindness — outer-contour coverage cannot see a slab over sparse core

`SolidRegionClassifier::kind_at` (`solid_layers.rs:358-402`):

```rust
let is_top_surface = N_top>0 && !above.is_empty() && !above[0].contains(pt); // :370-372
let needs_top = is_top_surface || (1..N_top).any(|k| !above[k].contains(pt)); // :379-381
let needs_bottom = is_bottom_zone || (0..N_bottom).any(|k| below[k].is_empty() || !below[k].contains(pt)); // :385-391
// TopSurface / SolidTop / SolidBottom / else SparseInternal  // :393-401
```

with `LayerCoverage::contains` = any-contour ray-cast hit
(`solid_layers.rs:295-301`, `EdgeIndex::contains` `:168-192`).

This test sees only the **outer boundary polygons** of the layers above/below.
The Benchy deck is an *interior* horizontal slab: the hull below it and the
hull/cabin walls above it share essentially the same outer footprint, so for a
deck-interior sample `pt`, `above[k].contains(pt)` and `below[k].contains(pt)`
stay `true` for all `k` in range even though `pt` is a roof over a hollow /
sparsely-filled hull interior and a floor of the open cockpit. `kind_at` then
falls through to `SparseInternal` (`:400`). The scanline pass
(`generate_classified_infill_multilayer_with`, `:685-847`; per-sample
`classifier.kind_at(pt)` at `:799`, `SparseInternal → None` at `:820`) emits
no skin for those intervals, and `combine_*` (`:600-607`) keeps only the
masked sparse. Observed symptom (role-4-dominated deck, `DS=n/a` or
role4_frac≈1 in `audit_print.rs:231-260`) follows directly.

File proof chain: `pipeline.rs:1814-1875` (branch) +
`solid_layers.rs:370-401` (coverage rule) + `solid_layers.rs:295-301`
(outer-contour `contains`) + `lib.rs:803-818` (stacks are positional, so this
is not a stack-shift artifact).

*Decisive next probe (quoted only — do NOT implement here):* dump per-layer
role counts plus a temporary classifier census on layer 42, e.g.

```rust
// temporary probe in pipeline.rs after line 1854:
// eprintln!("PROBE layer={} above_empty={:?} kinds: top={} stop={} sbot={} sparse={} (N_top={})",
//   layer_index, above_stack.iter().map(|v| v.is_empty()).collect::<Vec<_>>(),
//   n_top_surface, n_solid_top, n_solid_bottom, n_sparse, self.profile.solid_layers_top);
```

and (dev-only, no release):

```text
cargo run -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 42 "supportless, fast prototype, structural"
```

Prediction if #1 is right: `above_empty=[false,false,false,false]`
(positional, covered), `sparse >> solid`, and `dump_layer` shows
`Infill::*≈all, Skin::Solid*≈0` on 41–45 while the cabin roof (last 4 layers)
shows `Skin::*`. If instead `above_empty` shows `true` at `[0]` and kinds are
still all-sparse, #1 is wrong and #2/#3 move up.

### #2 (less likely): scanline sampling drops the solid

Even where `kind_at` says solid, the scanline pass skips chords `<=0.05 mm`
(`:777`), samples at `ds = chord/num_samples` with
`sample_step=(w*0.5).min(0.20).max(0.05)` (`:730,789-790`), and chains with a
`1e-8` dist-sq link test (`:929`). A narrow deck rib between scanlines
(`spacing = width_mm`, `:729,846`) could vanish. This predicts isolated
specks/slivers, not five fully-sparse layers, so it ranks below #1.

### #3 (ruled out in production, kept for completeness): `default_above` fallback

`pipeline.rs:1819-1844`: empty `next_contours_stack` → single `next_contours`
→ `default_above=[current]` ("assume covered ... sparse by design", `:1826-1831`)
+ `fallback_lookahead_used=true` (`:1836-1840`, warned in `lib.rs:861-869`).
`lib.rs:800-836` always supplies indexed stacks (empties preserved), so this
is unreachable on the file path for `N_top=4`; it fires only on direct
unit-test calls or `N_top=0`. A stale `fallback` warning on stderr would
promote this to #1 — its absence demotes it.

### #4 (ruled out by branch, noted): post-pass veto/clip deleting skin

`spawn_bead_if_inside_solid` (`pipeline.rs:972-984`, clearance `0.05`,
`:439`) and `clip_layer_beads_to_solid` (`:1188-1248`) run after infill.
They could erase emitted skin, but they leave role counts showing skin beads
generated-then-removed (visible in `VECTRA_FULL_LAYER_BEADS` dumps), whereas
#1 predicts no skin beads at all. No evidence for this without the probe.

## 7. What this rules out

- Not the unconditional top/bottom path: deck is mid-print, `is_top/bottom`
  false (`pipeline.rs:1778-1780`).
- Not the sparse fallthrough: `enable_solid_skin_detection=true` for this
  intent (`intent_solver.rs:466`), so `:1876-1885` is not taken.
- Not `N_top=0` / detection-off: values are 4/true (see §2).
- Not a compressed/shifted stack: `lib.rs:807-811` preserves positional
  empties by design.
- Not pattern config: Gyroid-20% (`lib.rs:846-850`) only decides what the
  sparse *looks like*, not why no skin is emitted.
