# BROKEN-005 Fix Sketch — Generating-Pass Guard (design only, no code changed)

- **Parent triage**: `docs/audit/BROKEN-005_STRAY_TRIAGE.md` (read-only triage, no code modified).
- **Ledger**: `docs/development/CLAIMS_LEDGER.md:591-598` — BROKEN-005 (CLAIMED, broken — pending fix):
  "Fix at the generating pass, not by clipping after the fact."
- **Scope of this file**: design sketch only. No slicing code was modified.

## 1. Why `clip_layer_beads_to_solid` is post-hoc

Definition: `crates/tessera-slicer/src/pipeline.rs:1088-1151` (`clip_layer_beads_to_solid`).
Call site: `pipeline.rs:2033-2035`, after the ironing pass (2015-2031), before DAG sort / spline encoding (2037+):

```rust
// Clamp every extrusion path to the actual solid cross-section before DAG
// ordering and spline encoding.
self.clip_layer_beads_to_solid(layer_index, contours, &depths);
```

Role filter (`pipeline.rs:1115-1124`): only `Perimeter::` / `Infill::` / `Skin::` /
`Ironing::` beads are dispatched to `clip_bead_with_region`; everything else
passes through untouched. Split survivors beyond the first fragment are
re-spawned (`pipeline.rs:1145-1148`, `spawn_perimeter(meta.clone(), piece)`),
converting closed loops into open polylines (`is_closed_loop: false`,
`pipeline.rs:623-631`).

Passes that emit **before** the clip (so the clip only trims what they already
generated, never prevents generation):

| Pass | Emission site(s) |
|---|---|
| Multi-wall concentric perimeters + hole walls | `pipeline.rs:1634` (`spawn_perimeter`, bead built 1492-1520, fuzzy-skin mutated 1623-1632 just before spawn) |
| Skin-wall gap fill (`skin_perimeters`) | `pipeline.rs:1810` |
| Infill / skin infill (`anchor_infill_ends` at 1831-1834 stretches ends, then spawn) | `pipeline.rs:1836-1844` |
| Variable-width medial-axis fill | `pipeline.rs:1860-1869` (already guarded for voids at 1854-1859: skips `signed_area < 0` / odd depth) |
| Overhang supports / organic trees | `pipeline.rs:1890` + `generate_organic_tree_support_branches` (writes into `world` directly, 1893-1900) |
| Void bridging | `pipeline.rs:1929-1937` |
| Cooling fins (`CoolingFinPass::ad5m_default`, run 1961-1969), brick stacking (1943-1948), scarf seam (1974-1976), purge/coasting (2012-2013), ironing (2019-2028, spawn at 2028) | all before clip at 2035 |

Consequence (per triage §3): a pass that emits a wrong loop (wall offset folded
into a void, fuzzy-skin jitter across a boundary, anchor overshoot past the
inner wall, medial bead on a mis-classified contour) is already in `world`
before the clip runs. The clip hides the symptom for 4 roles only; `Adhesion /
Support / Bridge / Fin` beads skip it by design, and `Perimeter::Hole`
centerlines on the void contour are deliberately preserved by the 0.02 mm
`near_void_boundary` band (`pipeline.rs:188-190, 386-400`, `honour_band` only
for `Perimeter::Hole`, `pipeline.rs:574`). A stray shorter than the band, or
filed under an exempt role, survives untouched.

## 2. Minimal generating-pass guard sketch (validate BEFORE `spawn_perimeter`)

Place one shared gate at every emission site listed above — i.e. check the
candidate `ExtrusionBeadComponent` **before** `world.spawn_perimeter(meta, bead)`
is called — rather than repairing `world` afterwards. Sketch (pseudocode, not
wired in):

```rust
/// Returns true if the bead may be spawned. Pure predicate: no world mutation.
fn bead_inside_solid(
    bead: &ExtrusionBeadComponent,
    region: &SolidRegion,          // same SolidRegion::with_nesting(contours, depths) the clip uses
    boundary_clearance_mm: f64,    // e.g. 0.05 — mirrors audit_layer.rs:141-147 guard
) -> bool {
    if is_exempt_role(bead.role_tag) { return true; }  // §2a below
    for (a, b) in bead.vertices.iter().tuple_windows() {
        let mx = 0.5 * (a.x + b.x);
        let my = 0.5 * (a.y + b.y);
        // (i) boundary clearance: skip parity test inside the guard band —
        // parity is undefined there (audit_layer.rs:141-147). Count the
        // segment as PASS (do not veto the bead on this sample alone).
        if min_dist_sq_to_polygon_boundary(mx, my, region.contours) < clearance² {
            continue;
        }
        // (ii) midpoint parity: even depth == void → veto.
        let depth = region.contours.iter()
            .filter(|c| point_in_polygon_vertices(mx, my, &c.vertices)).count();
        if depth % 2 == 0 { return false; }   // whole-bead veto (strict variant)
    }
    true
}
// call-site pattern (perimeter site shown; repeat at 1810 / 1844 / 1869 /
// 1890 / 1937 / 2028, and inside passes that write world directly):
// let region = SolidRegion::with_nesting(contours, &depths);
// if bead_inside_solid(&bead, &region, 0.05) { self.world.spawn_perimeter(meta, bead); }
// else { record_reclaim(...); /* drop, optionally count per role for audit */ }
```

Notes:

- Reuses the exact parity + boundary-distance primitives the detectors and the
  clip already use (`point_in_polygon_vertices`,
  `min_dist_sq_to_polygon_boundary`, `SolidRegion::with_nesting`), so the
  generating pass, the clip net, and `audit_layer` agree on what "inside" means.
- Cost: one midpoint probe per segment, same order as `audit_layer` (one sample
  per segment); no 2^7 subdivision tree, no mesh ray cast.
- The veto decision (drop whole bead vs trim) is the §3 choice; this section
  sketches the strict whole-bead veto, the simplest first step.

### 2a. Role exemptions (must bypass the veto)

Mirror the two existing gates: the clip filter (`pipeline.rs:1115-1124`) plus
the 3D-audit gate (`audit_segments_vs_mesh.rs:138-143`, `is_model_role`):

```rust
fn is_exempt_role(role: &str) -> bool {
    role.starts_with("Adhesion::")   // skirt/brim/raft print outside the solid by design
        || role.starts_with("Support::") // pillars/trees stand in air under overhangs
        || role.starts_with("Bridge::")  // spans voids by design
        || role.starts_with("Fin::")     // cooling fins protrude by design
        || role.starts_with("Purge")     // coasting/wipe/purge (PrePurgeAndOoze hook) is off-part by design
}
```

`Perimeter:: / Infill:: / Skin:: / Ironing::` (including `Perimeter::Overhang::*`
and `Perimeter::Hole*`) are **not** exempt — they are model material and must
pass parity. `Perimeter::Hole` keeps its 0.02 mm `near_void_boundary` band
treatment inside the parity test rather than an exemption.

## 3. Anchored-trim alternative (trim to solid interval, don't drop the bead)

Whole-bead veto (§2) can delete long beads for one bad sample (e.g. a valid
perimeter whose seam overshoot kisses a void, or an infill line whose
`anchor_infill_ends` overlap at 1831-1834 pushes one endpoint out). The gentler
alternative reuses the clip's segment splitter **at generation time**:

```rust
// Instead of vetoing the whole bead:
// let pieces = clip_bead_with_region(&bead, &region);   // exact split for ordinary
//   beads (clip_segment_exact), sampled walk for Perimeter::Hole (pipeline.rs:507-527)
// if pieces.is_empty() { drop + record_reclaim; }
// else { for piece in pieces { spawn_perimeter(meta.clone(), piece); } }
```

- Pro: preserves the anchored/infused portion (infill stays fused to the inner
  wall up to the boundary instead of vanishing); identical geometry to today's
  post-hoc clip output, just produced before DAG/planner passes see the bad
  vertex.
- Con: reintroduces open-fragment polylines (`is_closed_loop: false`) upstream
  of brick/scarf/coasting passes, which today only see fragments after the clip
  (post-2035). Order sensitivity must be re-checked: trimming at each emission
  site means downstream passes (scarf seam, coasting/wipe) operate on already
  trimmed geometry — likely fine, but it is a behavior change vs whole-bead veto
  (which either keeps the closed loop or drops it).
- Recommendation: implement whole-bead veto first (smaller blast radius, closed
  loops stay closed), keep anchored-trim as the follow-up if veto drops too
  much valid extrusion on thin walls / heavy-anchor profiles.

## 4. Three-step verification (quoted commands, not run in this session)

Per AGENTS.md: `export PATH=/home/dan/.cargo/bin:$PATH`; audit examples need
`--release` (root `lto="fat"` — build once, reuse); full gate is
`cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion`.

**Step 1 — cube + overhang 2D parity (cheap, must be clean for model roles).**
Expect `outside_hull` / `in_void` empty for `Perimeter/Infill/Skin/Ironing`
roles (exempt roles may still report by design):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/calibration_cube.stl 10
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/generated/overhang_test.stl 5
```

**Step 2 — benchy single-layer 2D probes (NO full benchy 3D audit here).**
Quoted from triage §4 Repro 3; layer 100 is the `audit_layer` doc example,
layer 42 is the multi-island deck region (`BROKEN-004_TRIAGE.md:12-14`):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl 100
cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl 42
```

Pass criterion: `outside_hull == 0` and `in_void == 0` for model roles on both
layers. Attach any residual `audit_layer` example line `(x, y, depth, role)` +
`dump_layer` TSV for the failing layer.

**Step 3 — full gate still green (plus the two benchy release audits).**

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl
cargo run --release -p vectra-cli --example audit_segments_vs_mesh -- tests/fixtures/3d_benchy.stl
```

Pass criterion: 387-test gate green, both benchy audits exit 0
(`SEGMENT-VS-MESH: PASS ... 0 model-role violations`).
