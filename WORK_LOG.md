# Work Log - Tessera Slicer Project

## Purpose
Centralized work tracking for team members who prefer async coordination over meetings/chats.

**See Also:**
- `docs/development/WORK_LOG.md` - Detailed implementation log with algorithms
- `docs/audit/LAYER_AUDIT_VS_SLICERS.md` - Layer-by-layer audit vs Prusa/Orca
- `docs/audit/GAP_AUDIT_REPORT.md` - Gap analysis
- `docs/audit/FINAL_AUDIT_SUMMARY.md` - Final audit summary
- `docs/testing/TEST_READY.md` - Test infrastructure status

---

## 2026-10-31: Print Order Matrix Verification, Z-Wave Backlog & Visualizer Fix (Latest)

### Completed
- **Print Order Matrix (12 phases)** verified - all role tags map to correct phases
- **Layer 0 Sequence** verified: Purge(0) → Skirt(1) → Raft(2) → Brim(3) → Fins(4) → Perimeters(5) → Bridge(6) → Infill(7) → Skin(8) → Top(9) → Ironing(10) → Support(11)
- **Enforcement**: Emission loop iterates `for phase in 0..12` guaranteeing sequential phase emission
- **Purge pass** runs first via `PrePurgeAndOoze` hook (phase 0)
- **Adhesion pass** runs second (Skirt phase 1, Raft phase 2, Brim phase 3)
- **Mouse ears** (Fin::AntiWarpMouseEar) phase 4
- **Perimeters** phase 5 (all walls before infill/skin)
- **Island-major ordering** within each phase minimizes travel
- **Visualizer Fix**: Fixed Three.js BufferAttribute error "Cannot read properties of undefined (reading 'BYTES_PER_ELEMENT')" in `viewer/bead_material.js`
  - Removed duplicate `PROFILE_DATA`, `PROFILE_COUNT`, `PROFILE_DEFS_ARRAY`, `PROFILE_KEYS` declarations
  - Added defensive check in `createTemplate()` with fallback to wall profile
  - Added initialization check in `createGeometry()` to ensure `initProfileData()` runs first

### Role Tag → Phase Mapping Verified
| Phase | Role Tag | Example |
|-------|----------|---------|
| 0 | `Purge::*` | FrontStrip, PrimeTower |
| 1 | `Adhesion::Skirt` | 2 loops default |
| 2 | `Raft::*` | Base/Interface/Surface |
| 3 | `Adhesion::Brim*` | BrimOuter/BrimInner |
| 4 | `Fin::*`/`Aero::*` | AntiWarpMouseEar |
| 5 | `Perimeter::*` | Outer/Inner/Hole/Brick |
| 6 | `Bridge::*` | Bridge infill |
| 7 | `Infill::*` (sparse) | Gyroid/Grid/Triangles |
| 8 | `Skin::Solid*`/`Infill::Solid*` | Bottom floors |
| 9 | `Skin::TopSurface` | Top surface |
| 10 | `Ironing::*` | Micro-planarizing |
| 11 | `Support::*` | Tree supports |

---

## 2026-10-31: Geometry Comparison Test Suite Fixes

### Completed
- **Fixed `test_geometry_comparison.rs`** - All 11 geometry comparison tests now pass
- **Fixed audit_layer parsing** - Trim leading spaces, check stdout+stderr for void contours
- **Fixed audit_print TSV parsing** - Layer in column 0, roles in column 7
- **Implemented PrusaSlicer G-code parser** with `;TYPE:` comment classification
- **Cross-section area estimation** for Prusa from outer perimeter (circle approx)

### Test Results (17 e2e tests pass)
| Test Suite | Tests | Status |
|------------|-------|--------|
| test_geometry_comparison | 11 | ✅ All pass |
| test_benchy_prusa_comparison | 4 | ✅ All pass |
| test_3d_benchy_pipeline | 2 | ✅ All pass |
| tessera-slicer unit tests | 10 | ✅ All pass |

### Key Metrics
- **Layer count**: 211 layers match Prusa
- **Cross-section**: 209/210 layers within 100% (rough estimation)
- **Hole preservation**: 8 voids layer 0, 1 void layers 190+
- **Bridge detection**: Our=102 layers, Prusa=13 layers
- **Infill**: Our=20,104mm, Prusa=11,349mm
- **Extrusion ratio**: 1.08x (our=121.2m vs Prusa=112.1m)
- **Travel ratio**: 3.5x (our=84.4m vs Prusa=24.2m)
- **Overlap warning**: Layer 149 at 4.0x coverage

---

## 2026-10-30: Profile & Pipeline Fixes (Per `docs/development/WORK_LOG.md`)

### Completed (11 Audit Phases + 5 Advanced Features)
See `docs/development/WORK_LOG.md` for full implementation details including:
- Ring Collapse Guard (AUDIT-01)
- Travel Optimization (AUDIT-02)
- Skin Chaining (AUDIT-03)
- Bridging Enabled (AUDIT-04)
- Default Adhesion/Skirt (AUDIT-05)
- Unified Wall Width (AUDIT-06)
- Inner-First Walls (AUDIT-07)
- Top Layer Sample (AUDIT-08)
- Global Min Layer Time (AUDIT-09)
- Configurable Infill (AUDIT-10)
- Infill Clipping (AUDIT-11)
- Adaptive Width Config (ADV-01)
- Multi-Pass Bridging (ADV-02)
- Adaptive Width Application (ADV-03)
- Flow-Limited Feedrate (ADV-04)
- Brick Layer Z-Order (ADV-05)

### Test Status
- All 900+ tests pass (286 lib + 10 integration + 16 CLI + 600+ E2E)
- Zero compiler warnings

---

## 2026-10-29: PrusaSlicer 2.9.2 Integration

### Completed
- PrusaSlicer 2.9.2 installed on ARM64 via dpkg extraction
- Binaries at `/tmp/opencode/prusa/usr/bin/prusa-slicer`
- Libraries at `/tmp/opencode/prusa/usr/lib/aarch64-linux-gnu/PrusaSlicer`
- Matched slicing config: 0.228mm layer, 4 perimeters, 0.42/0.42mm walls, 20% Gyroid, 4 top/3 bottom solid, monotonic top/bottom, no supports

---

## Active / In Progress
- None currently

---

## Blocked
- None currently

---

## Next Priority Items (If Needed)
1. Add CI integration for geometry comparison tests
2. Improve Prusa cross-section area calculation (beyond circle approximation)
3. Add per-layer void contour detection for all layers (not just 0 and 190+)
4. Implement travel move optimization to reduce 3.5x travel ratio
5. **Z-Wave Overhang Detection** - Wave-based overhang classification with Z-monotonic brick scheduling (TODO_MASTER_750.md items 126-128)
6. **Half-Layer Brick Pass Executor** - Runs after all full layers, handles 0.5 gap compensation
7. **Safety Integration** - Cross-reference brick schedule with gatekeeper's printed_z_horizon_mm

---

## Communication Protocol
- **Update this file** when completing significant work
- **No meetings required** - read this file for status
- **Slack/email only for blockers** that need help

---

## Quick Test Commands
```bash
export PATH="/home/dan/.cargo/bin:$PATH"
cd /home/fff/vectrafw-tesseraslice
cargo test -p vectra-e2e-tests          # All E2E tests
cargo test -p tessera-slicer            # Unit tests
./target/debug/deps/test_geometry_comparison-<hash> --nocapture  # Geometry comparison
```