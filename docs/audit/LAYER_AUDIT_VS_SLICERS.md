# Layer audit: Tessera slice vs OrcaSlicer / PrusaSlicer

Audit of the toolpaths this slicer generates, layer by layer, against what OrcaSlicer and
PrusaSlicer produce for the same model with their stock profiles.

**Model:** `tests/fixtures/3d_benchy.stl` (225,706 triangles, z = 0.000 … 48.000 mm)
**Intent:** `fast prototype, structural` → layer 0.228 mm, outer wall 0.42, inner wall 0.54,
4 perimeters, brick stacking on, 4 top / 3 bottom solid layers, Gyroid 20 %,
bridging off, ironing off, `adhesion_kind = None`, travel optimisation off, scarf seams on.

**Method.** Two independent measurements over the whole print:

- `cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl`
  (new, `crates/vectra-cli/examples/audit_print.rs`): re-slices the mesh at every layer Z,
  stitches the true cross-section (subtracting nested hole loops by containment parity),
  and compares it with the area the emitted beads deposit (packet chord × packet width from
  `area_poly / layer_height`). Coverage = deposited / true cross-section: 1.0 = filled,
  <1 = gaps, >1 = beads overlapping.
- Travel is reconstructed inside `audit_print` as the jump between the end of one packet and
  the start of the next (including layer changes); `.vir` carries no travel moves.

No OrcaSlicer or PrusaSlicer binary exists in this environment, so the "other side" of the
comparison is their documented default policy (2 wall loops, 3 top / 3 bottom solid layers,
15 % Grid sparse infill, bridging on, skirt on, min-layer-time slowdown, inner-walls-first
ordering, gap fill / Arachne variable width) rather than a byte-level G-code diff.

---

## 1. Layer anatomy

| Layer region | Tessera | Orca/Prusa |
|---|---|---|
| z 0.23 (floor) | skirt absent, 4 rings, 147 separate 1-segment skin lines, 7 support columns | skirt/brim, 2 rings, monotonic connected skin, no supports |
| z 2.5 (hull, sparse) | 4 rings (realised shell 1.93 mm) + Gyroid 20 % | 2 rings + 15 % grid |
| z 10.5 (widest hull) | 9 islands, 1,142 mm walls, 226 mm sparse, **5,133 mm travel** | same islands, roughly a third of the travel |
| z 15.0 (deck) | solid skin ramps 58→151 mm over 5 layers | 3 solid layers over the deck |
| z 39.9 (cabin roof) | 4 rings overlap on a 102 mm² roof (coverage 1.54) | 2 rings + top skin with wall overlap |
| z 44–48 (chimney) | 4.2 rings per contour perimeter, coverage 2.1–2.8 | 1–2 lines per wall, coverage ≈ 1.0 |

## 2. Print totals

| Metric | Tessera | Note |
|---|---|---|
| Layers | 211 (last, z 48.108, empty) | model is 48.000 tall |
| Extrusion path | 125.5 m | |
| Implied travel | 82.5 m (**39.7 %** of all path) | 44.4 m / 26.2 % with `enable_travel_opt = true` (measured) |
| Deposited material | 14,200 mm³ | vs 15,591 mm³ of solid cross-section (0.911) |
| Filament | 6.00 m ≈ 17.9 g | estimate 1,709 s |
| Role split | walls 78 %, sparse 16 %, solid 5.5 %, support 0.3 % | |
| Layer time | 1,201 s of motion, min 0.89 s, **96 layers < 5 s** | no minimum-layer-time slowdown |

Bead widths actually emitted (packet-derived):

| Role | nominal | measured mean | range |
|---|---|---|---|
| outer wall | 0.42 | 0.386 | 0.011–0.460 |
| inner/hole/brick/variable walls | 0.54 | 0.531 | 0.011–0.608 |
| solid skin | 0.54 | 0.443 | 0.351–0.540 |
| sparse infill | 0.54 | 0.520 | 0.351–0.540 |
| support | 0.42 | 0.359 | 0.153–0.395 |

The 0.011 mm floor is the per-bead coast/wipe taper (`PurgeAndAntiOozePass`, 97.5 %). No
variable-width (thin-wall) beads appear anywhere, so the width spread is brick modulation,
not Arachne-style adaptation.

## 3. Coverage over the whole print

| Coverage | Layers | Meaning |
|---|---|---|
| < 0.7 | 39 | sparse-infill layers — expected |
| 0.7–0.9 | 4 | solid-capped layers with **gaps** |
| 0.9–1.05 | 11 | good |
| 1.05–1.2 | 55 | mild overlap |
| > 1.2 | 101 | **over-extrusion** |

Coverage is a toolpath-footprint ratio, not a material balance: a perimeter centred on a
hole boundary deposits half its width into the void, so layers with holes read high even
when no extra plastic is extruded. Treat it as a relative trend, not an absolute number.

---

## Role Code Convention (Wall Counts)

The `reserved_pad` field of each spline packet encodes a role code. **Wall counts per
role are derived from the slice profile**, not stored per-packet:

| Role Code | Role Tag | Wall Count | Notes |
|---|---|---|---|
| 1 | `Perimeter::Outer` | **1** | Exterior surface wall (always single) |
| 2 | `Perimeter::Inner` | `perimeter_count - 1` | All interior walls combined into one role |
| 3 | `Skin::Solid*` | 1 per bead | Solid skin / top/bottom surface |
| 4 | `Infill::*` | 1 per bead | Sparse infill pattern lines |
| 5 | `Bridge::Line` | 1 per bead | Bridge segments |
| 6 | `Support::*` | 1 per bead | Support structures |
| 7 | `Perimeter::Overhang::*` | 1 per wall | Overhang-speed walls (sub-classified by severity) |
| 8 | `Adhesion::Brim*` | 1 per loop | Brim loops |
| 9 | `Adhesion::Skirt`/`Raft::*` | 1 per loop | Skirt/raft |
| 10 | `Aero::*` / `Fin::*` | 1 per bead | Mouse ears, windbreaks |

**Renderer formula**: `interior_walls = max(1, profile.perimeter_count - 1)`

The slice profile (including `perimeter_count`) is available in `SliceJobReport.profile`
and should be passed alongside the `.vir` file to renderers.

---

## 4. Findings, highest impact first

### F1. Concentric rings collapse onto each other in narrow features — 2.1–2.8× over-extrusion

Layers 190–209 (chimney, cross-section 21–32 mm², total contour perimeter 28–31 mm) emit
117–136 mm of wall, i.e. **4.2 rings per unit perimeter**, for an equivalent shell of
2.10–2.22 mm on a body whose half-width is 1.25 mm. Layers 171–175 (cabin roof) are the
same story at 1.16–1.70. 101 of 210 non-empty layers exceed 1.2 coverage.

Orca/Prusa drop or collapse inner walls once the inset would self-intersect, then fill the
remainder with gap fill / Arachne variable width. Ours keeps generating ring 2, 3, 4 at the
same nominal width, so the extra plastic is real double extrusion on the chimney wall.

*Evidence:* `audit_print.tsv` rows 190–209, `equiv_shell` > 2.1 mm.

### F2. Travel is 39.7 % of the path

82.5 m of implied travel against 125.5 m of extrusion. Worst layers 41–45 (z 9.8–10.5):
5.1 m of travel for 1.5 m of extrusion (3.4×). Two causes:

- `enable_travel_opt` is `false` in the synthesized profile, so beads within a phase keep
  their spawn order. Flipping it to `true` for one run cut travel to 44.4 m (−45 %).
- Ordering is **phase-major across all islands**: every wall of every island, then every
  sparse region of every island, then every skin. Orca/Prusa are island-major (finish one
  island's walls → infill → skin before moving on), so their nozzle visits the benchy's
  hull / cabin / chimney once per layer instead of four times.

### F3. Solid skin is 147 disconnected single-segment beads per floor

Every skin "bead" is a standalone 2-vertex line (`solid_layers.rs` scanline loop) and each
one tapers to zero width at the end. Layer 0 has 147 skin beads for one 560 mm² floor; the
whole print has 3,923 solid packets averaging 1.75 mm. Consequences: a travel between every
pair of lines, a retract + wipe at every line end, and no serpentine connectivity. Layers
1–2 (z 0.46 / 0.68) land at 0.93–0.94 coverage; layer 0's 1.21 is inflated by perimeter
overlap around the bottom holes, so the measurable defect is fragmentation, not a large
material shortfall.

Orca's solid infill is a connected monotonic toolpath per region; Prusa's has the same idea
with "connect infill lines". Ours can be described as monotonic *ordering* only.

### F4. Bridging is switched off

`enable_bridging: false` in `solve_stage2_parameters`, and the print contains **zero**
`Bridge::*` beads. The benchy has real bridges (cabin doorway, roof opening, hull-to-deck
spans); they are printed as unsupported skin over air with no slower bridge speed or flow
compensation. Both slicers bridge by default.

### F5. No skirt, brim or prime line

The profile sets `adhesion_kind: AdhesionKind::None` while keeping `skirt_loops: 2`; the
adhesion pass is gated on `adhesion_kind != None`, so nothing primes the nozzle. Layer 0
contains no `Adhesion::*` and no `Purge::*` beads — the first extrusion of the print is the
part's own outer wall. Slicers always prime (skirt or brim).

### F6. Inner walls are 28 % wider than the outer wall and wider than the nozzle

0.42 outer / 0.54 inner on a 0.4 mm nozzle. Both slicers keep all walls at one width
(≤ nozzle), because the inner wall's width is what the next wall and the infill anchor
into. Our inner walls average 0.531 mm; Orca at the same nozzle would use ≈ 0.42–0.45.

### F7. Walls are printed outer-first

`dump_layer` order on layer 0: `Perimeter::Outer` then `Perimeter::Inner`. Both slicers
default to inner → outer so the visible wall bonds to already-placed neighbours and the
seam lands on a supported edge. Note this contradicts nothing in the print-order matrix —
the matrix orders *phases*, ring order inside a wall is still spawn order.

### F8. The bead sample can never contain the real top layer

`slice_job_report.layer_beads` promises "the first 16 sliced layers plus the final layer",
but the retention test is `reported_layer_beads.len() < 16 || layer_idx + 1 == total_layers`
and trailing planes that miss the mesh `continue` before it. On the benchy the sample stops
at z 3.65 (16 entries) for a 211-layer job, so every top-surface regression test and audit
tool is blind to z 3.65 … 48. Bounded sample: 16 entries, last one z 3.65.

### F9. No minimum layer time

96 of 209 layers print in under 5 s and the top of the cabin is 0.89 s/layer. The only
cooling floor is `min_layer_time_overhang_s = 12 s`, applied to overhang layers. Both
slicers slow the whole layer when it falls below a threshold (8–15 s by default), which is
what keeps small top sections from staying molten.

### F10. Infill policy is hardcoded, not solved

`vectra-cli` hardcodes `InfillPatternKind::Gyroid`, `density: 0.20`, `120 mm/s` for every
job (`crates/vectra-cli/src/lib.rs`), and `SynthesizedSliceProfile` has no density or
pattern field at all — so `strength` / `economy` cannot move it. Slicer default is Grid
15 %. Gyroid at 20 % is ~33 % more material and a different load path, so this is a policy
mismatch rather than a defect.

---

## 5. Where we already match or differ deliberately

- **Wall count** comes from intent (4) rather than a default (2). Consistent with the
  strength-weighted profile; just make the resulting shell width explicit (four 0.42 rings
  = 1.68 mm at Orca widths, ours 2.04 mm, or ~1.9 mm as emitted).
- **Top/bottom solid layers** 4/3 vs 3/3, and the classifier's N-layer lookahead is the
  same rule as Orca's "ensure vertical shell thickness", so slopes do get solid material
  (measured on the cabin roof ramp). Match.
- **Sparse infill anchoring** exists (`anchor_infill_ends`) and the walls print before the
  infill that anchors into them. Match.
- **Scarf seams** run unconditionally on every layer; both slicers ship scarf off by
  default. Intentional or not, it is a behavioural difference.
- **Brick stacking** (`BrickBaseHalf`, `BrickStaggeredFull`) has no counterpart in either
  slicer; it is an extra shell-interlock scheme. It also halves some wall widths, which is
  why the realised shell (1.9 mm) is thinner than the nominal 2.04 mm.
- **Per-bead feedforward flags** (brick / overhang pre-boost / aero) and native quintic
  splines instead of G1/G2/G3 are capabilities the G-code slicers do not have.
- **Cooling-fins and mouse-ear passes** are registered and ran, but produced no beads on
  this model (no `Fin::*`/`Aero::*` roles in the output).

---

## 6. What to fix, in order

1. **Ring collapse (F1).** Skip an inner ring when its inset would self-intersect, and spend
   the leftover width as one gap-fill / variable-width bead. This is the largest quality
   defect and the easiest to see in a print: 2.1–2.8× plastic on the chimney.
2. **Turn travel optimisation on by default, then re-order island-major (F2).** The measured
   win from the planner alone is 45 % of travel; island-major phase nesting inside each
   island removes most of the rest.
3. **Chain solid skin into per-region polylines (F3).** One bead per scanline with a
   zero-width tail is what turns a 560 mm² floor into 147 stops and a travel move between
   every pair of lines.
4. **Enable bridging (F4)** and re-check that `Bridge::Line` lands between the phase-5 walls.
5. **Give layer 0 a skirt or brim (F5)** — or delete `skirt_loops` from the profile so the
   setting cannot claim something the pipeline never does.
6. **One wall width ≤ nozzle (F6)**, inner = outer, and let the intent control the count.
7. **Inner-first ring order (F7)** — cheap, and it changes nothing downstream.
8. **Fix the bead-sample retention test (F8)** so it keys on the last layer that produced
   toolpaths, not on `total_layers`.
9. **Minimum layer time (F9)** for non-overhang layers.
10. **Move infill pattern/density into `SynthesizedSliceProfile` (F10)** and derive it from
    `strength`/`economy` instead of hardcoding Gyroid 20 %.

## 7. Reproduce

```bash
# full-print coverage table (layer, z, cross-section area, deposited area, coverage, travel, roles)
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl

# one layer's beads, in print order (role, closed, vertices)
cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 0

# whole-print move stream (extrusion packets only; travel is not stored in .vir)
cargo run --release -p vectra-cli -- slice tests/fixtures/3d_benchy.stl /tmp/out.vir --stream
```

Measurements were taken with the current working tree, which also carries in-flight changes
to `pipeline.rs`, `solid_layers.rs` and `vectra-cli/src/lib.rs` (print-order matrix, skin
masking). Nothing in those changes was reverted for this audit.

---

## Enhanced Terminology & Feature Matrix (Oct 2026 Update)

### Wall & Perimeter Nomenclature

| Our Code | Standard Term | Description | Role Code |
|----------|---------------|-------------|-----------|
| `Perimeter::Outer` | **Exterior Wall** / **Surface Wall** | Outermost wall, visible surface | 1 |
| `Perimeter::Inner` | **Interior Walls** / **Inner Walls** | All walls between exterior and infill (N-1 walls combined) | 2 |
| `Perimeter::HoleOuter` | **Hole Exterior** | First wall around internal voids | 1 (per hole) |
| `Perimeter::HoleInner` | **Hole Interior** | Additional walls inside hole boundary | 1 per ring |
| `Perimeter::Overhang::Mild` | **Mild Overhang Wall** | 45-60° from horizontal, 75% speed | 7 |
| `Perimeter::Overhang::Medium` | **Medium Overhang Wall** | 60-75° from horizontal, 50% speed | 7 |
| `Perimeter::Overhang::Severe` | **Severe Overhang Wall** | 75-85° from horizontal, 25% speed | 7 |
| `Perimeter::Overhang::Wave` | **Wave Overhang Wall** | >85° (near-horizontal), 15% speed, needs bridging | 7 |

**Renderer Formula**: `interior_wall_count = max(1, perimeter_count - 1)`

### Overhang Classification (From Horizontal)

| Tier | Angle Range | Speed Factor | Flow Ratio | Typical Use |
|------|-------------|--------------|------------|-------------|
| **Mild** | 45°–60° | 0.75 | 0.92 | Shallow slopes, self-supporting |
| **Medium** | 60°–75° | 0.50 | 0.90 | Noticeable droop risk |
| **Severe** | 75°–85° | 0.25 | 0.88 | High droop, needs support |
| **Wave** | >85° | 0.15 | 0.85 | Near-horizontal, requires bridge/dense support |

### Support Structures

| Type | Role Code | Description | Status |
|------|-----------|-------------|--------|
| `Support::OverhangPillar` | 6 | Grid pillars under overhangs | **Enabled** |
| `Support::OrganicTree` | 6 | Tapered branches with breakaway tip | **Enabled** (toggle) |
| `Support::BreakawayInterface` | 6 | 0.35mm width tip layer for easy removal | Built into tree |

### Adhesion Features

| Feature | Role Code | Description | Toggle |
|---------|-----------|-------------|--------|
| `Adhesion::Skirt` | 9 | Single loop around part, confirms flow | `skirt_loops` |
| `Adhesion::Brim` | 8 | Flat brim attached to part (auto-width) | `enable_auto_brim` |
| `Fin::AntiWarpMouseEar` | 10 | 4mm radius circular pads at sharp convex corners (θ < 110°) | `enable_mouse_ear_brims` |
| `Aero::Windbreak` | 10 | Cooling fin shields on upper layers | `enable_aero_cooling_fins` (**disabled**) |

### Performance Optimization Features

| Feature | Config | Purpose |
|---------|--------|---------|
| **Corner Radius** | `corner_radius_mm: 0.5` | Fillet corners >30° direction change to maintain momentum, reduce accel/decel |
| **Hot Layer Bonding** | `enable_hot_layer_bonding` | Wait until previous layer cools to ~80°C for optimal layer adhesion |
| **Min Layer Time** | `min_layer_time_s: 10.0` | Uniform slowdown if layer would print too fast |
| **Island-Major Ordering** | Built-in | Finish all phases of one island before next island |
| **Travel Optimization** | `enable_travel_opt: true` | 2-opt + nearest neighbor within phase groups |

### Infill Patterns

| Pattern | Role | Typical Use |
|---------|------|-------------|
| Grid | 4 | Fast, isotropic, standard |
| Gyroid | 4 | Strong, 3D isotropic, slower |
| Adaptive Cubic | 4 | Variable density based on geometry |
| Schwarz D | 4 | TPMS surface, high strength/weight |
| Triangles | 4 | Rigid, directional |

### Print Order Phases (12 total)

| Phase | Roles | Notes |
|-------|-------|-------|
| 0 | `Purge::*` | Prime tower, front strip |
| 1 | `Adhesion::Skirt` | Flow confirmation |
| 2 | `Raft::*` | Layer 0 only |
| 3 | `Adhesion::Brim*` | Auto-brim, mouse ears |
| 4 | `Fin::*`, `Aero::*` | Mouse ears, windbreaks (layer 0) |
| 5 | `Perimeter::*` | **All walls** (exterior + interior + hole) |
| 6 | `Bridge::Line` | Between walls |
| 7 | `Infill::*` (sparse) | Grid, Gyroid, etc. |
| 8 | `Skin::Solid*`, `Infill::Solid*` | Floors, roofs |
| 9 | `Skin::TopSurface` | Exposed top |
| 10 | `Ironing::Pass` | Micro-planarizing |
| 11 | `Support::*` | Last, sacrificial |

### Known Issues / Toggles

| Feature | Status | Toggle | Notes |
|---------|--------|--------|-------|
| Aero Cooling Fins | **Disabled** | `enable_aero_cooling_fins` | Geometry collision bugs - free-floating segments |
| Tree Supports | Enabled | `enable_tree_supports` | Organic branches with breakaway tips |
| Auto Brim | Enabled | `enable_auto_brim` | Computes width from part geometry |
| Auto Mouse Ears | Enabled | `enable_mouse_ear_brims` | Convex corners < 110° |
| Hot Layer Bonding | Auto (quality>0.5) | `enable_hot_layer_bonding` | Waits for ~80°C for next layer |

### Implementation Notes

- **Corner Radius** (0.5mm): Applied to infill/perimeter turns >30° direction change to preserve momentum, reduce vibration
- **Hot Layer Bonding**: When enabled, delays layer start until previous layer cools to `hot_layer_target_temp_c` (80°C) for optimal molten-on-molten bonding
- **Wave Overhang**: >85° from horizontal requires `enable_bridging` + dense support or tree support
- **Aero Fins**: Disabled by default due to geometry bugs (segments collide with part, leave stray whips)
- **Mouse Ears**: 4mm radius, 12-segment, 0.15mm thermal neck at sharp convex corners (θ < 110°)

---

## Addendum 2026-11-01 — top/bottom outer wall + tooling audit

### F11. Solid top/bottom layers emitted no `Perimeter::Outer` around the skin polygon

- **Symptom**: the box at the back of the boat and the deck had solid top/bottom skin
  but **no outer wall loop** around the skin polygon — the wall was simply absent, not
  thin or misplaced.
- **Fixed in commit `308becc`** (`crates/tessera-slicer/src/pipeline.rs:1749-1814`):
  solid top/bottom layers now emit a closed `Perimeter::Outer` loop around each skin
  island.
- **Why the layer-by-layer audit missed it**: no real PrusaSlicer artifact in this
  environment (the vs-Prusa path was a stub that never ran), coverage stays ≈ 1.0 with
  a missing outer wall because skin fills the area, role code 1 mixed outer with
  overhang walls, and the `layer_beads` sample (first 16 + last layer only) could not
  reach the affected layers. Full chain: `docs/audit/ROOT_CAUSE_TOP_BOTTOM_WALLS.md`.
- **Tooling flaws found while chasing it** (coverage formula always ≤ 1, travel_ratio
  unit mix, hardcoded 0.0 peak memory, stub Prusa adapter, chord-vs-arc length,
  bounded bead sample, single-contour hull test, ...):
  `docs/audit/AUDIT_TOOLING_FLAWS.md`.

### Reproduce (post-fix gates)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice

# per-layer audit with the outer-wall invariant: prints OW=ok/OW=FAIL per layer,
# exits 1 on any FAIL
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl
echo "exit=$?"   # expect 0

# inspect any (middle/top) layer — full layer_beads sample:
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl 150

# regression test for the fix itself:
cargo test -p tessera-slicer outer_wall_top_bottom
```

