# BROKEN-001 / BROKEN-002 Triage — Skirt order + skirt silhouette

- **Ledger claims**: `docs/development/CLAIMS_LEDGER.md:555-571` — BROKEN-001 (skirt not first,
  CLAIMED), BROKEN-002 (skirt must be outer silhouette only, CLAIMED).
- **Scope of this file**: read-only triage. No slicing code was modified. No heavy benchy slice
  was run (all repro steps below use small fixtures: `calibration_cube.stl`,
  `generated/hole_test.stl`, `generated/multi_island_test.stl`).
- **Defaults**: `crates/tessera-slicer/src/intent_solver.rs:461-462` —
  `adhesion_kind: AdhesionKind::Skirt, skirt_loops: 2`. So the layer-0 paths below are live
  by default (unless auto-orient flips slender models to brim, `pipeline.rs:2530-2533`).

## 1. Exact code quotes

### 1a. `adhesion.rs` — `generate_skirt` loops over EVERY contour (no outer-only filter)

File: `crates/tessera-slicer/src/adhesion.rs:72-118`:

```rust
/// Generates N concentric skirt loops offset outward from each first-layer contour.
pub fn generate_skirt(
    &self,
    contours: &[PolygonContour2D],
    z_mm: f64,
    layer_height_mm: f64,
    width_mm: f64,
) -> Vec<ExtrusionBeadComponent> {
    let mut beads = Vec::new();
    if self.config.skirt_loops == 0 || contours.is_empty() {
        return beads;
    }

    for contour in contours {
        if contour.vertices.len() < 3 {
            continue;
        }

        for loop_idx in 0..self.config.skirt_loops {
            let offset = self.config.skirt_distance_mm + (loop_idx as f64 + 0.5) * width_mm;
            if let Some(poly) = offset_polygon_contour(contour, offset, 2.0) {
                ...
                beads.push(ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: true,
                    role_tag: "Adhesion::Skirt",
                });
            }
        }
    }

    beads
}
```

Key facts:
- The only skip is `vertices.len() < 3` (`adhesion.rs:86-88`). There is **no**
  `signed_area_mm2 <= 0.0` guard, no nesting-depth check, no hull/union step.
- Every contour in the input slice — outer hulls, holes (CW, negative area), engraved
  letter voids, letter counters — gets `skirt_loops` offset loops of its own.
- Offset primitive: `offset_polygon_contour(contour, +offset, 2.0)` with
  `offset = skirt_distance_mm + (loop + 0.5) * width_mm` (`adhesion.rs:91`).
  Per `polygon_clipper.rs:56-68`, positive offset on a CCW outer contour expands outward
  with miter clamping (`miter_limit_ratio = 2.0`); loops smaller than
  `|A| < 0.01 mm²` are pruned (`polygon_clipper.rs:99-101`).

Contrast — `generate_brim` in the SAME file explicitly excludes holes
(`adhesion.rs:208-214`):

```rust
for contour in contours {
    // Only outer boundary contours (positive signed area) generate external brim loops.
    // Internal hole contours (CW winding, negative signed area) are strictly skipped so
    // internal channels and cavities do not receive offset ghosts.
    if contour.vertices.len() < 3 || contour.signed_area_mm2 <= 0.0 {
        continue;
    }
```

plus an interior-cull (`adhesion.rs:225-231`, `inside_part` skip). The skirt path has
neither. The hole-exclusion pattern the fix needs already exists in-file — it just was
never applied to skirt.

### 1b. `adhesion.rs` — `run_pass` stamps skirt beads with synthetic island ids

File: `crates/tessera-slicer/src/adhesion.rs:434-458` (abridged):

```rust
let count = beads.len();
for (idx, bead) in beads.into_iter().enumerate() {
    let meta = PerimeterLoopComponent {
        island_id: 90_000 + idx as u32,
        layer_index: 0,
        concentric_ring_index: 255,
        ...
    };
    world.spawn_perimeter(meta, bead);
}
```

Part walls get `island_id = island_idx` (`pipeline.rs:949`, small ints). Skirt beads live
in island namespace `90000+`. This matters for §2: the production emission loop groups by
`island_id` first.

### 1c. `pipeline.rs` — layer-0 adhesion call site passes RAW contours

File: `crates/tessera-slicer/src/pipeline.rs:1280-1312`:

```rust
// First-layer bed adhesion (Skirt / Brim / Raft) with Auto-Brim fallback (air.md Section 2.3)
if layer_index == 0 && self.profile.adhesion_kind != AdhesionKind::None {
    ...
    let adhesion_cfg = AdhesionConfig {
        kind: self.profile.adhesion_kind,
        skirt_loops: self.profile.skirt_loops as usize,
        brim_loops: eff_brim_loops,
        ..AdhesionConfig::new_default()
    };
    let adhesion_pass = AdhesionPass::new(adhesion_cfg);
    adhesion_pass.run_pass(
        &mut self.world,
        contours,          // <-- raw layer-0 slice contours: outers + holes + voids
        z_mm,
        h_mm,
        self.profile.outer_wall_width_mm as f64,
    );
}
```

No hull/union, no outer-only filtering between the slice output and `run_pass`. So the
silhouette source for skirt is **the full raw contour list** — §3's geometry defect is
decided here as much as in `generate_skirt`.

### 1d. `pipeline.rs` — rank says skirt is phase 1 (correct)

File: `crates/tessera-slicer/src/pipeline.rs:663-665, 687-696`:

```rust
pub const PRINT_ORDER_PHASES: usize = 12;

pub fn print_order_rank(role_tag: &str) -> u8 {
    if role_tag.starts_with("Purge::") {
        0
    } else if role_tag.starts_with("Adhesion::Skirt") {
        1
    } else if role_tag.starts_with("Raft::") {
        2
    } else if role_tag.starts_with("Adhesion::Brim") {
        3
    ...
```

Doc table (`pipeline.rs:671-676`): phase 1 = `Adhesion::Skirt`, "confirms flow before
anything touches the part footprint"; only `Purge::*` (phase 0) precedes it. Pinned by
`test_print_order_matrix_assigns_every_role_a_phase` (`pipeline.rs:3258-3286`) and
`test_print_order_per_scenario` (`pipeline.rs:3290-3319`, "layer 0: skirt -> raft ->
brim -> pads -> walls -> floor"). **The rank value itself is not the bug.**

### 1e. `pipeline.rs` — TWO emission loops; only one honours the rank globally

Path A — `execute_passes_and_compile_layer` (`pipeline.rs:1055-1077`, non-travel-opt
branch; the travel-opt branch at `1028-1054` is likewise flat):

```rust
let mut groups: [Vec<EntityId>; 12] = [const { Vec::new() }; 12];
for id in layer_entities {
    if let Some(bead) = self.world.beads.get(&id) {
        groups[print_order_rank(bead.role_tag) as usize].push(id);
    }
}
for id in groups.into_iter().flatten() {
```

Flat phase-major: all phase-1 beads emit before any phase-5 bead. Correct global order.

Path B — `execute_full_layer_with_infill_and_supports`, the PRODUCTION path
(`pipeline.rs:2048-2112`, travel-opt branch; non-travel-opt at `2118-2178` is the same
shape):

```rust
// Island-major ordering: group by island_id, then by print-order phase.
use alloc::collections::BTreeMap;
let mut island_phase_groups: BTreeMap<u32, Vec<Vec<ExtrusionBeadComponent>>> = BTreeMap::new();
for id in &layer_entities {
    if let Some(bead) = self.world.beads.get(id) {
        if let Some(meta) = self.world.perimeters.get(id) {
            let island = meta.island_id;
            let phase = print_order_rank(bead.role_tag) as usize;
            ...
            entry[phase].push(bead.clone());
        }
    }
}
// centroid sort of island visit order (pipeline.rs:2065-2086) ...
for island in island_order {
    if let Some(phases) = island_phase_groups.get(&island) {
        for phase in 0..PRINT_ORDER_PHASES {
```

with the intent stated at `pipeline.rs:2114-2116`:

```rust
// Without travel planning, use island-major ordering: finish all phases of one island
// before moving to the next. This respects the print-order matrix within each island
// and reduces travel between islands.
```

"Within each island" is the tell: phases are honoured **per island**, not globally.
Skirt (island `90000+`, phase 1) is ordered only against the other phases of island
`90000+` — i.e. against itself. If any part island's centroid sorts before the skirt
island's centroid, that island's walls (phase 5), bridges, infill and skin all emit
BEFORE the skirt.

### 1f. Existing test pins presence, not order

File: `crates/tessera-slicer/src/lib.rs:1467-1495`
(`test_pipeline_adhesion_skirt_and_brim_modes`): slices one square through
`execute_full_layer_with_infill_and_supports` and asserts
`.any(|b| b.role_tag == "Adhesion::Skirt")`. Presence-only — a skirt emitted dead last
still passes. No test asserts first-packet role on layer 0 of the production path.

## 2. Emission order vs print-order rank (BROKEN-001)

| Question | Answer | Proof |
|---|---|---|
| Is the rank wrong? | No. Skirt = 1, second only to purge. | `pipeline.rs:690-691`, pinned by tests at `3258-3319` |
| Is spawn order wrong? | Benign. Adhesion spawns before perimeters on layer 0. | `pipeline.rs:1281-1312` runs before §1 (perimeter gen at `1316+`) |
| Is EMISSION order wrong? | Yes, on the production path. Island-major loop defeats the global phase order. | `pipeline.rs:2052-2064` grouping + `2088-2112` island-outer loop + `2114-2116` comment |
| Why does the centroid sort not save it? | Skirt centroid ≈ part centroid (outward offset of the same shape); `((x*1000) as i64, ...)` ordering between them is incidental, and multi-island boards interleave arbitrarily. | `pipeline.rs:2066-2086`; skirt islands `90000+` vs part islands `0..N` (`adhesion.rs:449`, `pipeline.rs:949`) |
| Which roles can jump the skirt? | Any phase 2–11 bead on an earlier-visited island (raft, brim, fins, ALL walls, bridges, infill, skin, ironing, support). | Phase table `pipeline.rs:671-684` |

**Verdict BROKEN-001: ORDERING defect, not a rank defect.** The rank table is correct;
the fix belongs in the emission loop of `execute_full_layer_with_infill_and_supports`
(`pipeline.rs:2048-2178`): layer-0 adhesion phases (1–4, or at minimum skirt phase 1)
must be drained globally before the island-major loop, or the island loop must be
phase-major at least for phases < 5. File:line proof of the defect site:
`pipeline.rs:2088-2090` (`for island ... { ... for phase ...`).

## 3. Silhouette source (BROKEN-002)

The skirt silhouette source is **the raw layer-0 contour list, offset per contour**:

1. Call site passes `contours` unfiltered (`pipeline.rs:1305-1311`, see §1c).
2. `generate_skirt` offsets EACH contour independently (`adhesion.rs:85-92`, see §1a):
   `skirt_distance_mm + (loop + 0.5) * width_mm` outward per contour.

Required behaviour (ledger `CLAIMS_LEDGER.md:564-570`): "compute the union outer hull of
ALL bottom-layer contours (all models on the board), offset outward once by the skirt
distance (tightness), emit only that silhouette as adhesion; assert zero intersection
with any bottom-layer toolpath via `audit_layer` void/outside checks."

Three concrete consequences of the current source, each observable with the repro steps
in §4:

- (a) **Inner-feature outlines**: on `hole_test.stl` (or any layer-0 plane with holes /
  engraved voids), hole/void contours each receive `skirt_loops` offset loops. These are
  outlines of *inner* features — explicitly forbidden ("never inner-feature outlines").
  The brim path in the same file already encodes the correct exclusion
  (`adhesion.rs:208-214`); skirt lacks it.
- (b) **One outline per island, not one tight board outline**: on
  `multi_island_test.stl`, each island gets its own `skirt_loops` loops. Adjacent
  islands get redundant facing loops instead of a single union-hull outline, and loop
  count scales as `islands × skirt_loops` rather than `skirt_loops`.
- (c) **Uncontrolled relation to bottom-layer toolpaths**: no intersection/void check
  exists on the skirt path (contrast `clip_layer_beads_to_solid`, `pipeline.rs:1091-1151`,
  which deliberately skips `Adhesion::` beads at `1115-1122`). A hole-contour offset
  loop expands into surrounding solid where walls/skin print — the "intersects the
  bottom layer" half of the report.

**Verdict BROKEN-002: GEOMETRY defect (silhouette source), not ordering.** Fix belongs
in `adhesion.rs:72-118` (+ call site `pipeline.rs:1305-1311`): build the union outer
hull of all depth-0 contours first (reuse `classify_contour_nesting`,
`pipeline.rs:67-126`, or the `outer_contours` depth-0 logic already in
`audit_layer.rs:101-120`), offset the hull once, emit `skirt_loops` loops of the hull
only. File:line proof of the defect: `adhesion.rs:85-92` (per-contour loop with no
outer-only guard) fed by `pipeline.rs:1307` (`contours` passed raw).

## 4. Reproduction steps (small fixtures only — no benchy)

`dump_layer`/`audit_layer` self-set `VECTRA_FULL_LAYER_BEADS=1` (`dump_layer.rs:7`,
`audit_layer.rs:21`); the variable is quoted explicitly anyway per CLAIM-033 convention.
Default intent yields `adhesion_kind=Skirt, skirt_loops=2` (`intent_solver.rs:461-462`);
if auto-orient flips a fixture to brim, force skirt with a low-flat intent or check the
stderr `profile:` line (`dump_layer.rs:18-20`).

Step 1 — order + role counts on layer 0 (BROKEN-001; single square footprint):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/calibration_cube.stl 0 > /tmp/opencode/skirt_cube0.tsv 2> /tmp/opencode/skirt_cube0.profile.log
awk -F'\t' '{print $1"\t"$2}' /tmp/opencode/skirt_cube0.tsv | head -n 8
awk -F'\t' '{print $2}' /tmp/opencode/skirt_cube0.tsv | sort | uniq -c
```

Expected read: BROKEN-001 positive iff the first emitted bead rows are NOT
`Adhesion::Skirt` (e.g. `Perimeter::Outer` / `Skin::SolidBottom` rows precede the first
`Adhesion::Skirt` row) — the island-major loop (§1e) emitting a part island before
island `90000+`. Counts also pin `Adhesion::Skirt == skirt_loops (2)`.

Step 2 — inner-feature outlines (BROKEN-002a; layer-0 plane WITH a hole):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/generated/hole_test.stl 0 > /tmp/opencode/skirt_hole0.tsv 2> /tmp/opencode/skirt_hole0.profile.log
awk -F'\t' '$2=="Adhesion::Skirt"' /tmp/opencode/skirt_hole0.tsv | wc -l
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/generated/hole_test.stl 0 | tail -n 25
```

Expected read: BROKEN-002a positive iff skirt-bead count is a multiple of the contour
count (`islands + holes`, not `skirt_loops` alone — dump the `contour …` header lines
from `audit_layer` to count depth-1 hole contours), and iff `audit_layer` reports
`Adhesion::Skirt` midpoints `in_void` (hole-outline loops sit over void/air) — the
`support_audit`-style parity check (`support_audit.rs:64-80` samples bead midpoints
against slice parity; here applied to skirt roles via `audit_layer`'s per-role
`outside_hull`/`in_void` table). Outer-silhouette-only skirt must show zero
`in_void`.

Step 3 — multi-island board outline (BROKEN-002b; one tight hull vs N outlines):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/generated/multi_island_test.stl 0 > /tmp/opencode/skirt_multi0.tsv 2> /tmp/opencode/skirt_multi0.profile.log
awk -F'\t' '$2=="Adhesion::Skirt"' /tmp/opencode/skirt_multi0.tsv | wc -l
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/generated/multi_island_test.stl 0 | grep -E 'contour|outside_hull|in_void|Adhesion::Skirt'
```

Expected read: BROKEN-002b positive iff skirt-bead count equals
`(#depth-0 islands) × skirt_loops` (per-island outlines — read island count from the
`contour … depth_all=0` lines) instead of `skirt_loops` (one hull), and iff facing
loops between neighbouring islands appear in the TSV vertex ranges. The fix target is
exactly `skirt_loops` beads total, tracing one union hull.

## 5. Handoff notes for the fixing session

1. BROKEN-001 and BROKEN-002 are independent defects in different files — safe to fix
   in either order or in parallel: ordering = `pipeline.rs:2088-2112` (drain phases 1–4
   globally before the island loop); geometry = `adhesion.rs:85-92` + caller
   `pipeline.rs:1305-1311` (hull-of-depth-0 first, offset once).
2. Do NOT "fix" BROKEN-001 by changing `print_order_rank`: the rank is correct and
   pinned by `test_print_order_matrix_assigns_every_role_a_phase` and
   `test_print_order_per_scenario`. Changing rank 1 would break the contract tests and
   leave the island-major loop wrong for every other phase pair.
3. Do NOT fix BROKEN-002 by filtering on winding sign alone at the call site: nested
   solid islands (letter counters, depth 2) have positive area but are NOT outer
   silhouette either. Use the nesting-depth machinery (`classify_contour_nesting`,
   `pipeline.rs:67-126`; depth 0 = outer) or the `audit_layer.rs:101-120`
   all-vertices-inside test — both already exist.
4. After fixing, the three §4 steps are the gate: step 1 first-row role must be
   `Purge::*`/`Adhesion::Skirt`; step 2 skirt count must equal `skirt_loops` with zero
   `in_void`; step 3 skirt count must equal `skirt_loops` with one hull. Consider
   extending `test_pipeline_adhesion_skirt_and_brim_modes` (`lib.rs:1467-1495`) from
   presence to first-emission order, and adding a hole-contour skirt test asserting
   zero `Adhesion::Skirt` beads over void parity.
