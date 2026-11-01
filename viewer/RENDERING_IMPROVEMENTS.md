# Rendering Improvements Plan

## Issues Identified

### 1. Bead Profile Accuracy
**Current**: 7-point profile (PROFILE in bead_material.js) - simplified FDM bead shape
**Issue**: Real FDM beads have:
- Flat bottom (contact with previous layer)
- Rounded shoulders with specific radius
- Flat top (nozzle flattening)
- Rounded side walls with specific corner radius
- Different shapes for outer/inner walls vs infill vs bridges

### 2. Seam Rendering Issues
**Current**: 
- Seam start/end markers are just visual indicators (spheres/cubes)
- No actual bead geometry modification at seam start/end
- No pressure blob at seam start, no taper at seam end
- Seam markers don't correspond to actual bead geometry

**Should implement**:
- Actual bead geometry at seam start: pressure blob (bulge)
- Seam end: tapered bead with reduced flow
- Seam markers should correspond to actual bead geometry
- Support for different seam types (aligned, random, rear, nearest)

### 3. Bridge Rendering
**Issues**:
- Bridges rendered with same profile as walls
- No sag visualization
- No cooling visualization
- Incorrect width (bridges should be narrower)
- No thermal gradient visualization

**Should implement**:
- Bridge-specific profile (flatter, slightly sagged)
- Visual sag (catenary curve)
- Cooling gradient (hot to cold color)
- Support for multiple bridge passes

### 4. Travel Move Visualization
**Current**: Simple lines with color coding
**Issues**:
- No ooze visualization
- No retraction visualization
- No wipe/coast visualization
- No Z-hop visualization

### 5. Overhang Visualization
**Issues**:
- No droop visualization
- No support interface visualization
- No cooling fan effect visualization

### 6. Color Coding
Current role-based colors are hardcoded in index.html. Need better scheme:
- Outer wall: Distinct, high contrast
- Inner wall: Distinct from outer
- Infill: Subtle, not distracting
- Bridges: High visibility
- Overhangs: Warning color
- Support: Distinct from model
- Travel: Subtle, semi-transparent
- Seam markers: Clear but not distracting

## Implementation Plan

### Phase 1: Bead Profile Enhancement
1. Update `bead_material.js` PROFILE with anatomically correct FDM bead shape
2. Add different profiles for different roles (wall, infill, bridge, overhang)
3. Update vertex shader to handle multiple profiles

### Phase 2: Seam Rendering
1. Implement actual seam geometry in bead_physics.js
2. Add seam start bulge (pressure blob)
3. Add seam end taper
3. Update seam markers to match actual geometry
4. Add support for different seam types

### Phase 3: Bridge Rendering
1. Add bridge-specific profile in bead_material.js
2. Implement sag visualization in bead_physics.js
3. Add thermal gradient coloring for bridges
4. Bridge-specific cooling visualization

### Phase 4: Travel Move Enhancement
1. Ooze visualization (travel moves with ooze show faint lines)
2. Retraction visualization (small blob at retraction points)
3. Z-hop visualization (vertical lines)
3. Wipe/coast visualization

### Phase 5: Overhang & Support Visualization
1. Overhang droop visualization
4. Support interface visualization
4. Cooling fan effect visualization

### Phase 6: Color System Overhaul
1. Role-based color palette with better contrast
5. Support for color-blind modes
5. Per-role opacity control
5. Heatmap modes for different physical properties

### Phase 6: Travel Move Enhancement
1. Retraction visualization
2. Z-hop visualization
3. Coast/wipe visualization
4. Ooze trail visualization

## Implementation Priority

### High Priority (Fix first)
1. ✅ Bead profile accuracy - fundamental to all rendering
2. ✅ Seam rendering - most visible quality issue
3. ✅ Bridge rendering - often problematic prints

### Medium Priority
4. Travel move enhancement
5. Overhang/support visualization
6. Color system overhaul

### Lower Priority
7. Advanced features (seam types, advanced bridging, etc.)

## Technical Implementation Notes

### Bead Profile Structure
The current 7-point profile should be replaced with a more anatomically correct FDM bead profile:
```
[-1.0, 0.00]  // left bottom corner
[-1.0, 0.10]  // left wall start
[-1.0, 0.60]  // left wall mid
[-0.70, 0.85] // left shoulder
[ 0.00, 1.00] // top center
[ 0.70, 0.85] // right shoulder
[ 1.00, 0.60] // right wall mid
[ 1.00, 0.10] // right wall start
[ 1.00, 0.00] // right bottom corner
```

### Profile for Different Roles
- **Wall (outer/inner)**: Standard FDM profile with slight shoulder
- **Infill**: Flatter profile, wider, lower
- **Bridge**: Flatter, slight sag, narrower
- **Overhang**: Slight droop, wider base
- **Support**: Very flat, wide base
- **Bridge support interface**: Special interface pattern

### Shader Updates Needed
1. Support multiple profiles per layer
2. Profile selection via instance attribute
3. Smooth transitions between profiles at boundaries

### Seam Geometry
```javascript
// Seam start: pressure blob
bulge_start = 1.0 + 0.3 * (1 - exp(-distance / 1.0))

// Seam end: taper
flow_taper = 1.0 - 0.5 * (1 - exp(-distance / 0.8))
width_taper = flow_taper
```

### Bridge Sag Formula
```javascript
// Catenary approximation for bridge sag
sag = (span_length^2) / (8 * tension_factor)
tension_factor = nozzle_temp_factor * material_factor * cooling_factor
```

### Travel Move Visualization
- Ooze: faint semi-transparent lines with gradient opacity
- Retraction: small sphere at retraction point
- Z-hop: dashed vertical line
- Wipe/coast: fade-out trail

### Color Palette (Accessibility-Friendly)
```css
:root {
  --outer-wall: #e06c75;      /* Red - high contrast */
  --inner-wall: #61afef;      /* Blue - distinct from outer */
  --infill: #98c379;          /* Green - subtle */
  --solid-skin: #e5c07b;      /* Yellow - visible */
  --bridge: #56b6c2;          /* Cyan - distinct */
  --overhang: #ff9f43;        /* Orange - warning */
  --support: #c678dd;         /* Purple - distinct */
  --travel: #3e4452;          /* Dark gray - subtle */
  --seam-start: #ffffff;      /* White - clear */
  --seam-end: #ff2255;        /* Red - clear */
  --support-interface: #facc15; /* Yellow - interface */
}
```

## Testing Plan
1. Unit tests for bead physics (already exist)
2. Visual regression tests for each profile
3. Bridge sag accuracy test
4. Seam geometry validation
5. Color contrast validation (WCAG AA)
6. Performance benchmarks (GPU memory, frame rate)

## Migration Strategy
1. Implement new profiles alongside old ones
2. Feature flag for new profiles
3. A/B test with sample models
4. Gradual rollout
5. Deprecate old profiles

---

## Comparison & Diff Modes (2026-11-01)

Side-by-side comparison against a reference slicer (PrusaSlicer G-code or a `.vir`
container) and an overlapped diff mode, all in `viewer/index.html`:

- **`btn-comparison-mode`** — toggles side-by-side panes: primary pane renders
  TesseraSlice output on `webgl-canvas`, secondary pane renders the PrusaSlicer
  reference on `webgl-canvas-secondary` with lazily-created
  `renderer2` / `scene2` / `camera2` (created on first enable, disposed on disable).
- **`btn-sync-views`** — camera sync: the primary camera controls the view; on every
  `change` event of the primary controls, `camera2` is copied from `camera` so both
  panes stay aligned.
- **Shared layer sliders** — the layer min/max sliders drive both scenes at once, so
  both sides always show the same Z range.
- **`btn-load-reference`** — loads a reference file (`.vir` or `.gcode`) into the
  secondary scene.
- **`btn-vp-diff`** — overlapped diff mode: both outputs rendered into one viewport,
  TesseraSlice in the accent color vs the reference in a neutral color, with a swap
  toggle (which side gets the accent) and a contrast slider.
- **Tests**: `node viewer/tests/*.js` (plain node, zero deps) — see
  `viewer/tests/comparison_ui_test.js` and `viewer/tests/bead_physics_test.js`.