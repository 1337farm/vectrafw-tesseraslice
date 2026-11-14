# CLAIM-303 — Mouse-ear deflection model + bridge pins (final unfinished item)

## Unfinished-item provenance

CLAIM-297 recorded "mouse-ear deflection (r=4 mm) reshapes brim corners under
default config — bridge zeroes the radius to isolate the offset convention;
the ear logic itself is CoolingFinPass territory, untested". This claim models
and pins it.

## Real model (adhesion.rs ground truth)

1. **Ear centers** (`collect_mouse_ear_centers`): for each contour vertex with
   unit-edge vectors u1 (incoming), u2 (outgoing): a sharp CONVEX corner is
   `cross = u1×u2 > 0.05 ∧ dot = u1·u2 < 0.35`. The ear center sits at
   `corner + neck_dist · bisector`, `neck_dist = r + neck_gap` where
   `r, neck_gap` come from `CoolingFinPass::ad5m_default()` (4.0, 0.15 → 4.15)
   — HARDCODED defaults, NOT `AdhesionConfig.mouse_ear_radius_mm`.
   The bisector is the normalized sum of the two edge normals
   `n1 = (u1.y, −u1.x)`, `n2 = (u2.y, −u2.x)` (outward for CCW contours).
2. **Deflection** (`generate_brim`): a brim vertex p with `|p−c|² < r²`
   (r from `AdhesionConfig.mouse_ear_radius_mm` — a SECOND radius source) is
   moved radially: `t = c + (p−c)/|p−c| · (r + offset)`.
   Ordering hazard: the inside-part cull runs BEFORE deflection, so a deflected
   vertex can land inside the part footprint.

## Findings to pin (measured on the 10×10 square, W = 0.42)

- 4 ear centers, one per 90° corner, at ±(4.15/√2) ≈ ±2.9341 mm on the diagonals.
- Brim loop 0 corner vertex (−0.21, −0.21): |p−c| = 3.8524 < 4.0 → deflected to
  radius r + offset = 4.21 → lands at (0.0428, 0.0428) — INSIDE the part
  footprint [0,10]². This is the precise form of the CLAIM-297 finding.
- Config-coupling hazard: ear centers use `CoolingFinPass::ad5m_default()` radii
  while the deflection circle uses `AdhesionConfig.mouse_ear_radius_mm`; setting
  the latter to 0 (as CLAIM-297 did) disables deflection but the ears still
  EXIST as fins. Documented, not changed (behavioral, owner's call).

## Lean restatement (lean/SlicerAdhesion.lean new §5)

Int fixed point (milli-units for thresholds, µm for geometry):
- `earCorner crossM dotM : Bool := crossM > 50 ∧ dotM < 350` + threshold pins.
- `earDeflects d2 r2 : Bool := d2 < r2` + boundary pins (1484<1600 true,
  1600<1600 false — exact-boundary vertex is NOT deflected).
- `deflectPt px py cx cy d R : Int × Int := (cx + (px−cx)*R/d, cy + (py−cy)*R/d)`
  (exact when `d ∣ (px−cx)·R`, `d ∣ (py−cy)·R`).
- `deflect_lands_on_target_radius`: given `|p−c|² = d²`, `0 < d`, divisibility,
  the deflected point satisfies `|t−c|² = R²` (algebra via
  `Int.mul_mul_mul_comm` + `Int.eq_of_mul_eq_mul_right`; no Mathlib).
- `deflect_pin`: p=(3,4), c=(0,0), d=5, R=10 → t=(6,8) (3-4-5 triangle, exact).
- `ear_bisector_outward`: for CCW unit edges the normal sum points outward
  (structural, on given unit vectors as Int pairs; the 90°-corner case pinned
  exactly: n1+n2 = (−1,−1) for the (0,0) corner).

## Bridge (crates/vectra-cli/tests/lean_contract_bridge.rs)

New `mouse_ear_pins(&pins)` stitch: real `AdhesionPass` with
`mouse_ear_radius_mm: 4.0` (default) + `generate_brim` on the 10×10 square:
- loop-0 corner vertex deflected: |t−c| ≈ 4.21 (1e-6), collinear with the
  corner diagonal;
- non-corner vertices unchanged (|p−c| > r);
- loop 2 (offset 1.05): corner vertex |p−c| = (2.9341−1.05)·√2 ≈ 2.664 < 4 →
  deflected to 5.05;
- ear-center count 4 and |center−corner| ≈ 4.15 (1e-6) via re-derived centers
  (the collector is private — derive expected centers from the documented rule
  and assert the DEFLECTED radii against them);
- the inside-footprint quirk asserted explicitly (t.x > 0 for the (0,0) corner
  loop-0 vertex) with a comment marking it as recorded behavior.

## Guards

- No changes to `adhesion.rs` / `cooling_fins.rs` (behavioral quirk documented,
  not "fixed" — deflection-into-footprint is owner's-call territory).
- All gates: lake build, golden diff, bridge debug+release, formal 5/5, suite 6/6.
