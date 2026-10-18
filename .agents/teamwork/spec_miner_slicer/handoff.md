# Handoff Report: TesseraSlice & Export Pipeline Gap Audit

**Agent:** `spec_miner_slicer` (Archetype: `teamwork_preview_spec_miner`)  
**Recipient:** `parent` (`868d4479-e99f-45d1-b7d2-9472458a6bf3`)  
**Date:** 2026-10-18  
**Report Type:** Hard (Task complete)

---

## 1. Observation

1. **Test Suite Verification:**
   - Ran `cargo test --workspace` via background task. Exited with code 0.
   - All 30 unit tests in `vectra_motion`, 16 in `vectra_mcu_main`, 10 in `vectra_mcu_tool`, 12 in `vectra_safety`, 23 in `vectra_host`, and 1 in `tests/full_stack_integration.rs` passed cleanly with 0 compiler warnings.
2. **3D Benchy Model Inspection:**
   - Checked `tests/fixtures/3d_benchy.stl` properties via python struct parsing:
     - Total triangles: 225,706.
     - File size: 11,285,384 bytes (~11 MB).
     - Coordinate bounding box: $X \in [-29.176, 30.825]\text{ mm}$, $Y \in [-15.502, 15.502]\text{ mm}$, $Z \in [0.0, 48.0]\text{ mm}$.
3. **Black-Box Slicing Execution on 3D Benchy:**
   - Executed: `cargo run -p vectra-cli -- slice tests/fixtures/3d_benchy.stl /tmp/benchy.gx`
   - Command exited with code 1.
   - Verbatim stdout/stderr output:
     ```
     Slicing 'tests/fixtures/3d_benchy.stl' with intent 'fast prototype, structural'...
     Slicing failed: Failed feeding STL chunk to vault pass 1
     ```
4. **Binary STL Coordinate Bounds Checker:**
   - `crates/tessera-slicer/src/stl_parser.rs:171-174`:
     ```rust
     if c < 0.0 || c > 220.0 {
         return Err(StlParseError::CoordinateOutOfBounds);
     }
     ```
   - Clamping in `crates/tessera-slicer/src/ingest_vault.rs:47`:
     ```rust
     let q = |v: f32| (v.clamp(0.0, 262.14) * 250.0) as u16;
     ```
5. **Radix Sorter Bypassed in CLI:**
   - In `crates/vectra-cli/src/lib.rs:180-201`:
     Pass 1 feeds chunks to `vault.pass1_tally_triangle(&t)`.
     Pass 2 pushes triangles to an unsorted heap vector: `triangles.push(t)`.
     `vault.pass2_radix_scatter_and_vault` is never called.
6. **Full Linear Mesh Scan on Every Layer:**
   - In `crates/tessera-slicer/src/pipeline.rs:87-93` and `crates/vectra-cli/src/lib.rs:229-235`:
     ```rust
     for tri in &triangles {
         if tri.z_min_um() <= z_um && tri.z_max_um() >= z_um {
             if let Some(seg) = intersect_triangle_at_z(tri, z_layer) {
                 segments.push(seg);
             }
         }
     }
     ```
   - Slicing 240 layers of 3D Benchy evaluates $240 \times 225,706 = 54,169,440$ triangle checks.
7. **Sliding-Window Memory Retention During Export:**
   - In `crates/vectra-cli/src/lib.rs:220, 270, 319`:
     ```rust
     let mut all_layer_beads = Vec::new();
     ...
     all_layer_beads.push(tessera_export::LayerBeads { ... });
     ...
     let gcode = gcode_writer.generate(&all_layer_beads);
     ```
   - Retains all 240 layers in memory simultaneously before G-code emission, violating the 16 MB sliding window ceiling during the export phase.
8. **Sliding-Window Re-Mutation Bugs in Slicing Passes:**
   - In `crates/tessera-slicer/src/brick_stack_plugin.rs:35-40, 202-224`, `run_pass` and `apply_radial_interlocking_keyways` filter by ring index but lack `meta.layer_index == current_layer` guards.
   - In `crates/tessera-slicer/src/aero_thermal.rs:38, 67`, spawned shields have `concentric_ring_index: 0`, causing recursive re-shielding of previously generated shields.
9. **Arachne Medial Axis Omission in Pipeline:**
   - In `crates/tessera-slicer/src/pipeline.rs:433-434`, `VariableWidthWallPass::run_pass` is called, which only clamps existing widths between $0.25\text{ mm}$ and $0.65\text{ mm}$. `generate_medial_axis_variable_bead` is never invoked in the slicing pipeline.
10. **Infill & Seam Approximations:**
    - `crates/tessera-slicer/src/infill_patterns.rs:393-420`: `SchwarzDiamond` infill emits 2D scanlines at 45°/135° with Z-phase shifting rather than evaluating the 3D TPMS Schwarz D surface equation.
    - `crates/tessera-slicer/src/scarf_seam.rs:46-63`: Only subdivides the final segment, ignores `scarf_length_mm: 4.0`, omits the 3.5° angle calculation, and lacks a complementary start ramp.

---

## 2. Logic Chain

1. **Premise:** Requirement R3 dictates that TesseraSlice must slice the official 3D Benchy model (`tests/fixtures/3d_benchy.stl`, ~225,000 triangles, 11 MB) within the 16 MB DDR3 static memory carve-out and export valid `.gcode`, `.gx` (with 80x60 RGB565 thumbnail), and indexed `.vir` containers.
2. **Step 1:** Executing `vectra-cli slice tests/fixtures/3d_benchy.stl /tmp/benchy.gx` fails immediately on the first chunk with `Failed feeding STL chunk to vault pass 1` (Observation 3).
3. **Step 2:** Tracing the error reveals that `BinaryStlStreamParser::feed_chunk` calls `parse_facet`, which rejects any coordinate with `c < 0.0 || c > 220.0` with `CoordinateOutOfBounds` (Observation 4).
4. **Step 3:** The reference 3D Benchy fixture has $X_{\min} = -29.176\text{ mm}$ and $Y_{\min} = -15.502\text{ mm}$ (Observation 2). Because real-world STL models are frequently centered at $(0, 0)$, rejecting coordinates $< 0.0$ prevents ingesting standard models unless an auto-centering offset is applied.
5. **Step 4:** In `ingest_vault.rs`, `QuantizedTriangleMicron::from_mm` clamps negative coordinates to `0.0`, which would destructively flatten centered meshes even if the parser didn't reject them.
6. **Step 5:** In `vectra-cli`, the radix scatter is bypassed, and triangle slices are stored unsorted (Observation 5), causing the layer slicer to perform 54.1 million linear triangle comparisons (Observation 6).
7. **Step 6:** In `vectra-cli`, all 240 sliced layers are accumulated in `all_layer_beads` in heap memory before invoking `gcode_writer.generate(&all_layer_beads)` (Observation 7). This defeats out-of-core memory recycling, as all beads are held in RAM simultaneously during export.
8. **Step 7:** In `SliceWorld`, `BrickStackPerimeterPass`, `apply_radial_interlocking_keyways`, and `AeroThermalWindbreakPass` operate on all entities currently in the 16-layer sliding window without layer-index guards (Observation 8), causing repeated mutations and recursive shield generation on older layers.
9. **Step 8:** `VariableWidthWallPass` medial axis bead generation is bypassed in `pipeline.rs` (Observation 9), `SchwarzDiamond` is implemented as 2D scanlines instead of 3D TPMS (Observation 10), and `ScarfJointSeamPass` lacks complementary start/end overlapping wedges (Observation 10).

---

## 3. Caveats

- **Scope:** The investigation was strictly read-only; no source code or test files were modified.
- **Hardware Simulation:** Virtual Twin and motion dynamics were evaluated through unit and integration test assertions; physical benchy motion was tested via CLI commands and test fixtures.
- **Flashforge Factory LCD Compatibility:** The `.gx` container structure was audited against the reverse-engineered 32-byte header table layout (`0x58473031`); exact compatibility with proprietary closed-source Flashforge touchscreen UI firmware revisions may depend on comment formatting order.

---

## 4. Conclusion

TesseraSlice contains solid, high-performance `#![no_std]` algorithms and data structures, but currently **cannot execute the 3D Benchy slicing and export workflow** required by Requirement R3 due to:
1. **The hard-coded non-negative coordinate check in `BinaryStlStreamParser` and lack of auto-centering in `IngestVault`.**
2. **Bypassed radix sorting in `vectra-cli` causing $O(N)$ linear scans on every layer.**
3. **In-memory accumulation of all layers during export in `vectra-cli`, violating the 16 MB ceiling.**
4. **Sliding-window re-mutation bugs in `brick_stack_plugin.rs` and `aero_thermal.rs`.**
5. **Missing medial axis invocation in `variable_width.rs`, pseudo-TPMS for Schwarz Diamond, and truncated scarf seams.**

An architectural roadmap with exact clean-room pure Rust optimization targets has been documented in `/root/code/.agents/teamwork/spec_miner_slicer/analysis.md`.

---

## 5. Verification Method

To independently verify the observations:
1. **Reproduce 3D Benchy Slicing Failure:**
   ```bash
   cargo run -p vectra-cli -- slice tests/fixtures/3d_benchy.stl /tmp/benchy.gx
   ```
   *Expected Result:* Exits with code 1 and prints `Slicing failed: Failed feeding STL chunk to vault pass 1`.
2. **Inspect 3D Benchy Coordinates:**
   ```bash
   python3 -c '
   import struct
   with open("tests/fixtures/3d_benchy.stl", "rb") as f:
       f.seek(80)
       count = struct.unpack("<I", f.read(4))[0]
       data = f.read(50)
       v0 = struct.unpack("<3f", data[12:24])
       print("Triangle 0 v0:", v0)
   '
   ```
   *Expected Result:* Shows negative coordinates (e.g. $X \approx -2.83, Y \approx -12.44$).
3. **Inspect Coordinate Rejection:**
   Inspect `crates/tessera-slicer/src/stl_parser.rs:171`.
4. **Inspect Sliding Window Re-Mutation:**
   Inspect `crates/tessera-slicer/src/brick_stack_plugin.rs:35-40` and lines `202-224` to confirm lack of `layer_index` filtering.
