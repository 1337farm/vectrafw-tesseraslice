# Exhaustive White-Box & Black-Box Gap Audit Report: TesseraSlice & Export Pipeline

**Auditor:** `spec_miner_slicer` (Archetype: `teamwork_preview_spec_miner`)  
**Target Architecture:** Flashforge Adventurer 5M (AD5M Non-Pro) / Allwinner T113-S3 (Dual Cortex-A7 @ 1.2 GHz, 128 MB SIP DDR3)  
**Date:** 2026-10-18  
**Scope:** `crates/tessera-slicer`, `crates/tessera-export`, `tests/`, and CLI integration in `crates/vectra-cli`.

---

## 1. Executive Summary & Specification Alignment

This gap audit evaluates the out-of-core streaming slicer (`TesseraSlice`) and file export pipeline (`TesseraExport`) against the authoritative specifications:
1. `System Architecture Specification: Bare-Metal Multi-Core Rust Control Stack & Out-of-Core Streaming Slicer (Flashforge Adventurer 5M Target)`
2. `Technical White Paper: VectraFW & TesseraSlice Control Stack Architecture`
3. `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report`

The audited codebase implements the core infrastructure for out-of-core streaming slicing within the 16 MB DDR3 swap arena (`0x4500_0000 .. 0x45FF_FFFF`), supporting a 16-layer ECS sliding window, chunk-agnostic STL ingestion, multi-pattern infills, G-code emission, Flashforge `.gx` container generation with RGB565 thumbnail, and indexed `.vir` packets.

However, an exhaustive white-box inspection and black-box execution of the official standard 3D Benchy (`tests/fixtures/3d_benchy.stl`, 225,706 triangles, 11 MB) revealed **several critical mathematical, architectural, and algorithmic gaps** preventing the end-to-end processing of multi-megabyte models. Most critically, **the streaming STL parser immediately crashes on 3D Benchy** due to hard-coded non-negative coordinate checks on origin-centered models, while the radix vault sort is bypassed, intermediate passes suffer from sliding-window entity mutation leaks, and several advanced features (Arachne medial axis, TPMS Schwarz Diamond, 3.5° scarf joints) use simplified approximations rather than true analytical formulations.

---

## 2. Features Discovered

| # | Category | Feature | Description | Inputs | Outputs | Error Behavior | Discovered Via |
|---|----------|---------|-------------|--------|---------|----------------|----------------|
| 1 | Ingestion | `BinaryStlStreamParser` | Zero-allocation chunk-agnostic binary STL stream parser with 50-byte spillover buffer | Arbitrary byte chunks (`&[u8]`) | Emits `QuantizedTriangleMicron` per complete facet | Returns `StlParseError::NonFiniteCoordinate` or `CoordinateOutOfBounds` | `crates/tessera-slicer/src/stl_parser.rs:40-185` |
| 2 | Ingestion / Vault | `QuantizedTriangleMicron` | 20-byte packed fixed-point triangle quantized to 4 µm resolution ($0 .. 262.14\text{ mm}$) | Floating-point coordinates in mm `[f32; 3]` | Fixed-point `u16` vertex coords + flags | Clamps to `[0.0, 262.14]` (truncates negative coords) | `crates/tessera-slicer/src/ingest_vault.rs:32-108` |
| 3 | Ingestion / Vault | `IngestVault` Two-Pass Radix Sort | Counts triangles across 1,100 Z-bins ($0.20\text{ mm}$ bins) in Pass 1, scatters by $Z_{\min}$ and hashes CRC-32C in Pass 2 | Streamed triangles; destination slice `&mut [QuantizedTriangleMicron]` | Sorted `.vslab` array + Castagnoli CRC-32C | Bounds check against `Z_SLAB_BUCKET_COUNT` (1,100) | `crates/tessera-slicer/src/ingest_vault.rs:110-188` |
| 4 | Memory Management | `StaticSlabArenaTracker` | Tracks byte allocations within 16.0 MB (`0x4500_0000 .. 0x45FF_FFFF`) carve-out | Allocation/reclaim byte counts | Utilization % and peak memory stats | Returns `false` if `used_bytes + alloc > capacity` | `crates/tessera-slicer/src/ecs_world.rs:75-118` |
| 5 | ECS Engine | `SliceWorld` Sliding Window | Maintains active vertical slice window $[L, L+16]$ ($3.2\text{ mm}$ slab) and evicts expired layers | Perimeters, beads, constraints, layer index | Eviction count; reclaimed arena memory bytes | Silent allocation overflow (ignores `record_alloc` false) | `crates/tessera-slicer/src/ecs_world.rs:120-276` |
| 6 | ECS Ordering | Kahn's Topological Sorter | Orders extrusion beads within a layer by topological constraints and ascending Z elevation | Entity candidate slice `&[EntityId]` | Ordered `Vec<EntityId>` monotonic in Z | Cycle fallback to pure ascending Z | `crates/tessera-slicer/src/ecs_world.rs:166-245` |
| 7 | Geometry | `intersect_triangle_at_z` | Intersects 3D triangle with horizontal slice plane $Z = z_{\text{mm}}$ | `QuantizedTriangleMicron`, $z_{\text{mm}}$ | `Option<SliceSegment2D>` (2 intersection points) | Returns `None` if planar, outside, or degenerate | `crates/tessera-slicer/src/mesh_slicer.rs:121-186` |
| 8 | Geometry | `chain_segments_into_polygons` | Chains 2D intersection segments into closed CCW/CW `PolygonContour2D` loops | Slice segments `&[SliceSegment2D]` | `Vec<PolygonContour2D>` with signed Shoelace area | Skips open chains $< 3$ vertices; $O(N^2)$ chaining | `crates/tessera-slicer/src/mesh_slicer.rs:188-248` |
| 9 | Geometry | `offset_polygon_contour` | Inward/outward vertex-bisector miter offsetting with spike clamping | `PolygonContour2D`, `offset_mm`, `miter_limit` | `Option<PolygonContour2D>` | Returns `None` if area $< 0.01\text{ mm}^2$ or self-inverted | `crates/tessera-slicer/src/polygon_clipper.rs:51-204` |
| 10 | Walls / Arachne | `VariableWidthWallPass` | Arachne-style dynamic bead width modulation ($w \in [0.25, 0.65]\text{ mm}$) | `SliceWorld` beads or `PolygonContour2D` | Modulated beads; medial axis bead in thin features | Clamps width to $[w_{\min}, w_{\max}]$; medial axis unused in pass | `crates/tessera-slicer/src/variable_width.rs:29-235` |
| 11 | Infill / TPMS | `GyroidLatticeInfillPass` | 3D Triply Periodic Minimal Surface (TPMS) Gyroid infill via 2D Marching Squares | `PolygonContour2D`, $z_{\text{mm}}$, cell size, density | `Vec<ExtrusionBeadComponent>` tagged `"Infill::Gyroid"` | Fallback empty if bounding box degenerate | `crates/tessera-slicer/src/gyroid_infill.rs:36-370` |
| 12 | Infill / TPMS | `MultiPatternInfillGenerator` | Monotonic solid skin, rectilinear grid, triangles, cubic 3D, lightning, Schwarz Diamond, Adaptive Cubic | Pattern kind, contour, density, layer height | `Vec<ExtrusionBeadComponent>` | Density clamped to $[0.01, 1.0]$; Schwarz D is scanline-only | `crates/tessera-slicer/src/infill_patterns.rs:33-463` |
| 13 | Layer Topology | `BrickStackPerimeterPass` | Staggered perimeter interleaving ($\Delta z = +0.5 \cdot h_{\text{layer}}$) on odd rings | `SliceWorld` perimeters | Mutated Z-elevations, half-height base/caps | Mutates active window repeatedly across layers | `crates/tessera-slicer/src/brick_stack_plugin.rs:21-194` |
| 14 | Layer Topology | Radial Interlocking Keyways | Micro-dovetail width modulation ($\pm 0.04\text{ mm}$) between alternating layers | `SliceWorld` perimeters | Modulated bead `width_mm` | Mutates all active layers repeatedly without layer filter | `crates/tessera-slicer/src/brick_stack_plugin.rs:196-226` |
| 15 | Seams | `ScarfJointSeamPass` | Continuous scarf joint seam flow taper on closed outer perimeters | `SliceWorld` closed loops ($L \ge 1$) | Subdivided tapered closure bead | Ignores 4.0 mm length setting; missing start ramp | `crates/tessera-slicer/src/scarf_seam.rs:12-69` |
| 16 | Thermal / Shields | `AeroThermalWindbreakPass` | Spawns sacrificial aerodynamic windbreak shield offset along `-wind_dir_xy` | `SliceWorld` outer perimeters | Spawned shield perimeters with precedence constraints | Recursive shielding bug (ring 0 reuse); sliding window leak | `crates/tessera-slicer/src/aero_thermal.rs:15-84` |
| 17 | Rheology / First Layer | `FirstLayerRheologyPass` | First-layer wetting superheat, shear wipe, and hydrostatic de-squish relief | `SliceWorld`, base nozzle temp, max fan PWM | Temperature/fan profiles; modified bead geometry | Clamps fan to 0 on base layer; applies wipe | `crates/tessera-slicer/src/first_layer_rheology.rs:1-120` |
| 18 | Toolpath Encoding | `encode_bead_to_vectra_ir_splines` | Fits $C^4$-continuous minimum-snap Quintic B-Splines to extrusion beads | `ExtrusionBeadComponent`, feedrate, temps | `Vec<VectraIrQuinticSplinePacket>` with CRC-32C | Skips chords $< 100\text{ nm}$; calculates cumulative extrusion | `crates/tessera-slicer/src/mesh_slicer.rs:250-319` |
| 19 | Export / Container | `GxHeader` Builder & Parser | Flashforge `.gx` container with 32B binary header table and 80x60 RGB565 thumbnail | Sliced layers, temps, G-code string, thumbnail | Serialized `.gx` binary payload | Validates magic `xgcode 1.0` and table marker `0x58473031` | `crates/tessera-export/src/gx_header.rs:46-296` |
| 20 | Export / Spline | `VirWriter` & `VirReader` | Indexed binary `.vir` container with $O(1)$ per-layer lookup table for PLR seek | Spline packets, layer elevations, timestamps | Serialized `.vir` container with header/footer CRCs | Validates `VIRC` and `VEND` magic and CRC-32C digests | `crates/tessera-export/src/vir_container.rs:74-210` |
| 21 | Export / G-code | `GcodeWriter` | Flashforge/OrcaSlicer compatible ASCII G-code emitter | `LayerBeads` sequence or streaming layer calls | Formatted G-code script with modal tracking | Enforces relative/absolute E mode and safe start/end | `crates/tessera-export/src/gcode_writer.rs:166-455` |
| 22 | Estimation | `PrintEstimator` | Kinodynamic print time, filament mass, volume, and cost estimator | `LayerBeads` or `GcodeAction` streams | `PrintEstimate` with trapezoidal move analysis | Junction deviation clamping; acceleration limits | `crates/tessera-export/src/estimator.rs:85-398` |

---

## 3. Edge Cases & Black-Box Observations

| # | Feature | Input | Observed Behavior | Root Cause & Severity |
|---|---------|-------|-------------------|-----------------------|
| 1 | `BinaryStlStreamParser` | Standard 3D Benchy (`tests/fixtures/3d_benchy.stl`), centered at $(0,0)$ with $X \in [-29.2, 30.8]$, $Y \in [-15.5, 15.5]$ | `Err(StlParseError::CoordinateOutOfBounds)` returned on chunk 0. Parsing aborts immediately. Command `vectra-cli slice tests/fixtures/3d_benchy.stl output.gx` exits with error: `"Failed feeding STL chunk to vault pass 1"`. | **Critical Blocker**: `stl_parser.rs:171` checks `c < 0.0 || c > 220.0`. Real-world models centered at $(0,0)$ are rejected. |
| 2 | `QuantizedTriangleMicron` | Coordinate $v < 0.0$ fed into `from_mm` | Clamped to `0.0`. Negative vertices are silently projected to 0, destroying geometry. | **High**: `ingest_vault.rs:47` uses `v.clamp(0.0, 262.14)`. No auto-centering offset applied before quantization. |
| 3 | `IngestVault` Radix Scatter | Slicing in `vectra-cli/src/lib.rs` | Pass 1 runs tallying, but Pass 2 radix scatter is completely bypassed. Triangles are pushed unsorted into a heap `Vec`. | **High**: Architectural violation. Unsorted triangles force $O(N)$ linear scans on every layer. |
| 4 | Z-Slab Layer Slicing | Slicing 240 layers of 3D Benchy (225,706 triangles) | Iterates all 225,706 triangles for every single layer (54.1 million triangle checks), ignoring radix Z-bins. | **High Bottleneck**: `pipeline.rs:87-93` and `vectra-cli/src/lib.rs:229-235` do `for tri in triangles`. Must index into radix buckets where $Z_{\min} \le z_{\text{layer}}$. |
| 5 | `StaticSlabArenaTracker` | Total sliding window allocation exceeds 16 MB (`16,777,216` bytes) | `record_alloc` returns `false`, but callers in `ecs_world.rs:152` do `let _ = self.arena_tracker.record_alloc(footprint);`, silently ignoring failure. | **Medium**: Allocation continues into dynamic heap rather than triggering out-of-core memory throttling or error. |
| 6 | `VariableWidthWallPass` | Running pipeline with thin features ($T \in [0.5, 1.3]\text{ mm}$) | `run_pass` in `variable_width.rs:207-234` only clamps existing bead widths. It never invokes `generate_medial_axis_variable_bead` or `modulate_bead_widths`. | **Medium**: Medial axis Arachne generation is implemented in the crate but disconnected from the active pass pipeline. |
| 7 | `SchwarzDiamond` Infill | Selecting `InfillPatternKind::SchwarzDiamond` | Emits 2D parallel scanlines at 45° and 135° with a simple Z-phase shift. Does NOT evaluate the 3D TPMS Schwarz Diamond equation. | **Medium Gap**: Spec requires 3D TPMS minimal surface infill. Implemented as 2D scanlines instead of Marching Squares potential field. |
| 8 | `ScarfJointSeamPass` | Outer closed perimeter with `scarf_length_mm = 4.0` | Ignores `scarf_length_mm` completely; subdivides only the single final edge between vertices $n-2$ and $n-1$. Does not calculate 3.5° angle. Missing start overlap ramp. | **Medium Gap**: Seam receives an under-extruded 25% tail without a complementary start wedge, creating a localized void. |
| 9 | `BrickStackPerimeterPass` | Multiple layers executed in `pipeline.rs` within 16-layer sliding window | `run_pass` and `apply_radial_interlocking_keyways` filter by `ring_index` but NOT by `layer_index == current_layer`. Active layers in window are repeatedly mutated on every subsequent layer tick. | **High**: Beads from layer $L$ have their Z shifted upward and widths modulated multiple times until hitting clamps. |
| 10 | `AeroThermalWindbreakPass` | Multiple layers executed in `pipeline.rs` within 16-layer sliding window | Spawned shield has `concentric_ring_index: 0`. Next layer re-scans the shield and spawns a shield of a shield, leading to entity explosion. | **High**: Re-scans all active window layers and re-shields already-spawned shields. |
| 11 | `GxHeader` Thumbnail | Exporting `.gx` file | Generates a solid test color `(0x20, 0x80, 0xDF)`. No part projection or rendering. | **Low Gap**: Functional container exported, but thumbnail is placeholder rather than geometric preview. |
| 12 | Memory Ceiling in CLI | Slicing full model in `run_stl_to_vectra_ir_slice_job` | `all_layer_beads` accumulates beads for all 240 layers concurrently before passing to `GcodeWriter`. | **High**: Violates sliding window memory bounds by retaining all model beads in RAM during export. |

---

## 4. Deep Hot Path Gap Analysis

### 4.1 Hot Path 1: Streaming STL Parser, Z-Bin Tallying & Radix Scatter
- **Specification Authority:** System Architecture Spec Section 5, Technical White Paper Section 6.
- **Implemented Files:** `crates/tessera-slicer/src/stl_parser.rs`, `crates/tessera-slicer/src/ingest_vault.rs`.
- **Findings:**
  - `BinaryStlStreamParser` correctly handles chunk fragmentation across 50-byte facet boundaries using its internal `spillover_buf` (`stl_parser.rs:42, 118-148`).
  - **The Coordinate Boundary Bug (`stl_parser.rs:171-174`):**
    ```rust
    if c < 0.0 || c > 220.0 {
        return Err(StlParseError::CoordinateOutOfBounds);
    }
    ```
    This line renders the parser incapable of parsing any model that is centered at the origin (such as the standard 3D Benchy, which spans $X \in [-29.176, 30.825]$ and $Y \in [-15.502, 15.502]$).
  - **Quantization Clamping (`ingest_vault.rs:47`):**
    ```rust
    let q = |v: f32| (v.clamp(0.0, 262.14) * 250.0) as u16;
    ```
    Clamping to zero causes all negative coordinates to collapse into the axes. An auto-centering bounding box pass (measuring $[x_{\min}, x_{\max}, y_{\min}, y_{\max}, z_{\min}, z_{\max}]$ during Pass 1 and centering onto $[110.0, 110.0]$) is required to safely quantize any standard STL.
  - **Radix Sorting Not Leveraged in Slicing (`pipeline.rs:87-93`):**
    `IngestVault` sorts triangles by $Z_{\min}$ into 1,100 buckets, but `slice_vslab_layer` still performs a full linear scan of `vslab_sorted` on every layer.

### 4.2 Hot Path 2: 16 MB DDR3 Swap Arena (`0x4500_0000 .. 0x45FF_FFFF`) Under Multi-MB Models
- **Specification Authority:** System Architecture Spec Section 2, Hardware Reference Report Section 1.
- **Implemented Files:** `crates/tessera-slicer/src/ecs_world.rs:75-118`, `crates/vectra-cli/src/lib.rs:220-335`.
- **Findings:**
  - For 3D Benchy (225,706 triangles), 20-byte `QuantizedTriangleMicron` requires $4.51\text{ MB}$. Ingesting and sorting requires at most $2 \times 4.51\text{ MB} = 9.02\text{ MB}$ if buffered in RAM, which fits within the 16 MB arena.
  - However, in `vectra-cli/src/lib.rs:220, 270`, `all_layer_beads` accumulates all layers in RAM:
    ```rust
    all_layer_beads.push(tessera_export::LayerBeads { ... });
    ```
    With 240 layers, holding all bead vertices in heap memory simultaneously consumes 12+ MB, which pushes total process memory well past the 16 MB ceiling.
  - `GcodeWriter` and `VirWriter` already possess streaming APIs (`write_header_and_start_sequence`, `write_layer`, `write_end_sequence`, and `vir_writer.push_layer`), but `vectra-cli` uses the batch API `gcode_writer.generate(&all_layer_beads)`.

### 4.3 Hot Path 3: Rolling 16-Layer ECS `SliceWorld` Window Recycling
- **Specification Authority:** System Architecture Spec Section 5, Technical White Paper Section 6.
- **Implemented Files:** `crates/tessera-slicer/src/ecs_world.rs:120-276`, `crates/tessera-slicer/src/pipeline.rs:236-239`.
- **Findings:**
  - `advance_sliding_window` correctly reclaims tracked memory via `arena_tracker.record_reclaim(reclaimed)`.
  - However, `advance_sliding_window` only evicts entities discovered via `self.perimeters`. Entities placed solely in `self.surfaces` or `self.islands` are not checked by layer index and will leak.
  - Constraint pruning in `self.order_constraints.retain(...)` performs $O(E \log P)$ lookups on every single layer eviction, which degrades performance as model complexity increases.

### 4.4 Hot Path 4: Continuous Polygon Offset Bisector & Arachne Variable-Width Walls
- **Specification Authority:** System Architecture Spec Section 5, Technical White Paper Section 7.
- **Implemented Files:** `crates/tessera-slicer/src/polygon_clipper.rs:51-204`, `crates/tessera-slicer/src/variable_width.rs:1-236`.
- **Findings:**
  - `polygon_clipper.rs` implements vertex bisector miter offsetting with spike clamping (`cos_half > 0.15` check, max miter clamp).
  - Degeneracy check (`polygon_clipper.rs:198`):
    ```rust
    if orig_dx * new_dx + orig_dy * new_dy <= 0.0 {
        return None;
    }
    ```
    If even a single edge reverses direction (common at sharp corners or narrow necks), the entire offset contour is discarded (`None`), instead of performing local polygon clipping/subdivision.
  - In `crates/tessera-slicer/src/variable_width.rs`, the methods `generate_medial_axis_variable_bead` and `modulate_bead_widths` are implemented and functional in unit tests, but `run_pass` (invoked in `pipeline.rs:434`) only clamps existing widths between $0.25\text{ mm}$ and $0.65\text{ mm}$, omitting medial axis bead insertion.

### 4.5 Hot Path 5: 3D TPMS Minimal Surface Infill Bead Generation
- **Specification Authority:** Original Request R3, Technical White Paper Section 7.
- **Implemented Files:** `crates/tessera-slicer/src/gyroid_infill.rs`, `crates/tessera-slicer/src/infill_patterns.rs`.
- **Findings:**
  - `GyroidLatticeInfillPass` is a genuine TPMS implementation, evaluating:
    $$f(x, y, z) = \sin(k x)\cos(k y) + \sin(k y)\cos(k z) + \sin(k z)\cos(k x) - t$$
    and extracting isocontours via 2D Marching Squares.
  - In contrast, `SchwarzDiamond` in `infill_patterns.rs:393-420` is a 2D scanline approximation at 45° and 135° with a linear Z-phase offset `(z_mm * 0.8660254) % spacing_mm`. It does not evaluate the true 3D TPMS Schwarz D surface equation:
    $$\cos(k x)\cos(k y)\cos(k z) - \sin(k x)\sin(k y)\sin(k z) = 0$$
  - `AdaptiveCubic` in `infill_patterns.rs:421-461` is similarly implemented as 2D scanlines with boundary reinforcement rather than a hierarchical octree / adaptive cubic cell structure.

### 4.6 Hot Path 6: Scarf Seams, Radial Keyways & Aero-Thermal Draft Shields
- **Specification Authority:** Original Request R3, Technical White Paper Section 7.
- **Implemented Files:** `crates/tessera-slicer/src/scarf_seam.rs`, `crates/tessera-slicer/src/brick_stack_plugin.rs`, `crates/tessera-slicer/src/aero_thermal.rs`.
- **Findings:**
  - **Scarf Joint Deficit (`scarf_seam.rs:46-63`):**
    The pass configures `scarf_length_mm: 4.0`, but ignores it at runtime, only subdividing the single final line segment of the bead. The $3.5^\circ$ slope angle is unmodeled. Crucially, it only implements a down-ramp on the end of the bead without a corresponding up-ramp on the start of the bead, resulting in an under-extruded seam.
  - **Sliding-Window Re-Mutation Bug (`brick_stack_plugin.rs:35-40, 202-224`):**
    `run_pass` and `apply_radial_interlocking_keyways` iterate over all perimeters in `world.perimeters`. Because `SliceWorld` holds up to 16 active layers, when layer $L$ is processed, layers $L-1, L-2, \dots$ still in the window are re-processed, shifting $Z$ multiple times and repeatedly modulating widths.
  - **Aero-Thermal Shield Recursive Explosion (`aero_thermal.rs:35-80`):**
    Spawned windbreak shields have `concentric_ring_index: 0`. Since `run_pass` selects all entities with `concentric_ring_index == 0`, on subsequent layers it treats the previous shields as outer walls, generating shields of shields.

### 4.7 Hot Path 7: Export Valid Flashforge `.gx` Container & Indexed `.vir` Packet Stream
- **Specification Authority:** System Architecture Spec Section 4, Technical White Paper Section 6.
- **Implemented Files:** `crates/tessera-export/src/gx_header.rs`, `crates/tessera-export/src/vir_container.rs`, `crates/tessera-export/src/gcode_writer.rs`.
- **Findings:**
  - `GxHeader::build_gx` correctly writes the ASCII `xgcode 1.0` header, aligns to 4 bytes, writes the 32-byte binary metadata table with marker `0x58473031`, inserts the 9600-byte RGB565 thumbnail slot, and appends the raw G-code text.
  - The embedded thumbnail is generated as a solid test color (`make_solid_test_thumbnail`) rather than rendering sliced contours.
  - `VirWriter` and `VirReader` implement the exact specification: magic `VIRC`, 32-byte per-layer offset table, 132-byte packet records, magic `VEND`, and Castagnoli CRC-32C verification.
  - For large models (3D Benchy has ~25,000+ spline packets), `vir_writer.finish()` materializes a single contiguous `Vec<u8>` (~3.5 MB), which works but must be managed carefully alongside other buffers to respect the 16 MB arena ceiling.

---

## 5. Architectural Recommendations for Clean-Room Pure Rust Optimizations

1. **Auto-Centering & Negative Coordinate Support in `stl_parser.rs` / `ingest_vault.rs`:**
   - In Pass 1 of `ingest_vault.rs`, track the model's bounding box $[x_{\min}, x_{\max}, y_{\min}, y_{\max}, z_{\min}, z_{\max}]$.
   - Calculate auto-centering offsets: $dx = 110.0 - 0.5(x_{\min} + x_{\max})$, $dy = 110.0 - 0.5(y_{\min} + y_{\max})$, $dz = -z_{\min}$.
   - In `stl_parser.rs`, remove the raw `c < 0.0` rejection during Pass 1, or accept an optional translation offset `[f32; 3]` applied prior to validation and quantization.
2. **True Out-of-Core Radix Acceleration in `pipeline.rs`:**
   - Actually execute `pass2_radix_scatter_and_vault` to order triangles by $Z_{\min}$.
   - Replace the $O(N)$ linear triangle search in `slice_vslab_layer` with a binary search / bucket lookup: start at bucket $\max(0, (z - \Delta z_{\max}) / 200)$ and terminate immediately when $Z_{\min} > z_{\text{layer}}$.
3. **True Out-of-Core Streaming Export in `vectra-cli`:**
   - Stream G-code layer-by-layer directly to disk/file writer or incremental buffer instead of collecting all 240 layers into `all_layer_beads`.
   - Update `PrintEstimator` to provide incremental per-layer estimation.
4. **Fix Sliding Window Entity Scoping in Slicer Passes:**
   - Add `if meta.layer_index != layer_index { continue; }` guards to `BrickStackPerimeterPass::run_pass`, `apply_radial_interlocking_keyways`, and `AeroThermalWindbreakPass::run_pass`.
   - Assign windbreak shields a distinct concentric ring index (e.g. 250) or role tag check to prevent recursive shielding.
5. **Implement True Complementary Scarf Seams:**
   - Measure arc-length backwards along the loop for exactly `scarf_length_mm` ($4.0\text{ mm}$), applying a complementary up-ramp ($0 \to 1.0$) at the loop start and down-ramp ($1.0 \to 0$) at the loop end with the $3.5^\circ$ slope angle.
6. **Implement Analytical TPMS Schwarz Diamond Surface:**
   - Replace the 2D scanlines with 2D Marching Squares evaluation of $\cos(kx)\cos(ky)\cos(kz) - \sin(kx)\sin(ky)\sin(kz) = 0$, matching `GyroidLatticeInfillPass`.
