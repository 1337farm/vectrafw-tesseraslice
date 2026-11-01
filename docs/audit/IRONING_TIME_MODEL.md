# Ironing Time Model — Why Top-Ironing Is Time-Blind (Design Doc, No Code Changes)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Scope: **Reads only + this new docs file.** No source modified, no heavy slices run.
Read basis:
- `crates/tessera-slicer/src/ironing.rs:32-40` (defaults)
- `crates/tessera-slicer/src/ironing.rs:55-67` (top-only predicate + empty guards)
- `crates/tessera-slicer/src/pipeline.rs:2038` (gating) — task brief cited this as
  `pipeline.rs:2011-2013`; the gating block has since shifted to line 2038
  (fan-PWM code now occupies 2011-2013). Quoted verbatim below.
- `docs/audit/Q6_TIMING.md` (fast-gate context: cube-only gate, benchy is nightly)

## 1. Why top-ironing is time-blind

Three parameters are fixed at construction and never adapt to region size,
curvature, or a time budget:

```rust
// ironing.rs:33-40
Self {
    line_spacing_mm: 0.10,              // 0.10 mm tight pass spacing
    flow_ratio: 0.10,                   // 10% low-flow extrusion
    speed_mm_s: 20.0,                   // 20 mm/s ironing feedrate
    raster_angle_rad: PI as f64 * 0.25, // 45 degrees
}
```

Gating is binary — on/off per layer, with no area, length, or time term:

```rust
// ironing.rs:55-57
pub fn is_top_layer(layer_index: u32, total_layers: u32) -> bool {
    total_layers > 0 && (layer_index + 1) >= total_layers
}
```

```rust
// pipeline.rs:2037-2039
// 9b. Top-surface micro-planarizing ironing
if self.profile.enable_ironing && IroningPass::is_top_layer(layer_index, total_layers) {
    let ironing_pass = IroningPass::new(IroningConfig::new_default());
```

Consequences:

1. **Spacing fixed at 0.10 mm.** Pass count scales as `1/spacing` regardless of
   how large the top face is. A 2× larger face in each axis costs ~4× the passes.
2. **Flow fixed at 10%.** Cosmetic finish is assumed uniform; flat interior
   regions that are already smooth pay the same extrusion cost as rough edge
   zones.
3. **Speed fixed at 20 mm/s.** No feedrate uplift on long straight passes, no
   slowdown budget near edges — `time = length / 20` unconditionally.
4. **Top-only, all-or-nothing.** `is_top_layer` fires on the terminal layer only;
   every island contour on that layer gets fully rastered
   (`pipeline.rs:2040-2042` loops `contours.iter()` with no area filter).
5. **Empty guards are degenerate-only, not budget guards.** The only early-outs are:
   ```rust
   // ironing.rs:66-68
   if n_verts < 3 || self.config.line_spacing_mm <= 0.01 {
       return Vec::new();
   }
   // ...
   // ironing.rs:89-91
   if max_c <= min_c {
       return Vec::new();
   }
   ```
   plus the sub-segment skip `if (s1 - s0) <= 0.05 { continue; }`
   (`ironing.rs:127-129`). None considers cumulative length, area, or elapsed time.

So cost grows silently with top-face area while quality benefit concentrates at
edges and defect bands — the definition of time-blind.

## 2. Time model: `time = path_length / speed`

### 2.1 Estimate formula (no slicer run needed)

For a raster at spacing `s` (mm) over a solid top area `A` (mm²), ignoring edge
clipping and turnaround overhead:

```
N_passes  ≈ W_n / s            # W_n = extent along the raster normal (mm)
L_pass    ≈ A / W_n            # mean chord length along raster direction (mm)
path_length L ≈ N_passes * L_pass ≈ A / s
ironing_time T ≈ L / v = A / (s * v)
```

with `s = 0.10 mm`, `v = 20.0 mm/s` from `IroningConfig::new_default()`:

```
T ≈ A / (0.10 * 20.0) = A / 2.0   seconds,  A in mm²
  ≈ 0.50 s per mm² of top face
```

Additive overheads (upper bound, still analytic — no run required):

```
T_total ≈ A/(s*v) + N_passes * t_turn + N_travel * L_travel / v_travel
```

`t_turn`, `L_travel`, `v_travel` are left symbolic: the `.vir` format stores no
travel moves (audits derive travel from packet-to-packet jumps), so travel cost
is estimated, not measured, in this doc.

### 2.2 Worked anchor: 20 mm calibration cube top

`tests/fixtures/calibration_cube.stl`, top face `A ≈ 20 × 20 = 400 mm²`:

```
L ≈ 400 / 0.10 = 4000 mm of ironing extrusion
T ≈ 4000 / 20.0 = 200 s  (≈ 3 min 20 s)
```

That single top layer costs ~3 minutes of nozzle time — on a part whose entire
Q6 fast gate (census tests + `census_audit` on the same cube) is quoted at ~5 s
wall-clock in `docs/audit/Q6_TIMING.md:44-52`. Print-time scale dwarfs audit-time
scale; the model makes that visible without running any slice.

Scaling table (analytic, `T = A/2` seconds):

| Top face | A (mm²) | L ≈ A/0.10 (mm) | T ≈ L/20 (s) |
|----------|---------|-----------------|--------------|
| 10×10 cube | 100 | 1000 | 50 |
| 20×20 cube | 400 | 4000 | 200 |
| 40×40 plate | 1600 | 16000 | 800 (~13 min) |
| Benchy deck (order ~1500 mm² solid top fragments) | ~1500 | ~15000 | ~750 (estimate only — **no benchy run performed**) |

## 3. Per-region budget proposal (design only — not implemented)

Goal: keep edge/cosmetic benefit, cut flat-interior waste. All thresholds are
proposed defaults for future work; **no code in this change implements them.**

1. **Edges-first band priority.**
   - Rasterize an outer band of width `b = 1.5 mm` (tunable, ~1 nozzle-tip
     diameter + margin) along every top contour first.
   - Band area `A_band ≈ P * b` (`P` = top perimeter) gets full 0.10 mm spacing.
   - Interior `A - A_band` is ironed only if budget remains (see cap below).
   - Rationale: visual defects (stringing scars, wall-ridge shadows) concentrate
     within ~1 mm of the perimeter; flat centers are already specular after the
     solid roof.
2. **Skip-flat curvature / defect threshold.**
   - Skip interior scan lines whose chord is straight within `κ_max` AND whose
     underlying roof coverage is already full (future metric: local
     `miss_frac == 0` on the roof layer from `layer_proof_audit` semantics).
   - Proposed: skip a pass segment when its clipped chord length `< 2.0 mm`
     (stub) or when the whole scan line deviates `< 0.02 mm` from the ideal
     plane over its length — i.e. nothing to planarize.
   - Short-chord stubs (`s1 - s0 <= 0.05` already skipped at `ironing.rs:127`)
     stay skipped; raise the stub cutoff to `0.40 mm` (≈ one nozzle width) for
     ironing only, since sub-width dabs do not planarize.
3. **Max time-per-area cap (`T_cap`).**
   - Proposed default: `T_cap = 0.15 s/mm²` (≈ 30% of today's `0.50 s/mm²`).
   - Enforcement order: edges band first, then longest-defect interior chords,
     stop when `Σ L_i / v ≥ T_cap * A`.
   - Equivalent pass-budget form: `L_budget = v * T_cap * A = 20 * 0.15 * A = 3.0 * A`
     mm of extrusion per mm² of top face — i.e. effective spacing no finer than
     `A / L_budget ≈ 0.33 mm` on average once the cap binds.
   - Oversize faces degrade gracefully (coarser interior) instead of linearly
     exploding print time; the cap is reported per layer so profiles can tune it.

Future wiring (not done here): thread `T_cap`, `b`, `κ_max` through
`IroningConfig` + `pipeline.rs:2038` gating, and emit `Ironing::Pass` beads with
a `skipped_by_budget` counter for audit.

## 4. Three-step verification (quoted commands, no benchy run)

All steps reuse existing audit examples on the **calibration cube only**, per the
Q6 fast-gate context (`docs/audit/Q6_TIMING.md:67-70`: cube-gated, benchy is
nightly/on-demand from `/tmp`). Quote — do not execute benchy; cube commands are
quoted for the implementer and were **not** re-run in this docs-only change.

- **Step 1 — surface metric baseline (cube top, `dimension_audit`-style).**
  Existing tool reports outer-wall centerline inset histogram
  (`dimension_audit.rs:124-127`):
  ```
  outer-wall inset audit: n=... mean=+/-... std=... p50=... p95=... (target 0.0 = centerline w/2 inside)
  ```
  with gate `|mean| <= 0.08 and p95 <= 0.15` (`dimension_audit.rs:133-143`).
  Quoted command:
  ```bash
  export PATH=/home/dan/.cargo/bin:$PATH
  cd /home/fff/vectrafw-tesseraslice
  cargo run -p vectra-cli --example dimension_audit -- tests/fixtures/calibration_cube.stl "fast prototype, structural"
  ```
  Procedure after a future budget implementation: run with ironing on vs. off,
  restrict comparison to the top layer's `Perimeter::Outer` vertices, and require
  the gate to stay `DIMENSION-AUDIT: PASS` with `|Δmean| < 0.02` — edges-first
  must not shift walls.
- **Step 2 — coverage / phantom check (cube, `layer_proof_audit`).**
  Existing tool emits per-layer `LayerProof` with `miss_frac / phantom_frac /
  double_frac` over a 0.10 mm probe grid capped at 400×400
  (`layer_proof_audit.rs:36-39`, summary at `:350-366`):
  ```bash
  export PATH=/home/dan/.cargo/bin:$PATH
  cd /home/fff/vectrafw-tesseraslice
  VECTRA_FULL_LAYER_BEADS=1 cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/opencode/cube_iron_proof.json "fast prototype, structural"
  ```
  Procedure: compare top-layer `miss_frac` (must not regress — interior skips
  must already be covered by the roof) and `phantom_frac` (ironing beads outside
  the cross-section bbox count as phantom; the edges-first band must keep
  `phantom_frac ≈ 0`). Note the tool's phantom-only branch: "Probe bbox:
  cross-section contours when present, else bead extents (phantom-only audit over
  void)" (`layer_proof_audit.rs:181-183`).
- **Step 3 — analytic time assertion (no slice).**
  Compute `T_predicted = A_top / (s*v)` from the top contour area at the layer
  mid-plane and assert the budgeted run satisfies `T_actual ≤ T_cap * A_top`
  with `T_cap = 0.15 s/mm²`, while steps 1–2 still pass. `T_actual` is derived
  from emitted `Ironing::Pass` bead lengths (`Σ segment length / 20.0 mm/s`),
  not from wall-clock — deterministic and Q6-fast-gate compatible. Cube-top
  target: `T_actual ≤ 60 s` on the 400 mm² face (vs. ~200 s today).

Explicit non-run: no `3d_benchy.stl` slice, no `benchmark_runner`, and no
`--release` audit was executed for this doc — benchy remains nightly per
`docs/audit/Q6_TIMING.md:70`.

## 5. What this change does and does not do

- DOES: add this file (`docs/audit/IRONING_TIME_MODEL.md`) with the time-blind
  diagnosis, the `T = A/(s·v)` model + cube anchor, the edges-first / skip-flat /
  time-cap proposal, and the 3-step cube-only verification plan.
- DOES NOT: modify any `.rs`, profile, or test; run any slice, audit example, or
  benchmark; touch `benchmark_summary.csv`, `CLAIMS_LEDGER.md`, or `TODO.md`.
