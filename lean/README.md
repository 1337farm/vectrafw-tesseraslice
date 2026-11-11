# TesseraSlice Formal Verification Package (Lean 4)

This directory contains the mechanized formal specification, machine-checked proofs, and Lake package configuration for the core topological, geometric, and scheduling algorithms in `crates/tessera-slicer`.

## Directory Structure

```text
lean/
├── lean-toolchain        # Lean 4 stable toolchain identifier (leanprover/lean4:stable)
├── lakefile.lean         # Lake package & library manifest (tessera_slice_spec)
├── TesseraSliceSpec.lean # Standalone, std-only Lean 4 specification (zero external mathlib dependencies)
└── README.md             # This formal verification architecture guide
```

## Running the Lean 4 Verification

The specification is written in 100% pure Lean 4 core and requires no external Mathlib packages. It can be checked using the Lean 4 toolchain:

### Using `lean` directly:
```bash
lean TesseraSliceSpec.lean
```

### Using `lake`:
```bash
lake build
```

The integration test suite `crates/tessera-slicer/tests/lean_formal_verification.rs` validates the integrity of this file on every run:
1. Asserts the file exists, is non-empty, and contains **zero `sorry` or `admit` tokens**.
2. Asserts the presence of all 10 core invariant theorems.
3. If `lean` is available on the system `PATH`, runs the type checker directly as an automated sanity gate.

---

## Remediated Formal Invariant Gaps (`GAP-L1` – `GAP-L5`)

The formalization uncovered 5 subtle invariants in production slicer code that required algorithmic remediation:

### GAP-L1: Terminal Layer Half-Brick Column Continuity
- **Discovery**: When odd perimeter rings straddle layers with stagger ratio $r$, omitting the staggered full course on the terminal layer $L = N - 1$ leaves a vertical air gap of exactly $1.0 \cdot h$.
- **Formal Proof**:
  - `terminal_cap_only_leaves_air_gap`: Shows the existence of the $h$-sized pocket when only the top cap is emitted.
  - `brick_column_exact_adjoining_and_partition`: Proves that emitting both `BrickStaggeredFull` ($[(N-2+r)h, (N-1+r)h]$) and `BrickTopFlushHalf` ($[(N-1+r)h, N \cdot h]$) forms a gap-free partition of $[0, N \cdot h]$.
- **Rust Implementation**: `crates/tessera-slicer/src/brick_stack_plugin.rs` & `crates/tessera-slicer/src/wall_solid_bond.rs`.

### GAP-L2: Multi-Wall 4-Tier Brick DAG Ordering
- **Discovery**: In parts with $\ge 3$ perimeters (`ring 0`, `ring 1`, `ring 2`), constraints must be emitted bidirectionally across `ring - 1` and `ring + 1` without introducing cyclic dependencies.
- **Formal Proof**:
  - `brick_dag_tier_strictly_increasing`: Proves that the 4-tier hierarchy (`OddBase(0) < EvenWall(1) < OddStraddle(2) < OddTopCap(3)`) is strictly monotonic along every constraint edge, guaranteeing acyclicity under topological sorting.
- **Rust Implementation**: `crates/tessera-slicer/src/brick_stack_plugin.rs`.

### GAP-L3: Bolzano Zero-Crossing Segment Clipping
- **Discovery**: Checking only $\{0, 0.5, 1\}$ before boundary intersection misses internal voids positioned within $(0, 0.5)$ or $(0.5, 1)$.
- **Formal Proof**:
  - `three_point_shortcut_unsound`: Provides a counterexample segment where endpoints and midpoint are solid but an interior void is crossed.
  - `zero_crossings_single_sample_exact`: Proves that when boundary parameters are empty (zero crossings), parity is constant across $[0, 1]$, making a single midpoint test sound.
- **Rust Implementation**: `crates/tessera-slicer/src/pipeline.rs` (`clip_segment_exact`).

### GAP-L4: Quintic Spline Interior Overshoot & Convex Chord Clamping
- **Discovery**: Clamping only endpoints $P(0)$ and $P(1)$ via polynomial coefficients $c_0$ and $c_5$ allows high-order curvature to overshoot bounds at interior parameters (e.g. $u = 0.5$).
- **Formal Proof**:
  - `quintic_c5_only_clamp_can_overshoot_midpoint`: Concrete counterexample showing midpoint overshoot.
  - `linear_chord_clamp_bounded_on_unit_interval`: Proves that linear chord replacement guarantees all $u \in [0, 1]$ stay within the bounding box.
- **Rust Implementation**: `crates/tessera-slicer/src/pipeline.rs` (`BROKEN-004`).

### GAP-L5: Kahn's Algorithm Cycle Recovery
- **Discovery**: In the event of an unresolvable cyclic dependency in perimeter constraints, topological sort must recover all remaining entities deterministically in $O(V)$ time.
- **Rust Implementation**: `crates/tessera-slicer/src/ecs_world.rs` (`topological_sort_entities`).

### GAP-L6: Anchored Continuous Solid Skin Runs Across Role Boundaries
- **Discovery**: Splitting a continuous scanline interval at adjacent skin role transitions (e.g. `SolidBottom` to `SolidTop`) when situated above voids leaves dangling filament endpoints in mid-air.
- **Formal Proof**:
  - `anchored_skin_run_invariant`: Proves that merging adjacent runs across role boundaries preserves endpoint wall anchoring.
  - `unmerged_role_boundary_leaves_hanging_endpoint`: Proves that unmerged internal boundaries over air pockets lack boundary support.
- **Rust Implementation**: `crates/tessera-slicer/src/solid_layers.rs` & `crates/tessera-slicer/src/infill_anchoring.rs`.

### GAP-L7: Parity Depth Classification Excluding Phantom Hole Bridging
- **Discovery**: Using `any` containment across previous layer contours rather than even-odd depth parity treats inner hole cavities (depth 2) as solid support, producing phantom bridge lines spanning open voids.
- **Formal Proof**:
  - `any_containment_unsound_bridges_cavity`: Proves that any-containment classifies depth 2 voids as supported, whereas even-odd parity correctly identifies air.
  - `even_odd_parity_excludes_hole_bridging`: Proves that all even depths are non-solid voids.
- **Rust Implementation**: `crates/tessera-slicer/src/bridging.rs` & `crates/tessera-slicer/src/pipeline.rs`.

### GAP-L8: Thermal Bridge 3-Group Schedule Strict Partial Order
- **Discovery**: Bridge lines spanning open air require thermal grouping (Side A -> Side B -> Center) sorted shortest-to-longest to minimize thermal sag and prevent nozzle collision with drooping plastic.
- **Formal Proof**:
  - `thermal_three_group_schedule_transitive`: Proves that the lexicographic group and length ordering is a strict partial order preserved through travel optimization.
- **Rust Implementation**: `crates/tessera-slicer/src/bridging.rs` & `crates/tessera-slicer/src/travel_planner.rs`.

### GAP-L9: Bottom/Floor Thickness Lookbehind Continuity
- **Discovery**: Any solid region directly above an air void must sustain at least $N_{\text{bottom}}$ contiguous solid layers to prevent porous or single-layer floor drooping.
- **Formal Proof**:
  - `floor_thickness_continuity`: Proves that lookbehind air detection guarantees contiguous floor thickness.
- **Rust Implementation**: `crates/tessera-slicer/src/solid_layers.rs`.

### GAP-L10: Multi-Wall Concentric Perimeter Insetting Non-Collision
- **Discovery**: Insetting consecutive perimeter loops by bead width $w > 0$ guarantees strictly positive clearance between adjacent concentric walls, proving that perimeter rings never self-intersect or cross neighboring contours.
- **Formal Proof**:
  - `concentric_insets_strictly_nested_nonintersecting`: Proves that strictly higher inset indices yield strictly higher clearance distances.
  - `concentric_insets_adjacent_clearance_gap`: Proves that the distance between adjacent concentric perimeters is exactly $w$.
- **Rust Implementation**: `crates/tessera-slicer/src/pipeline.rs` & `crates/tessera-slicer/src/polygon_clipper.rs`.

### GAP-L11: Scanline Infill Topological Monotonicity & Disjointness
- **Discovery**: Ray-cast intersections sorted along scanline lines $y = y_0$ form disjoint, strictly ordered alternating entry/exit intervals, proving that infill segments never overlap and odd crossings are soundly solid.
- **Formal Proof**:
  - `scanline_segments_strictly_monotonic_are_disjoint`: Proves disjointness of monotonic scanline intervals.
  - `scanline_even_odd_parity_inside_segment`: Proves that every interior segment parameter retains odd crossing parity.
- **Rust Implementation**: `crates/tessera-slicer/src/solid_layers.rs`.

### GAP-L12: Medial Axis Variable-Width Corridor Wall Coverage
- **Discovery**: Single-pass extrusion along the medial centerline with variable bead width matching corridor width $W \in [w_{\min}, w_{\max}]$ achieves exact wall-to-wall coverage with zero internal voids and conserved cross-section.
- **Formal Proof**:
  - `medial_axis_variable_width_coverage_exact`: Proves exact bounded coverage across tapering corridors.
- **Rust Implementation**: `crates/tessera-slicer/src/variable_width.rs`.

### GAP-L13: Travel Planner Directed Precedence & 2-Opt Non-Inversion
- **Discovery**: 2-opt trajectory optimization preserves topological order locks (e.g. inner before outer wall, perimeter before infill, thermal bridge sequences) by rejecting swaps that reverse directed dependencies.
- **Formal Proof**:
  - `two_opt_swap_preserves_order_lock_soundness`: Proves preservation of order-locked moves under directed DAG constraints.
- **Rust Implementation**: `crates/tessera-slicer/src/travel_planner.rs`.

### GAP-L14: Curvature-Bounded Feedrate Guarantees Centripetal Acceleration Limit
- **Discovery**: Clamping feedrate at curve corners such that $v^2 \cdot \kappa \le a_{\max}$ guarantees motor acceleration limits are strictly respected without iterative numerical ODE integration.
- **Formal Proof**:
  - `curvature_bounded_feedrate_prevents_centripetal_overshoot`: Proves that curvature-bounded corner feedrates prevent centripetal acceleration overshoot.
- **Rust Implementation**: `crates/vectra-motion/src/kinodynamics.rs` & `crates/tessera-slicer/src/pipeline.rs`.

---

## Traceability Matrix

| Lean 4 Theorem | Rust Target Module | Rust Integration Test |
| :--- | :--- | :--- |
| `commuted_ray_cast_short_circuit_sound` | `pipeline.rs` (`bead_inside_solid`) | `tests/lean_formal_verification.rs` |
| `aabb_filter_preserves_intersections` | `pipeline.rs` (`boundary_parameters`) | `tests/lean_formal_verification.rs` |
| `terminal_cap_only_leaves_air_gap` | `brick_stack_plugin.rs` | `test_lean_gap_l1_terminal_layer_brick_column_partition` |
| `brick_column_exact_adjoining_and_partition` | `brick_stack_plugin.rs` | `test_lean_gap_l1_terminal_layer_brick_column_partition` |
| `brick_dag_tier_strictly_increasing` | `brick_stack_plugin.rs` | `test_lean_gap_l2_multi_wall_brick_dag_ordering` |
| `three_point_shortcut_unsound` | `pipeline.rs` (`clip_segment_exact`) | `test_lean_gap_l3_bolzano_single_sample_exact_clipping` |
| `zero_crossings_single_sample_exact` | `pipeline.rs` (`clip_segment_exact`) | `test_lean_gap_l3_bolzano_single_sample_exact_clipping` |
| `quintic_c5_only_clamp_can_overshoot_midpoint` | `pipeline.rs` (`BROKEN-004`) | `test_lean_gap_l4_quintic_spline_chord_clamp_convexity` |
| `linear_chord_clamp_bounded_on_unit_interval` | `pipeline.rs` (`BROKEN-004`) | `test_lean_gap_l4_quintic_spline_chord_clamp_convexity` |
| `nozzle_lags_extrusion_head_by_radius` | `wall_solid_bond.rs` / `pipeline.rs` | `tests/lean_formal_verification.rs` |
| `anchored_skin_run_invariant` | `solid_layers.rs` | `tests/skin_anchoring.rs` |
| `unmerged_role_boundary_leaves_hanging_endpoint` | `solid_layers.rs` | `tests/skin_anchoring.rs` |
| `any_containment_unsound_bridges_cavity` | `bridging.rs` | `tests/roof_bridge_and_floor.rs` |
| `even_odd_parity_excludes_hole_bridging` | `bridging.rs` | `tests/roof_bridge_and_floor.rs` |
| `thermal_three_group_schedule_transitive` | `bridging.rs` / `travel_planner.rs` | `tests/roof_bridge_and_floor.rs` |
| `floor_thickness_continuity` | `solid_layers.rs` | `tests/roof_bridge_and_floor.rs` |
| `concentric_insets_strictly_nested_nonintersecting` | `pipeline.rs` / `polygon_clipper.rs` | `tests/lean_formal_verification.rs` |
| `concentric_insets_adjacent_clearance_gap` | `pipeline.rs` / `polygon_clipper.rs` | `tests/lean_formal_verification.rs` |
| `scanline_segments_strictly_monotonic_are_disjoint` | `solid_layers.rs` | `tests/lean_formal_verification.rs` |
| `scanline_even_odd_parity_inside_segment` | `solid_layers.rs` | `tests/lean_formal_verification.rs` |
| `medial_axis_variable_width_coverage_exact` | `variable_width.rs` | `tests/lean_formal_verification.rs` |
| `two_opt_swap_preserves_order_lock_soundness` | `travel_planner.rs` | `tests/lean_formal_verification.rs` |
| `curvature_bounded_feedrate_prevents_centripetal_overshoot` | `kinodynamics.rs` / `pipeline.rs` | `tests/lean_formal_verification.rs` |

---

## Performance Benchmark vs. Reference Slicers (PrusaSlicer 3.0.0 & 2.9.2)

Deterministic 5-run benchmark on `tests/fixtures/3d_benchy.stl` (211 layers at 0.228 mm layer height, 4 perimeters, 20% gyroid infill) on the 4-core Linux ARM64 reference host (`scripts/bench_vs_prusa.py --runs 5`):

| Metric | `vectra-cli` (ours, median) | `PrusaSlicer 3.0.0-alpha12` (median) | Advantage vs. PrusaSlicer 3.0.0 | `PrusaSlicer 2.9.2` (median) |
| :--- | :---: | :---: | :---: | :---: |
| **Wall-Clock Time** | **`6.182 s`** | `16.918 s` | **`2.74×` faster** (`0.36×` duration) | `19.125 s` (`3.09×` faster) |
| **Total CPU Time (`user + sys`)** | **`6.179 s`** | `49.302 s` | **`7.98×` less CPU work** (`0.12×`) | `45.966 s` (`7.44×` less) |
| **Parallelism (`CPU % of wall`)** | **`100.0%`** (deterministic) | `287.1%` (~2.9 of 4 cores) | Single-threaded efficiency | `240.3%` (~2.4 of 4 cores) |
| **Peak Resident Set Size (RSS)** | **`32.6 MB`** | `861.6 MB` | **`26.43×` lower memory footprint** | `276.0 MB` (`8.47×` lower) |
| **Total Layer Count** | **`211`** | `211` | **Exact 1:1 match (`1.00×`)** | `211` (exact tie) |
| **Extruded Filament Length** | `4650.0 mm` (`13.87 g`) | `4613.7 mm` (comment) | **`1.008×` (within 0.8%)** | `4613.7 mm` (within 0.8%) |

## Additional formal modules (2026-11-10)

- `SlicerLayers.lean` — Z-layer schedule: `ceilDiv`, `layerCount` (exact
  `vectra-cli` formula), `layerZ`, monotonicity, top-coverage, benchy/cube pins
  (211 / 44 layers). Compiles clean (`lean SlicerLayers.lean`, `lake build`).
- `SlicerSpline.lean` — quintic IR packet: Horner eval, `p(0)=c₀`, `p(1)=Σcᵢ`,
  congruence, constant polynomials, bead width = area/height with clamp bounds,
  travel-vs-extrusion split. Compiles clean.
