# Stray Veto Verify — fast fixtures (dev only, no benchy)

Date: 2026-11-01
Scope: verify stray-extrusion veto on fast fixtures WITHOUT code changes.
Gate: dev profile only, timeout 300s, no `3d_benchy.stl`.

## Method

Independent layer audit (`crates/vectra-cli/examples/audit_layer.rs`):

1. Slice the raw STL mesh at the requested layer's Z (`layer.z_mm`) via
   `ActiveSweepPlaneHorizon::advance_and_slice` + `stitch_segments_topological_fixed_point`.
2. Take `SliceJobReport.layer_beads` for that layer (with `VECTRA_FULL_LAYER_BEADS=1`
   so middle layers are present) and test every extrusion-bead segment midpoint:
   - `in_void`: even winding depth against ALL contours (inside 0, 2, ... contours = void).
     Points within 0.05 mm of any contour boundary are skipped (parity undefined on boundary).
   - `outside_hull`: inside NO depth-0 (outermost) contour. Multi-island safe —
     tests against all outer contours, not just the largest.
3. Counts are grouped by `bead.role_tag` (`BTreeMap<&str, usize>`). Empty map = zero strays.
4. Support roles (`Support::*`) are allowed in air; model roles
   (walls / skin / infill / bridge / etc.) must be zero in both maps.

Commands (from repo root `/home/fff/vectrafw-tesseraslice`, with
`export PATH=/home/dan/.cargo/bin:$PATH`):

```bash
VECTRA_FULL_LAYER_BEADS=1 cargo run -p vectra-cli --example audit_layer -- tests/fixtures/calibration_cube.stl 5
VECTRA_FULL_LAYER_BEADS=1 cargo run -p vectra-cli --example audit_layer -- tests/fixtures/generated/overhang_test.stl 5
```

Both runs use dev profile (no `--release`), per task constraint.

## Fixture 1: `tests/fixtures/calibration_cube.stl` layer 5

Raw output (tail):

```text
contour 0: n=9 area=100.00 bbox=[105.00,115.00]x[105.00,115.00] depth_all=0 depth_first=0 w_eff=5.000
layer 5 z=1.368 contours=1
largest contour: n=9 area=100.00
extrusion midpoints in expected void: {}
extrusion midpoints outside all depth-0 contours: {}
```

| role | `in_void` (midpoints in expected void) | `outside_hull` (outside all depth-0 contours) |
|------|----------------------------------------|-----------------------------------------------|
| (all roles — map empty) | 0 | 0 |

Expectation: zeros for model roles → **met** (no entries at all).

## Fixture 2: `tests/fixtures/generated/overhang_test.stl` layer 5

Raw output (tail):

```text
contour 0: n=9 area=40.00 bbox=[97.50,117.50]x[109.00,111.00] depth_all=0 depth_first=0 w_eff=1.818
layer 5 z=1.368 contours=1
largest contour: n=9 area=40.00
extrusion midpoints in expected void: {"Support::OrganicTree": 20}
extrusion midpoints outside all depth-0 contours: {"Support::OrganicTree": 20}
  Support::OrganicTree midpoint (117.31,107.28) depth=0
  Support::OrganicTree midpoint (116.45,108.15) depth=0
  Support::OrganicTree midpoint (115.22,108.15) depth=0
  Support::OrganicTree midpoint (114.35,107.28) depth=0
  Support::OrganicTree midpoint (114.35,106.05) depth=0
  Support::OrganicTree midpoint (115.22,105.19) depth=0
  Support::OrganicTree midpoint (116.45,105.19) depth=0
  Support::OrganicTree midpoint (117.31,106.05) depth=0
  Support::OrganicTree midpoint (117.26,107.41) depth=0
  Support::OrganicTree midpoint (117.26,107.41) depth=0
  Support::OrganicTree midpoint (121.10,114.14) depth=0
  Support::OrganicTree midpoint (119.97,115.27) depth=0
  Support::OrganicTree midpoint (118.37,115.27) depth=0
  Support::OrganicTree midpoint (117.23,114.14) depth=0
  Support::OrganicTree midpoint (117.23,112.53) depth=0
  Support::OrganicTree midpoint (118.37,111.40) depth=0
  Support::OrganicTree midpoint (119.97,111.40) depth=0
  Support::OrganicTree midpoint (121.10,112.53) depth=0
  Support::OrganicTree midpoint (121.13,114.07) depth=0
  Support::OrganicTree midpoint (121.13,114.07) depth=0
```

| role | `in_void` | `outside_hull` |
|------|-----------|----------------|
| `Support::OrganicTree` (support, allowed in air) | 20 | 20 |
| all model roles (walls / skin / infill / bridge / ...) | 0 | 0 |

Expectation: support roles may be in air; model roles must be zero → **met**
(no model-role entries in either map).

## Verdict

**Veto holds: YES.**

- `calibration_cube.stl` layer 5: `in_void = {}`, `outside_hull = {}` — zero stray midpoints.
- `overhang_test.stl` layer 5: only `Support::OrganicTree = 20` in both maps (depth=0 examples listed above);
  zero model-role strays.

No code modified. No other files touched. Benchy not run per task scope.
