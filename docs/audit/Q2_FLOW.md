# Q2 Flow-Aware Measurement Audit

## 1. Method

Run the flow-aware `dimension_audit` example (no code changes) against the
calibration cube fixture:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run -p vectra-cli --example dimension_audit -- tests/fixtures/calibration_cube.stl
```

What the audit does (`crates/vectra-cli/examples/dimension_audit.rs:95-108`):

- For each `Perimeter::Outer` bead vertex, computes signed distance `s` to the
  mesh cross-section at bead-mid `z` (negative = inside).
- Correct target is `s* = -w/2` (centerline half a width inside), NOT on the line.
- Reports histogram of `off = s + w/2` (mean/std/p50/p95/min/max).
- Gate (`dimension_audit.rs:131-143`): `|mean| <= 0.08` and `|p95| <= 0.15`
  suggests correct inset; larger means ring0-clone overflow
  (centerline on silhouette => mean ~ +w/2).

## 2. Cube dimension numbers (measured 2026-11-01, dev profile)

Raw output:

```
outer-wall inset audit: n=807 mean=-0.0142 std=0.0582 p50=-0.0200 p95=+0.0200 min=-0.2100 max=+0.2145 (target 0.0 = centerline w/2 inside)
  Perimeter::Outer n=807 mean_offset=-0.0142
DIMENSION-AUDIT: PASS
```

Matches prior baseline (n=807, mean ≈ -0.0142). Gate passes:
`|mean| = 0.0142 <= 0.08`, `|p95| = 0.0200 <= 0.15`.

## 3. Code table — where flow/width multipliers are applied

All quoted lines verbatim from current tree (no modifications made).

### 3a. `AdaptiveWidthConfig` defaults (`crates/tessera-slicer/src/intent_solver.rs:144-185`)

```rust
pub struct AdaptiveWidthConfig {
    /// Multiplier for inner wall width (default 1.0). >1.0 reduces wall count by making walls wider.
    /// Typical range: 0.8..1.5. Values >1.0 reduce wall count on narrow features.
    pub inner_wall_width_multiplier: f32,
    /// Multiplier for bridge line width (default 0.8). Narrower bridges sag less and cool faster.
    /// Typical range: 0.5..1.0.
    pub bridge_width_multiplier: f32,
    /// Multiplier for overhang perimeter width (default 0.9). Narrower overhangs sag less.
    /// Typical range: 0.7..1.0.
    pub overhang_width_multiplier: f32,
    /// Multiplier for sparse infill width (default 1.2). Wider infill = stronger parts, faster print.
    /// Typical range: 1.0..1.5.
    pub infill_width_multiplier: f32,
    /// Multiplier for solid skin width (default 1.0).
    /// Typical range: 0.8..1.2.
    pub skin_width_multiplier: f32,
    /// Maximum volumetric flow rate (mm³/s) the extruder can sustain.
    /// When exceeded, speeds are automatically reduced to stay within capacity.
    /// Typical: 12-15 mm³/s for 0.4mm nozzle with standard hotend.
    pub max_volumetric_flow_mm3_s: f32,
    /// Enable multi-pass bridging: first pass every-N lines for cooling, then fill.
    pub bridge_multi_pass: bool,
    /// First pass density for multi-pass bridges (every N lines). 2 = every other, 3 = every third.
    pub bridge_first_pass_stride: u8,
    /// Second pass fills remaining gaps with normal bridge settings.
    pub bridge_second_pass: bool,
}
```

```rust
impl Default for AdaptiveWidthConfig {
    fn default() -> Self {
        Self {
            inner_wall_width_multiplier: 1.0,
            bridge_width_multiplier: 0.8,
            overhang_width_multiplier: 0.9,
            infill_width_multiplier: 1.2,
            skin_width_multiplier: 1.0,
            max_volumetric_flow_mm3_s: 14.0,
            bridge_multi_pass: true,
            bridge_first_pass_stride: 2,
            bridge_second_pass: true,
        }
    }
}
```

Role dispatch (`crates/tessera-slicer/src/pipeline.rs:810-829`):

```rust
    fn effective_width_for_role(&self, role_tag: &str) -> f64 {
        let base_width = self.profile.inner_wall_width_mm as f64;
        let aw = &self.profile.adaptive_width;

        if role_tag.starts_with("Bridge::") {
            base_width * (aw.bridge_width_multiplier as f64)
        } else if role_tag.starts_with("Perimeter::Overhang") {
            base_width * (aw.overhang_width_multiplier as f64)
        } else if role_tag.starts_with("Infill::") && !role_tag.starts_with("Infill::Solid") {
            base_width * (aw.infill_width_multiplier as f64)
        } else if role_tag.starts_with("Skin::") || role_tag.starts_with("Infill::Solid") {
            base_width * (aw.skin_width_multiplier as f64)
        } else if role_tag.starts_with("Perimeter::Inner")
            || role_tag.starts_with("Perimeter::HoleInner")
            || role_tag.starts_with("Perimeter::Brick") {
            base_width * (aw.inner_wall_width_multiplier as f64)
        } else {
            base_width
        }
    }
```

### 3b. Brick `wall_w = base * flow_mult` (`crates/tessera-slicer/src/pipeline.rs:1474-1479` + store at 1498)

```rust
                let wall_w = (if ring == 0 {
                    self.profile.outer_wall_width_mm as f64
                } else {
                    // Use adaptive inner wall width multiplier for inner walls
                    self.effective_width_for_role("Perimeter::Inner")
                }) * flow_mult;
```

with `flow_mult` sourced just above (`pipeline.rs:1457-1472`):

```rust
                let (z_perim, h_perim, flow_mult) = if num_brick_specs > 0 {
                    if let Some(spec) = brick_schedule[..num_brick_specs]
                        .iter()
                        .find(|s| s.perimeter_index as usize == ring)
                    {
                        (
                            spec.z_elevation_mm as f64,
                            spec.layer_thickness_mm as f64,
                            spec.flow_multiplier as f64,
                        )
                    } else {
                        (z_mm, h_mm, 1.0)
                    }
                } else {
                    (z_mm, h_mm, 1.0)
                };
```

and stored into every vertex (`pipeline.rs:1492-1500`):

```rust
                let mut vertices: Vec<BeadVertex> = vertices_2d
                    .iter()
                    .map(|p| BeadVertex {
                        x: p[0],
                        y: p[1],
                        z: z_perim,
                        width_mm: wall_w,
                        height_mm: h_perim,
                    })
```

### 3c. Bridge `width * flow_ratio` (`crates/tessera-slicer/src/bridging.rs:269`, default at `:47`)

```rust
        let bridge_width = width_mm * (self.config.flow_ratio as f64);
```

Default (`bridging.rs:41-52`):

```rust
            min_span_length_mm: 1.0,
            anchor_length_mm: 1.5,
            speed_multiplier: 0.50, // 50% nominal speed
            part_fan_pwm: 255,      // 100% centrifugal blower fan
            flow_ratio: 0.85,       // 85% flow ratio
            multi_pass: true,
            first_pass_stride: 2,
            second_pass: true,
```

### 3d. Ironing `height * flow_ratio` (`crates/tessera-slicer/src/ironing.rs:146-164`, default at `:36`)

```rust
                beads.push(ExtrusionBeadComponent {
                    vertices: vec![
                        BeadVertex {
                            x: from[0],
                            y: from[1],
                            z: z_mm,
                            width_mm: spacing,
                            height_mm: layer_height_mm * self.config.flow_ratio,
                        },
                        BeadVertex {
                            x: to[0],
                            y: to[1],
                            z: z_mm,
                            width_mm: spacing,
                            height_mm: layer_height_mm * self.config.flow_ratio,
                        },
                    ],
                    is_closed_loop: false,
                    role_tag: "Ironing::Pass",
                });
```

Default (`ironing.rs:33-40`):

```rust
            line_spacing_mm: 0.10,              // 0.10 mm tight pass spacing
            flow_ratio: 0.10,                   // 10% low-flow extrusion
            speed_mm_s: 20.0,                   // 20 mm/s ironing feedrate
            raster_angle_rad: PI as f64 * 0.25, // 45 degrees
```

### 3e. Summary table

| Role | Multiplier | Default | Where applied |
|---|---|---|---|
| `Perimeter::Inner` / `HoleInner` / `Brick` | `inner_wall_width_multiplier` | 1.0 | `pipeline.rs:825` via `effective_width_for_role`, then `* flow_mult` at `pipeline.rs:1474-1479` for brick rings |
| `Perimeter::Outer` (brick path) | brick `spec.flow_multiplier` | 1.0 (no-spec fallback) | `pipeline.rs:1465`, `wall_w = outer_wall_width * flow_mult` at `1474-1479`, stored as `width_mm: wall_w` at `:1498` |
| `Bridge::Line` | `BridgeConfig::flow_ratio` × `AdaptiveWidthConfig::bridge_width_multiplier` (0.8, via `effective_width_for_role`) | flow_ratio 0.85 | `bridging.rs:269` (`bridge_width = width_mm * flow_ratio`) |
| `Perimeter::Overhang::*` | `overhang_width_multiplier` (0.9) then `overhanging_flow_ratio` (0.92) post-scale | 0.9 / 0.92 | `pipeline.rs:817` then `pipeline.rs:1616-1618`: `v.width_mm *= cfg.overhanging_flow_ratio as f64;` |
| `Infill::Sparse` (non-solid) | `infill_width_multiplier` | 1.2 | `pipeline.rs:818-819` |
| `Skin::Solid*` / `Infill::Solid` | `skin_width_multiplier` | 1.0 | `pipeline.rs:820-821` |
| `Ironing::Pass` | `IroningConfig::flow_ratio` (applied to **height**, not width) | 0.10 | `ironing.rs:153,160` (`height_mm: layer_height_mm * self.config.flow_ratio`) |

Overhang flow default (`intent_solver.rs:310`): `overhanging_flow_ratio: 0.92`.

### 3f. Flow-aware header already in the audit tool

`dimension_audit.rs:7-8` already documents the contract:

```rust
//! Flow-aware: uses `v.width_mm` (already `base*flow_mult`) and tolerance
//! `tol = base + k*(flow-1)*w`.
```

and the per-vertex use (`dimension_audit.rs:99-101`):

```rust
            for v in &b.vertices {
                let s = signed_distance(v.x, v.y, &contours);
                let off = s + 0.5 * v.width_mm;
```

## 4. Proposed flow-aware tolerance

```
tol(flow) = base + k * (flow - 1) * w
```

- `w` = bead width used at that vertex (i.e. `v.width_mm`).
- `flow` = effective flow multiplier at that vertex
  (brick `spec.flow_multiplier`; bridge `flow_ratio`; overhang
  `overhanging_flow_ratio`; 1.0 elsewhere).
- Fitted starting values (cube-only fit, NOT benchy-refined):
  - `base = 0.08` — taken directly from the existing `dimension_audit`
    mean gate (`tol_mean = 0.08` at `dimension_audit.rs:133`).
  - `k = 1.0` — initial slope; dimensionally `tol` scales 1:1 with the
    flow-induced width error `(flow-1)*w` until benchy data says otherwise.
  - To be refined by benchy: re-fit `base`/`k` against the benchy
    `dimension_audit` spread (overhangs + bridges exercise `flow != 1`
    paths the cube never hits), then pin the fitted pair in a test.

Worked check on today's cube (outer walls, `flow = 1.0`):
`tol = 0.08 + 1.0 * 0.0 * w = 0.08`; measured `|mean| = 0.0142 <= 0.08` → PASS.

## 5. CRITICAL: `v.width_mm` is already flow-scaled — audit must use it, never nominal

`v.width_mm` carries the product of the base profile width, the
`AdaptiveWidthConfig` role multiplier, AND the per-bead flow multiplier
(brick `flow_mult`, overhang post-scale, bridge `flow_ratio`). The audit
offset `off = s + 0.5 * v.width_mm` (`dimension_audit.rs:101`) is therefore
already flow-correct. Using any nominal width
(`outer_wall_width_mm` / `inner_wall_width_mm` / `effective_width_for_role`
without the flow factor) would double-count or drop the flow term and bias
the inset by `(flow-1)*w/2` — e.g. ~0.03 mm on an overhang wall at 0.92 flow.
Always read the width from the bead vertex; never reconstruct it from the profile.
