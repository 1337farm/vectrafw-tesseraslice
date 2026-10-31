# TesseraSlice Slicer Audit - Implementation Plan

## Executive Summary
Fix 10 high-impact defects identified in LAYER_AUDIT_VS_SLICERS.md through targeted architectural changes across `polygon_clipper.rs`, `pipeline.rs`, `solid_layers.rs`, `intent_solver.rs`, and `vectra-cli`.

---

## Phase 1: Ring Collapse Guard (F1) - CRITICAL
**File**: `crates/tessera-slicer/src/polygon_clipper.rs`
**Function**: `generate_multiwall_perimeters`, `generate_multiwall_perimeters_around_hole_with_outset`

### Problem
Blindly generates `wall_count` concentric rings by fixed offset `(k + 0.5) * wall_width`. On narrow features (chimney half-width 1.25mm), 4 rings @ 0.42mm = 1.68mm theoretical shell → actual 2.1-2.2mm (4.2 rings/perimeter) due to self-intersection not being detected.

### Solution
Add self-intersection detection after each offset:
```rust
// After each offset_polygon_contour call:
// 1. Check if resulting polygon is valid (area > threshold)
// 2. Check if polygon self-intersects (winding number test or edge crossing)
// 3. If invalid, stop generating further rings
// 4. Optional: emit one gap-fill bead for remaining width
```

### Implementation
- Add `polygon_self_intersects(contour: &PolygonContour2D) -> bool` using even-odd edge crossing test
- Modify both multiwall functions to break on self-intersection
- Return the valid rings generated so far

---

## Phase 2: Travel Optimization Defaults & Island-Major Ordering (F2) - HIGH
**Files**: 
- `crates/tessera-slicer/src/intent_solver.rs` - default `enable_travel_opt: true`
- `crates/tessera-slicer/src/pipeline.rs` - island-major travel planning

### Problem
- `enable_travel_opt: false` by default → 39% travel (80m/125m)
- Phase-major ordering: all walls of all islands → all infill of all islands → all skin
- Should be island-major: finish island 1 (walls→infill→skin) → island 2 → ...

### Solution
1. Change default in `solve_stage2_parameters`: `enable_travel_opt: true`
2. Restructure `execute_passes_and_compile_layer` and `execute_full_layer_with_infill_and_supports`:
   - Group entities by `(island_id, phase)` instead of just `phase`
   - Iterate islands outermost, phases innermost
   - Travel planner plans per-island, not per-phase globally

### Code Changes
```rust
// In execute_passes_and_compile_layer:
let mut groups: BTreeMap<u32, Vec<Vec<EntityId>>> = BTreeMap::new(); // island_id -> phase -> entities
for id in layer_entities {
    let bead = world.beads.get(&id).unwrap();
    let island = world.perimeters[&id].island_id;
    let phase = print_order_rank(bead.role_tag) as usize;
    groups.entry(island).or_default().resize(PRINT_ORDER_PHASES, Vec::new());
    groups.get_mut(&island).unwrap()[phase].push(id);
}

// Iterate islands in spatial order (e.g., by centroid X then Y)
for island_id in sorted_island_ids {
    for phase in 0..PRINT_ORDER_PHASES {
        if !groups[&island_id][phase].is_empty() {
            planner.plan_layer_travel_from(&group, contours, last_exit);
        }
    }
}
```

---

## Phase 3: Chain Solid Skin into Polylines (F3) - HIGH
**File**: `crates/tessera-slicer/src/solid_layers.rs`
**Function**: `generate_classified_infill_multilayer_with`

### Problem
Each scanline produces a separate 2-vertex bead → 147 beads/floor, travel between each, zero-width tails, coverage 0.88.

### Solution
Accumulate contiguous scanline segments of same `InfillRegionKind` into polylines before creating beads:
```rust
// Instead of emitting per-segment:
// 1. Collect all solid intervals per scanline as (c_coord, s_start, s_end, kind)
// 2. Group by kind and connectivity (adjacent scanlines with overlapping intervals)
// 3. Trace polylines through connected intervals
// 4. Emit one bead per polyline
```

### Implementation Approach
- Add `trace_solid_polylines(classifier, contour, spacing, angle) -> Vec<Vec<[f64;2]>>`
- Each polyline = connected vertices forming a continuous toolpath
- Alternate direction per scanline for serpentine (already partially done with `last_end_pt`)

---

## Phase 4: Enable Bridging by Default (F4) - MEDIUM
**File**: `crates/tessera-slicer/src/intent_solver.rs`
**Function**: `solve_stage2_parameters`

### Change
```rust
enable_bridging: true,  // was: false
```

Also ensure `BridgingPass` in pipeline runs when enabled and produces `Bridge::Line` beads at phase 6.

---

## Phase 5: Default Adhesion (Skirt/Brim) (F5) - MEDIUM
**File**: `crates/tessera-slicer/src/intent_solver.rs`

### Change
```rust
adhesion_kind: AdhesionKind::Skirt,  // was: None
// OR
adhesion_kind: AdhesionKind::Brim,   // for small bed contact
skirt_loops: 2,  // keep
```

Pipeline already has `AdhesionPass` gated on `adhesion_kind != None`.

---

## Phase 6: Unify Wall Widths (F6) - MEDIUM
**File**: `crates/tessera-slicer/src/intent_solver.rs`

### Change
```rust
let outer_wall_width_mm = 0.42;
let inner_wall_width_mm = 0.42;  // was: 0.48 + 0.08 * w.strength (brick) or 0.44
```

Or: `inner_wall_width_mm = outer_wall_width_mm * 1.0` (match nozzle)
- Remove brick-stacking width multiplier
- Keep brick stacking for stagger, not width

---

## Phase 7: Inner-First Wall Spawn Order (F7) - MEDIUM
**File**: `crates/tessera-slicer/src/pipeline.rs`
**Function**: `execute_full_layer_with_infill_and_supports` (perimeter generation loop)

### Change
Reverse ring iteration order:
```rust
// Current: for (ring, poly) in perimeters.into_iter().enumerate() { ... }
// New: collect into vec, then iterate in reverse for non-hole contours
let rings: Vec<_> = perimeters.into_iter().enumerate().collect();
let iter = if is_hole { rings.into_iter() } else { rings.into_iter().rev() };
for (ring, poly) in iter { ... }
```

**Rationale**: Inner walls bond to each other, outer wall bonds last to inner. Seam lands on supported edge. Hole walls stay outer-first (single wall).

---

## Phase 8: Fix Top Layer Sample Retention (F8) - LOW
**File**: `crates/vectra-cli/src/lib.rs`

### Problem
```rust
if reported_layer_beads.len() < 16 || layer_idx + 1 == total_layers
```
Trailing empty planes `continue` before this check.

### Fix
```rust
// Track last non-empty layer index
let mut last_non_empty_layer = 0;
for layer_idx in 0..total_layers {
    // ... slice layer ...
    if !layer_pkts.is_empty() {
        last_non_empty_layer = layer_idx;
    }
    if reported_layer_beads.len() < 16 || layer_idx == last_non_empty_layer {
        // retain
    }
}
```

---

## Phase 9: Global Minimum Layer Time (F9) - MEDIUM
**File**: `crates/tessera-slicer/src/pipeline.rs`
**Function**: `execute_passes_and_compile_layer` / `execute_full_layer_with_infill_and_supports`

### Change
Add `min_layer_time_s` to `SynthesizedSliceProfile` (default 10-15s)
Apply slowdown factor to ALL packets if layer duration < min, not just overhang layers.

```rust
let layer_dur_s: f32 = packets.iter().map(|p| p.duration_ticks as f32 * 0.000_250).sum();
if layer_dur_s < profile.min_layer_time_s {
    let factor = (profile.min_layer_time_s / layer_dur_s.max(0.001)).min(max_slowdown);
    for p in &mut packets {
        p.duration_ticks = ((p.duration_ticks as f32 * factor) + 0.5) as u32).max(1);
        p.crc32c = p.compute_crc32c();
    }
}
```

---

## Phase 10: Configurable Infill Policy (F10) - LOW
**Files**: 
- `crates/tessera-slicer/src/intent_solver.rs` - add fields to `SynthesizedSliceProfile`
- `crates/tessera-slicer/src/pipeline.rs` - use profile values in automated pipeline

### Change
```rust
// In SynthesizedSliceProfile:
pub infill_pattern: InfillPatternKind,
pub infill_density: f64,

// In solve_stage2_parameters:
infill_pattern: InfillPatternKind::Grid,  // default matching slicers
infill_density: 0.15,  // 15% default

// In run_automated_slice_to_packets:
LayerInfillSpec {
    pattern: self.profile.infill_pattern,
    density: self.profile.infill_density,
    ...
}
```

---

## Implementation Order & Dependencies

| Phase | Depends On | Est. Effort |
|-------|------------|-------------|
| 1. Ring Collapse | None | 2-3h |
| 2. Travel Opt + Island-Major | None | 3-4h |
| 3. Solid Skin Chaining | Phase 1 (classifier stable) | 3-4h |
| 4. Bridging Default | None | 0.5h |
| 5. Adhesion Default | None | 0.5h |
| 6. Wall Widths | None | 0.5h |
| 7. Inner-First Walls | Phase 1 | 1h |
| 8. Top Layer Sample | None | 0.5h |
| 9. Min Layer Time | Phase 2 (packet structure) | 1h |
| 10. Infill Policy | None | 1h |

**Total**: ~13-16 hours

---

## Testing Strategy
After each phase:
1. `cargo test -p tessera-slicer -p vectra-cli`
2. Run `audit_print` on benchy, verify metric improvements
3. Check `test_print_order_per_scenario` still passes
4. Verify no regressions in `slicing_regression_tests.rs`

---

## Risk Mitigation
- **Ring collapse**: Add test with narrow chimney geometry
- **Island-major travel**: Verify DAG constraints still satisfied (walls before infill within island)
- **Skin chaining**: Ensure holes still subtracted correctly
- **Wall width unification**: Verify brick stacking still works (stagger only, not width)

---

## Next Steps
Begin with **Phase 1 (Ring Collapse Guard)** as it's the highest-impact quality defect.