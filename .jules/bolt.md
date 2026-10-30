## 2024-05-19 - Modulo in tight geometry loops
**Learning:** In the `tessera-slicer` computational geometry algorithms, there were unoptimized tight loops iterating through vertices using modulo arithmetic `(i + n - 1) % n` and `(i + 1) % n`. More importantly, because each loop evaluated both the previous edge and the next edge, every edge length and normal was being calculated twice via `sqrt_f64`.
**Action:** Unroll polygon processing loops to carry over the `current` state (coordinates, normals, edge lengths) into the next iteration as the `previous` state. Iterate to `n-1` to avoid modulo arithmetic, and process the final closing edge outside the loop.
## 2026-10-27 - Unconditional Clones in Orientation Normalization
**Learning:** Functions like `generate_multiwall_perimeters` unconditionally cloned `PolygonContour2D` structs (which contain vectors) just to pass them into orientation-fixing functions like `ensure_winding_orientation`, even when the winding was already correct.
**Action:** When a function requires a specific orientation but must not mutate the original, compute the signed area first. If the orientation is correct, use the original (by reference); if not, clone, mutate, and use the cloned reference to avoid unnecessary allocations in tight geometry loops.
## 2026-11-20 - Modulo replaced with carried previous state
**Learning:** `tessera-slicer` algorithms still had unoptimized tight loops iterating through vertices using modulo arithmetic and recalculating variables.
**Action:** Unroll polygon processing loops to carry over the `previous` state into the next iteration as `p1`.
