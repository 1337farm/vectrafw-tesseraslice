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

## 2026-11-12: LEAN Algorithm Audits & Bridging/Offset Bare-Metal Tuning (CLAIM-259)

### Completed
- **LEAN algorithm audit gate** (`crates/vectra-cli/examples/audit_lean_algorithms.rs`, `docs/audit/LEAN_ALGO_AUDIT_2026-11-12.md`): three measured gates — per-stage wall-clock ledger, doubling-experiment complexity exponents vs declared budgets, and an output-waste budget. Exit 1 on violation, so it works as a regression gate (`cargo run -p vectra-cli --example audit_lean_algorithms --features lean-profile -- tests/fixtures/3d_benchy.stl`).
- **Opt-in stage ledger** (`crates/tessera-slicer/src/lean_profile.rs`): `stage()` is `f()` when `lean-profile` is off (ship/firmware/wasm unchanged), records 10 buckets when on. 16 pass call sites instrumented in `pipeline.rs`, 1 in `bridging.rs`.
- **Bridging was 80.4% of benchy slice time** (755.48 ms / 506 calls): `ContourParityIndex` ray-cast the whole previous layer per chord sample. Replaced with a Y-band edge index (`bridging.rs:44`) and one index per four-angle sweep (`collect_bridge_spans_indexed`, `bridging.rs:357`) instead of one per probe (2024 → 506 builds). Stage time 755.48 → 210.20 ms.
- **`generate_multiwall_perimeters` was quadratic** (audit exponent 1.89 vs 1.40 budget): `contain_ring_vertices` ran a full `point_in_polygon_vertices` per ring vertex. Now Y-band indexed (`PolygonEdgeBands`, `polygon_clipper.rs:554`); exponent 1.89 → 1.19.
- **Safety**: `.vir` byte-identical to the pre-change binary on cube and benchy (`cmp`; benchy md5 `24ca14d8…b0b`). Equivalence is pinned by three new tests: `band_index_matches_brute_force_parity`, `indexed_spans_match_public_collect`, `banded_contains_matches_point_in_polygon`.

### Speed
- benchy 211 layers: 1984 → 1379 ms (**1.44×**); calibration cube: 42 → 34 ms (**1.21×**) — dev profile, min of 3, CLI wall clock.

### Benchmark (release, median of 5, same host)
- benchy: 1.917 → **1.237 s** (1.53× wall, 1.55× CPU); dragon 318k tris: 5.341 → **3.627 s** (1.47× wall, 1.48× CPU); identical layers, `.vir` byte-identical, RSS 15.2 / 21.4 MB, 100% CPU of wall.
- **PrusaSlicer head-to-head, measured on this host**: assembled the x86_64 distro build (Ubuntu noble **2.7.2**, 122 debs) into the git-ignored `tools/prusaslicer/root-2x` via a user-local apt state + `dpkg -x` — no root, no flatpak, nothing installed system-wide. `scripts/bench_vs_prusa.py` banner-detects the version so nothing is mislabeled.
- benchy, release, 5 runs each: ours 1.199 s vs PrusaSlicer 2.7.2 4.824 s = **4.02× wall, 7.18× less CPU, 8.78× less RSS**, layers 211 = 211 (before the tuning the same measurement was 2.54×). dragon (318k tris, 3 runs): 3.562 s vs 6.607 s = 1.86× / 3.43× / 8.15×, layers 213 vs 212, filament +15.5% (reported).

### Gates
- `cargo test -p tessera-slicer -p vectra-core -p vectra-motion`: 374 lib + 17 suites green.
- `cargo test -p vectra-cli`: 17/17. `cargo test -p tessera-slicer --lib --features lean-profile`: 374/374. `cargo check` clean with and without the feature.

### Next / blocked
- Bridge scan is still 52% of instrumented time; an "island fully supported" early-out must reproduce the exact chord-sample lattice to keep `.vir` identical.
- ~700 ms of benchy wall time is outside the instrumented passes (mesh slicing, DAG sort, support/brick/scarf/fins, `.vir` streaming) — needs a slicer front-end bucket before it can be tuned.

---

## 2026-11-09: Layer 0 Engraving Hole Walls, Solid Skin Wall-Anchoring & Phase-Major Bridge Overhang Scheduling (CLAIM-243)

### Completed
- **Layer 0 Bottom Engraving Text Walls ("CT3D.xyz")**:
  - Fixed island 8 (period `.`) in `crates/tessera-slicer/src/pipeline.rs`. Outward elephant-foot compensation outset collided with adjacent island 'D' (spacing 0.155 mm); added fallback to 0.0 mm outset which generates a valid perimeter loop with 0 collisions.
  - Verified via `test_benchy_layer0_all_hole_perimeters_exist`: all 8 hole perimeters (C, T, 3, D, ., x, y, z) generated cleanly.
- **Solid Skin Wall-Anchoring Invariant**:
  - Increased `ANCHOR_OVERLAP_FRACTION` from 0.25 to 0.38 in `infill_anchoring.rs` for 0.16 mm mechanical penetration into inner walls.
  - Verified via `test_benchy_layer0_solid_skin_connects_to_walls`: 152/152 solid bottom scanlines connect to perimeter walls within 0.357 mm, 0 unconnected ends.
- **Strict Phase-Major Bridge Overhang Scheduling & Nozzle Lift**:
  - Replaced island-major loop in `pipeline.rs` with unified global phase-major schedule `for phase in 0..PRINT_ORDER_PHASES { for island in &island_order { ... } }`, ensuring 100% of primary bridge overhang lines (phase 6) deposit sequentially across the entire layer before any sparse infill (phase 7) or cross-hatch solid skin (phase 8) is deposited.
  - Added +0.05 mm nozzle lift (`z_lift = z_mm + 0.05`) in `bridging.rs` to counteract gravity sag and thermal droop on cantilever bridge lines.
  - Verified via `roof_bridge_and_floor.rs`: Assertion 2b (`last_bridge_idx < first_fill_or_skin_idx`) and Assertion 2c (+0.05 mm lift).
- **Lean 4 Pure Core Formal Invariant Verification (33 Theorems)**:
  - Modeled and proved Theorems L6b (`solid_layer_endpoints_intersect_walls`), L6c (`unanchored_gap_fails_wall_intersection`), and L8b (`sequential_bridge_phase_strictly_precedes_skin`, `sequential_bridge_phase_strictly_precedes_infill`). Pure Lean 4 core, 0 sorry, 0 admit.
  - Clean compilation via Lean 4.35 with exit code 0; integrated into `lean_formal_verification.rs` and `bench_tri_slicer.py`.
- **Validation**:
  - `sh tools/validate.sh`: ALL GREEN (py_compile + viewer unit tests + headless smoke phone-portrait & tablet-landscape PASS).
  - `cargo test -p tessera-slicer`: 357 unit tests + all 14 integration test suites passed (0 failures).

### Completed
- **Login bug in the Flashforge legacy TCP control session**: `FlashforgePort8899Server` could log in (`~M601 S1`) but never log out — `~M602` fell to the default OK arm and `control_locked` leaked forever; a second client's `~M601` silently overwrote the live session instead of the documented `Control Failed` refusal. Fixed in `crates/vectra-host/src/network_stack.rs`: refusal arm added, `~M602` (`CMD M602 Received.\r\nControl Release.\r\nok\r\n`) implemented, `FlashforgeAction::ControlReleased` added. Behavior pinned against the Flashforge TCP protocol reference (Parallel-7/flashforge-api-docs wiki).
- **Gates**: `cargo test --lib -p vectra-host` 24/0 green incl. extended `test_flashforge_port_8899_ascii_control_server` (release clears lock, relogin, double-login refusal exact-string pins). Filed VERIFIED as **BROKEN-006** in `docs/development/CLAIMS_LEDGER.md`.

---

## 2026-11-04: Rendering audit resumed — black-triangle root cause fixed, viewer/ resurrected vendored (CLAIM-168..171)

### Completed
- **Root cause of "1/2 proper, 1/2 black triangle"**: `tonemap.wgsl` fullscreen triangle covered only half the NDC screen (`draw(0..3)` → (-1,-1),(1,-1),(-1,1)); replaced with full-cover (-1,-1),(3,-1),(-1,3). Proven by headless wgpu offscreen render (SwiftShader Vulkan) of the real `target/benchy.vir` through the actual `tessera-render` HDR pipeline — full framebuffer covered, no black half. `tessera-render` 26/26.
- **New tool `crates/vectra-layer-viz`**: 1–2 panel layer-progress compare viewer (red/blue/purple), `.vir` + `.gcode` support, time-based scrub with nozzle playhead, shared bg slider, headless PNG bin. 4/4 tests, wasm clean.
- **`viewer/` resurrected per explicit user directive** (git `0072878`) with three.js r128 **vendored** at `viewer/vendor/` — zero remote URLs; `/target/benchy.vir` autoload fallback + `?vir=` param added. Verified headless: THREE r128, 0 errors, benchy 218,200 tris / cube via `?vir=`, and WebGL canvas IS capturable headless (unlike WebGPU). AGENTS.md amended to record the directive change.

### Next
- wgpu verification stays on the offscreen readback path — WebGPU canvas capture is black in headless Chrome upstream.

---

## 2026-11-04: Benchmark tooling now self-outputs all reports (CLAIM-174) + viewer layers bottom-to-top (CLAIM-175)

### Completed
- **Benchmark tooling: no LLM in the loop anymore.** `scripts/bench_vs_prusa.py` now emits raw `results.json`/`results.csv` + `summary.json` (stats/ratios) + `report.md` (full report incl. deterministic Verdict table) itself; `--from results.json` regenerates everything without re-slicing. `scripts/summarize_benchmark.py` summarizes the framework-written `benchmark_summary.csv` → `docs/audit/benchmark_summary.summary.{md,json}`. Committed `docs/audit/BENCHMARK_VS_PRUSASLICER.md` is now GENERATED (byte-identical CSV check via diff). **Verdict: vectra-cli wins wall (1.60×), total CPU (4.53× less), peak memory (7.8× less); layers tie 211; filament Prusa 1.05× lower.** E2E rerun exit 0, 10/10 runs green.
- **Viewer layer order**: `buildToolpathMeshes` in `viewer/main.js` streamed layers top-to-bottom (`l--`); now `layerBuildOrder()` = `[0..maxLayerIdx]`, initial pass + progressive stream both bottom-to-top (bed first). Regression test `viewer/tests/layer_order_test.js` 8/8 pass, `node --check` clean.

### Next

---

### Completed

---

## 2026-11-05: Session closed with durable self-evaluation (CLAIM-188) — all directives DONE

- [x] Benchy vs PrusaSlicer benchmark 5× (CLAIM-173) · [x] benchmark tooling self-output (CLAIM-174) · [x] bottom-to-top layer adds (CLAIM-175/176) · [x] retired web app purged from tree+history, single-branch repo · [x] PR perf port + close (CLAIM-178/179) · [x] viewer Slice button + serve.py (CLAIM-180) · [x] live streaming slice + pre-slice layer count (CLAIM-181) · [x] production packet streaming, no reload (CLAIM-182/183) · [x] overlay removed (CLAIM-184) · [x] slider drag hit area (CLAIM-185) · [x] mandatory headless push validation + telemetry (CLAIM-186) · [x] extended smoke caught 2×404 (CLAIM-187)
- **Self-evaluation record (on disk): `docs/development/SELF_EVAL_2026-11-05.md`** — full checked-off objective list with evidence + leftovers; cross-referenced to `docs/development/CLAIMS_LEDGER.md` (CLAIM-173…188), both WORK_LOGs, `target/logs/client.log` + `target/logs/smoke-*.json`, and git history. TODO.md and AGENTS.md updated to match.

---

## 2026-11-04: Benchy resource benchmark vs PrusaSlicer 2.9.2, 5 runs each (CLAIM-173)

### Completed
- **Head-to-head on `tests/fixtures/3d_benchy.stl`** (225,706 tris), 1 warmup + 5 counted runs per slicer, per-child rusage via `os.wait4`: **vectra-cli** wall median **7.195 s**, total CPU **7.193 s (100% of wall, single-threaded)**, peak RSS **35.6 MB**; **PrusaSlicer 2.9.2** wall median **11.531 s**, total CPU **32.615 s (282% of wall, ~2.8 cores)**, peak RSS **279.1 MB** → **1.60× faster wall, 4.54× less CPU, 7.8× less memory**; layers identical (211 @ 0.228 mm), filament 4,840 vs 4,605 mm (1.05×).
- Report: `docs/audit/BENCHMARK_VS_PRUSASLICER.md`; raw per-run CSV: `docs/audit/benchmark_vs_prusa_2026-11-04.csv`; reproducible harness: `scripts/bench_vs_prusa.py`; matched Prusa profile committed as `scripts/benchy_matched_prusa.ini` (3.x flatpak wrapper unusable here — no flatpak in container, so 2.9.2 is the reference).

### Next

---

## 2026-11-04: viewer/ three.js upgraded r128 → r187 vendored (CLAIM-172)

### Completed
- `npm pack three@0.187.0` (latest) → vendored `three.module.js` + `three.core.js` + `addons/controls/OrbitControls.js` + `LICENSE` in `viewer/vendor/`; old UMD files removed (no UMD build exists since r160).
- `viewer/index.html`: importmap + module shim exposing `window.THREE` (Proxy incl. `OrbitControls`); 111 KB main inline script extracted verbatim to `viewer/main.js` (`defer`) — zero code changes in the app logic; deferred classic + module scripts run in document order before DOMContentLoaded.
- Headless verified: REVISION=187, 0 console errors, benchy 196,654 tris / 287 calls, `?vir=` cube 1,588 tris, screenshot pixel stats match r128 baseline.

---

## 2026-11-03: WASM-first render path (CLAIM-153)

### Active
- Critical parser hardening: `.vir` size math is u64/checked (wasm32 usize overflow); layer packet ranges validated; regression tests green.

### Next
- Browser smoke on a WebGPU-capable machine; then decide `viewer/` deletion.

---

## 2026-10-31: Print Order Matrix Verification, Z-Wave Backlog & Visualizer Fix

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
- Watcher covers the web build (CLAIM-152 CLAIMED, code done, verify+commit need shell): `check_fresh` splits CLI/web staleness, `watch_rebuild` refreshes only stale sides — web edits no longer force release LTO rebuilds
- Anchored-trim follow-up (CLAIM-143 residual): innermost ring grazing the real 3.27 mm² void trips the veto by design — needs trim-to-interval work (sketch §3) with its own design pass; does not block any gate
- Q4 green on cube+benchy (CLAIM-144): nightly promotion now needs only the deck 41-45 verdict (CLAIM-113) + formal promotion addendum — Q4/DS/OW/segment-vs-mesh all PASS
- Freshness tooling live (CLAIM-145): `bash tools/serve.sh` is the blessed entry point (watcher + server); `tools/check_fresh.py` gates staleness; benchy.vir refreshed with L25 walls
- Native parity track OPEN (viewer frozen until deletion at parity): per-bucket colors landed (CLAIM-142); remaining: per-role colors, reference-G-code pane, compare/diff, ghost mesh, HIL UI
- Prior batches DONE: revalidate/tooling/deck/viewer plan Steps 0-5 (CLAIM-116..123), render batch (CLAIM-130/131/134/135/137/138), ghost overlay (CLAIM-139), benchy.vir regen (CLAIM-136), install.sh + PrusaSlicer 3.0.0-alpha12 + ref fixture (CLAIM-124), full-print diff tooling + benchy verdict (CLAIM-125/126), native preview crate (CLAIM-140), palette + mesh_bench fix (CLAIM-141/142), AGENTS.md guardrail (no-external-assets + promise-and-dispatch)
- TODO.md BROKEN-001/002/004/005 + T1–T8 + B2/B3/B9/B10 flipped to done with in-tree evidence (2026-11-02 sync); B5/B6/B7/B8 left unchecked (unverified)

---

## Blocked
- **Benchy nightly promotion** (WARN→block on DS/Q4 gates) — still blocked until deck **41-45** signal-loss resolves (CLAIM-113). Deck 28-30 resolved (legitimate sparse, CLAIM-117/118).
- **Hardware-gated experiments** (Q9/Q10 sag rig, wave/tent/arch print validation, wall/side + 3D ironing builds, union-hull merge, anchored-trim follow-up — no thermal/metrology rig)

---

## Next Priority Items (If Needed)
1. Land E2E fix when background run reports green (commit `tests/test_3d_benchy_pipeline.rs` + ledger addendum)
2. Native parity slices, smallest first: per-role colors → reference-G-code pane → ghost mesh → compare/diff → HIL UI
3. Add CI integration for geometry comparison tests
4. Improve Prusa cross-section area calculation (beyond circle approximation)
5. Add per-layer void contour detection for all layers (not just 0 and 190+)
6. Implement travel move optimization to reduce 3.5x travel ratio
7. **Z-Wave Overhang Detection** - Wave-based overhang classification with Z-monotonic brick scheduling (TODO_MASTER_750.md items 126-128)
8. **Half-Layer Brick Pass Executor** - Runs after all full layers, handles 0.5 gap compensation
9. **Safety Integration** - Cross-reference brick schedule with gatekeeper's printed_z_horizon_mm
10. **Deck 41-45 signal-loss fix** — the remaining blocker for benchy nightly promotion (CLAIM-113)
11. **Benchy nightly verdict** — promote WARN-only DS/Q4 gates to block only after deck 41-45 resolves (CLAIM-098 gate)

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

---

## 2026-11-01 — comparison/diff view, outer-wall verification, audit-tooling overhaul

Top/bottom solid layers were missing the `Perimeter::Outer` loop (F11, fixed in
`308becc`, `pipeline.rs:1749-1814`); root cause + tooling flaws in
`docs/audit/ROOT_CAUSE_TOP_BOTTOM_WALLS.md` and `docs/audit/AUDIT_TOOLING_FLAWS.md`.
New viewer comparison/diff modes (see `viewer/RENDERING_IMPROVEMENTS.md`).
Claims CLAIM-022..CLAIM-035 in `docs/development/CLAIMS_LEDGER.md`.

`[P]` = parallel-safe. `viewer/`, `crates/`, `docs/` are disjoint.

| Wave | Tasks |
|------|-------|
| Wave1 [P] | A1 `btn-vp-diff` (viewer/index.html); A2 diff CSS; A3 `setViewportHeightMode` bugfix (viewer/index.html); CLAIM-028 benchmark fixes; CLAIM-029 role codes; CLAIM-031 prusa adapter; CLAIM-033 full layer_beads; CLAIM-034 audit_layer multi-island; CLAIM-035 arc length; docs |
| Wave2 [P] | A4 comparison toggle + lazy renderer2 (viewer/index.html); CLAIM-030 audit invariant; CLAIM-032 improvement detectors |
| Wave3 [P] | A5 reference load; A6 camera sync; A7 layer sync; A8 diff render; A9 animate/resize (viewer/index.html); CLAIM-025 outer-wall test |
| Wave4 | Test gates: `node viewer/tests/*`, `cargo test -p tessera-slicer -p vectra-cli`, `audit_print` on `tests/fixtures/3d_benchy.stl` |

### 2026-11-01 (gate results) — all waves landed, full gate green

- Viewer: comparison view + `vp-diff` overlapped mode (swap/contrast) + camera/layer sync + `.vir`/`.gcode` reference loading + topbar overflow fix (BROKEN-003: scroll+fade + measured ⋯ menu) + TDZ/`fullLabel` bugfixes. `node viewer/tests/comparison_ui_test.js` 30/30; bead_physics, tessellation_bench, mesh_bench all PASS.
- Slicer: skin walls on top/bottom layers now built from the FULL island contour (`eff_contour`), not the inset `infill_poly` — pre-fix they sat 1.05 mm inside the true exterior boundary (BROKEN-004 root cause). Regression test `crates/tessera-slicer/tests/outer_wall_top_bottom.rs` is discriminative (fails when the fix is reverted).
- Audit tooling: role codes split (7=overhang, 11=hole, 12=brick, 0=unknown); `audit_print` per-layer `OW=ok/FAIL` invariant with `exit(1)` — benchy `PASS 6/6`; `VECTRA_FULL_LAYER_BEADS=1` for full `layer_beads`; `audit_layer` multi-island `outside_hull`; arc length via `eval_position`; `benchmark_runner` real coverage/travel_ratio/VmHWM/production-path; `statistical_slice_analysis` real G-code adapter (Prusa fields populate) + SkinGap guard fixed (zero skin + top layers flagged); false-positive improvement detectors removed; NEW `audit_segments_vs_mesh.rs` — 116193 segments vs the actual 3D mesh on benchy: `PASS`, 0 model-role violations.
- Ledger: CLAIM-022..036 + BROKEN-001..005 recorded; verification addendum appended with gate evidence (387 tests, 0 failures). BROKEN-001/002/004/005 remain open.
- Incidental fixes found in tree and kept after the gate went green (listed in the ledger addendum): math.rs edge cases + no_std `pow_f32` (`% 1.0`) + `inv_sqrt_f32(0)=0` contract restored; fixed_point saturation clamps; lookahead_planner index bug; spline_evaluator u2 tangential term (its boundary hunk was REVERTED — broke `test_cross_packet_fractional_tick_continuity`); diff_layer_toolpaths header parse; mesh_bench stub `getIndex`.
- Final gate: `cargo test -p tessera-slicer -p vectra-cli -p vectra-core -p vectra-motion` → exit 0, 387 passed / 0 failed; `audit_print` and `audit_segments_vs_mesh` on benchy → exit 0 PASS.

## 2026-11-01 — Proof-gate batch (CLAIM-066..081)

- CLAIM-066 CLAIMED: `layer_proof_audit` tool (Q4+Q7 integration) — check passes, cube run pending.
- CLAIM-067 VERIFIED: wall unification fix (legacy ring0 → (k+0.5)w) — 304 lib tests green.
- CLAIM-068 VERIFIED: wave bridge audit example (F2 A/B scaffold).
- CLAIM-070 VERIFIED: tent/arch audit example (F3/F4 experiment scaffold).
- CLAIM-069 VERIFIED: deck triage + Q2 flow docs filed (read-only).
- CLAIM-074 CLAIMED (design): deck fix — keep fallback, fix caller fidelity (BROKEN-004; invariant gate pending).
- CLAIM-080 VERIFIED: `void_audit` + min-area threshold 1.0 mm² (Q5 next step).
- CLAIM-076 VERIFIED: Q9 wave-vs-raster A/B measured (travel only, sag deferred).
- CLAIM-077 CLAIMED (design): Q10 sag/dimension rig (travel rejected as sole metric).
- CLAIM-071 VERIFIED: half-plane conformance proof 4/4 (Q8 foundation).
- CLAIM-072 CLAIMED (triage): skirt order-vs-silhouette split (BROKEN-001/002).
- CLAIM-073 CLAIMED (triage): stray-lines detector chain + blind spots (BROKEN-005).
- CLAIM-075 CLAIMED (design): stray generating-pass guard sketch (BROKEN-005).
- CLAIM-081 CLAIMED (design): silhouette union-hull (BROKEN-002 geometry).
- CLAIM-079 CLAIMED (design): ironing time model filed (time-blind proof).
- CLAIM-078 VERIFIED: layer proof golden test 5/5 (Q7 regen).
- Still running: benchy proof run, skirt fix, deck invariant gate.
- Ledger: `docs/development/CLAIMS_LEDGER.md` CLAIM-066..081; details in `docs/development/WORK_LOG.md`.

## 2026-11-01 — proof-gate batch 2 (CLAIM-073..098)

- Stray triage/sketch landed; veto gate — 309 lib green.
- Deck triage/fix-plan/invariant/DS column; n/a fix (cube DS 37 n/a / 7 ok / 0 FAIL).
- Q4 cube proof FAIL + triage + half-max + grid A/B + solid-only (miss 0.09) + thresholds.
- Support min-void + test 4/4.
- Fast gate 13/13; full gate 439/1 -> fuzz fix 10/10.
- Q9 travel + Q10 rig landed.
- Ironing model + budget 12/12 + 312 lib green.
- Silhouette + skirt triage + skirt fix 308 lib green.
- Golden 5/5; half-plane 4/4; Q6 timing ~5s.
- Ledger: `docs/development/CLAIMS_LEDGER.md` CLAIM-073..098; details in `docs/development/WORK_LOG.md`.

## 2026-11-01 — proof-gate batch 3 (CLAIM-099..102)

- Final full gate 361 green (0 failures).
- Stray veto verify: cube/overhang zero model strays.
- Q4 gate enforcement PASS on cube (solid miss 0.0896).
- Skirt fix verify: order-first outer-only on cube/hole/multi-island.
- Ledger: `docs/development/CLAIMS_LEDGER.md` CLAIM-099..102; details in `docs/development/WORK_LOG.md`.

## 2026-11-01 — revalidate/tooling/deck/viewer plan, Steps 0-5 (CLAIM-116..123)

- **Step 0 (crates, AGENT-A)**: fresh revalidation at HEAD df22d9a — 5-crate 467/0 exit 0 each, e2e 304/2 (2 stale assertions triaged), examples build exit 0. CLAIM-116; artifacts /home/fff/pw/agentA_step0.txt + step0_*.log. CLAIM-099/100 counts superseded-as-evidence by CLAIM-119.
- **Step 1+4 (crates, AGENT-A)**: deck 28-30 verdict = legitimate sparse ×3 (dev probes + single authorized benchy release run exit 0, OW 6/6 DS 3/3) — CLAIM-117; single authorized change audit_print.rs speck-scale n/a scoping landed and re-verified (467/0 + cube audits PASS) — CLAIM-118; artifacts agentA_step1*.txt, agentA_step4.txt.
- **Step 2 (viewer, AGENT-B)**: bead shader v3 (no dynamic uniform indexing, cache key `vectra-bead-v3`, `?v=3` cache-bust), roleMap fixes, per-role ref colors, diff re-parenting, gated camera sync, Z-based layer sync + standalone `;Z:` — node 99/0 + 31/0 + tessellation/mesh benches exit 0, Playwright `tools/run_ui_gate.sh` 27/27 exit 0, zero console errors — CLAIM-121; artifacts agentB_node.txt, agentB_pw.txt.
- **Step 3 (tools, AGENT-C)**: PrusaSlicer real **2.9.2 arm64** in git-ignored `tools/prusaslicer/` (no 3.0 aarch64 asset exists), `tests/fixtures/ref_cube.gcode` (3836 lines / 94,049 bytes), `.gitignore` tools block, `tools/README.md`, app-local Playwright 1.64.1 + `tools/run_ui_gate.sh` — CLAIM-122.
- **Step 5 (docs, AGENT-D)**: freeze-baseline correction (df22d9a, not b0ff6bd; FROZEN_TREE.md history untouched) — CLAIM-120; verification addendum with full command×counts×exit-code table — CLAIM-123; this log + `docs/development/WORK_LOG.md` + `docs/development/TODO.md` updated.
- Still blocked: benchy nightly promotion (until deck 41-45 signal-loss resolves), 2 stale e2e assertions in tests/test_3d_benchy_pipeline.rs (awaiting tests owner), hardware-rig items.
## 2026-11-03 — L41 wedge closeout (CLAIM-148, analysis only)

- Gap-wall + skin-suppression patch reverted uncommitted: built against stale pre-0753dfd dump; solid↔solid pairing never fires on L41 (residual 1.75-1.80 vs gate 0.2-0.7); void-3 HoleOuter (n=104, 121.3mm) already restored by CLAIM-143 miter fix.
- Broad skin suppression rejected by measurement: 176/232 skin beads sit in wall envelopes (bonding by design, CLAIM-144). Residual strip 0.07mm needs no wall; 30 wedge specks ride the hole-wall band (gates tolerate).
- Tree clean of this track's edits (pre-existing unrelated `viewer/index.html` polish left untouched); `cargo test -p tessera-slicer --lib` 333/0. Ledger: CLAIM-148.

## 2026-11-03 — native preview solidity + crispness (CLAIM-149 VERIFIED)

- Bead tubes overlapped 1.18x vertically in shader (coplanar caps caused z-fight + light leaks); studio lighting de-hazed (key 2.0/back 2.6/rim 0.05/neutral ambient/SSS 0.12/white tint/near-black clear).

## 2026-11-03: Layer-0 solid + dotted joints (CLAIM-159/160)

### Completed
- Benchy L0 solid restored at generating pass (role3 48->672mm); per-layer bottom-solid gate green (3/3 e2e).
- Sealed tube caps + axial-normal shader branch; dotted joints fixed; render 26/0.
- Smoke/UI/ghost gates PASS (81814 instances, 15/15, 25/25).

## 2026-11-03: L0/L1 wall adjacency (CLAIM-161)

### Completed
- Inner-adjacent walls restored on L0 (Inner 0->88mm); veto clips instead of drops (dangling 112->0); brick lower-seam chaining (no pocket).
- Gates: slicer 357/0-scale green (340+17), e2e 3/3, render/web/export green.

## 2026-11-03: Per-role palette + accuracy tooling (CLAIM-164/165)

### Completed
- Per-role 13-color render path end-to-end; WebGPU fallback unblocked with actionable errors; smoke SMOKE-PASS.
- Mesh-distance accuracy audit tooling reviewed + green on fast gate (cube OW/DS 6/6).

## 2026-11-03: WebGPU chain (CLAIM-166) + parity superseded

### Completed
- Adapter chain + navigator.gpu gate; smoke SMOKE-PASS.
- Stale watcher replaced; viewer/ dup removed.
- Parity TODOs superseded by deletion (per-role done, tooling covers rest).
- G4 re-run in flight (background).

## 2026-11-06: Resume verification at HEAD bb69fca — layout-bug fix (CLAIM-194) confirmed on live build

- State reconstructed: tree clean, master == origin == bb69fca, 0 open issues/PRs, :8081 serving serve.py (pid 147744).
- `sh tools/validate.sh` exit 0 ALL GREEN at HEAD; headless smoke SMOKE-PASS phone-portrait 390x844 + tablet-landscape 1024x768, 0 errors.
- vpdebug repro at both viewports: vp-full sets class, direct Normal click clears it (full->split works without the min workaround), vertical layer slider rect fully on-screen in all modes (390x844: bottom 768 < vh 844; 1024x768: 694 < 768).
- Live :8081 serves the fixed main.js (handleViewportResize present). Users with stale cached assets should hard-reload once.

## 2026-11-09 — Task verification routine (CLAIM-236 VERIFIED)

- `work_intake::task_manager::verify_all_completed` — returns Ok(true) only when every task is Completed/Archived; Err(VerificationError) lists each incomplete task ID. Null/missing status and unknown labels = incomplete. Invoked from `process_queue` after every mark_* via `check_in_tasks`.
- Side fix: work_items.id TEXT decode (row_to_work_item) — was a runtime decode error surfaced by the new integration test.
- Gates: cargo test -p work_intake 10/10 (7 unit + 3 integration); validate.sh ALL GREEN.

## 2026-11-09 — Local LLM testing report + Notes column in all testing-doc tables (CLAIM-237-WI VERIFIED)

- `work_intake/tests/local_llm_testing.rs`: LLMAgent vs local stub of the Ollama chat contract — 5/5 PASS (happy path avg 54.2 ms incl. 50 ms stub delay; HTTP 500 / malformed JSON / missing content / endpoint-down all fail clean). Full crate 15/15. Report: docs/testing/LOCAL_LLM_TESTING_2026-11-09.md (issues LLM-1..4: no reqwest timeout, claims-summary stub, Ollama absent here, prompt VERIFIED wording).
- docs/testing tables: Notes column added to TEST_READY tier table + TEST_INFRA F01-F24 matrix + all report tables; script-verified uniform columns with Notes header everywhere (ALL TABLES OK).

## 2026-11-09 — PrusaSlicer 3.0.0 Baseline Upgrade & Head-to-Head Benchmark (CLAIM-238 VERIFIED)

- `tools/prusaslicer/prusa-slicer-3x`: Standalone dynamic linker wrapper executing `PrusaSlicer-3.0.0-alpha12+flathub.org` on aarch64 with `--datadir` support.
- `scripts/benchy_matched_prusa_3x.json`: JSON configuration profile matching intent parameters (0.228 mm layer height, 4 walls, 20% gyroid infill).
- `scripts/bench_vs_prusa.py`: Upgraded default to PrusaSlicer 3.0.0; 5-run head-to-head demonstrates `vectra-cli` (6.18s wall / 32.6MB peak RSS) vs `PrusaSlicer 3.0` (16.92s wall / 861.6MB peak RSS) — 2.74× faster wall time, 7.98× less CPU time, 26.4× less memory, exact 211/211 layer tie.

## 2026-11-09 — Parity-Correct Bridging, Roof Floor Thickness & Thermal Bridge Order (CLAIM-239 VERIFIED)

- `crates/tessera-slicer/src/bridging.rs`: Subtracted inner island holes and evaluated even-odd parity against previous layer contours (`point_in_solid_parity`), eliminating 120 phantom bridge lines across open cabin air cavity on L149 (reduced to 7 doorway lintels). L160 underside bridging established at 60 bridge lines.
- `crates/tessera-slicer/src/bridging.rs`: Partitioned bridge lines into 3 thermal groups (Side A -> Side B -> Center) ordered shortest-to-longest with serpentine alternating direction; sequence preserved through travel planner via order locking (`shares_order_lock`, `is_order_locked`).
- `crates/tessera-slicer/src/pipeline.rs`: Contiguous 3-layer solid floor established across L160 (49), L161 (42), and L162 (54 `Skin::SolidBottom`). Layer 165 empty interior bug resolved by perimeter inset fallback, restoring 39 `Skin::SolidTop` and 12 `Infill::Gyroid` lines.
- Tests: `crates/tessera-slicer/tests/roof_bridge_and_floor.rs` 4/4 passed.

## 2026-11-09 — Anchored Full-Length Solid Skin Runs Across Role Boundaries (CLAIM-240 VERIFIED)

- `crates/tessera-slicer/src/solid_layers.rs`: Merged adjacent collinear scanline segments across distinct skin roles (`SolidBottom` and `SolidTop`) with precedence `TopSurface > SolidBottom > SolidTop`, eliminating mid-air seam fragmentation over voids.
- Dropped floating stubs < 1.0 mm with unsupported spans; guarded hole margin pull-back against retracting endpoints into air. L160 skin beads reduced from 63 fragments to 47 continuous wall-to-wall beads; 0 unsupported run violations.
- Tests: `crates/tessera-slicer/tests/skin_anchoring.rs` 4/4 passed; `cargo test --release -p tessera-slicer --lib` 355/355 passed.

## 2026-11-09 — Lean 4 Formal Verification (L6–L9), Playbar Layout Stabilization & Verify Suite Gate (CLAIM-241 VERIFIED)

- `lean/TesseraSliceSpec.lean`: Formalized and proved 4 new invariant gaps (GAPs L6–L9: `anchored_skin_run_invariant`, `unmerged_role_boundary_leaves_hanging_endpoint`, `any_containment_unsound_bridges_cavity`, `even_odd_parity_excludes_hole_bridging`, `thermal_three_group_schedule_transitive`, and `floor_thickness_continuity`) in pure Lean 4 core (16 total theorems, 0 sorry, 0 admit).
- `viewer/index.html`: Expanded `#playback-active-feature` to 184px (172px mobile) with 21ch monospace tabular-nums and `white-space: pre;` to prevent 3-line text wrapping and vertical layout jank. Verified `#btn-loop-toggle` presence, state reflection, and repeat playback. Bumped script cache-buster to `?v=241`.
- `tools/verify_suite.rs`: Integrated `roof_bridge_and_floor`, `skin_anchoring`, and `lean_formal_specification` into the verification suite; 11/11 tests pass in 347s.

## 2026-11-09 — Lean 4 Slicer Invariants, Zero-Alloc Lookahead & 3-Way Benchmark Suite (CLAIM-242 VERIFIED)

- `lean/TesseraSliceSpec.lean`: Formalized and proved 5 new invariant gap domains (GAPs L10–L14: `concentric_insets_strictly_nested_nonintersecting`, `concentric_insets_adjacent_clearance_gap`, `scanline_segments_strictly_monotonic_are_disjoint`, `scanline_even_odd_parity_inside_segment`, `medial_axis_variable_width_coverage_exact`, `two_opt_swap_preserves_order_lock_soundness`, and `curvature_bounded_feedrate_prevents_centripetal_overshoot`) in pure Lean 4 core (29 total theorems, 0 sorry, 0 admit).
- `crates/tessera-slicer/src/solid_layers.rs`: Implemented zero-allocation `SolidRegionClassifier::new_from_slices` and `build_classifier_from_slices`.
- `crates/tessera-slicer/src/pipeline.rs` & `crates/vectra-cli/src/lib.rs`: Added `execute_full_layer_with_infill_supports_and_lookahead` borrowing lookahead slices `&[&[PolygonContour2D]]` directly from `all_contours`, eliminating 1688 deep vector clones per slice job; lazy `eff_contour_shrunk` eliminated perimeter cloning above layer 0.
- `scripts/bench_tri_slicer.py`: Unified standalone benchmarking suite comparing `vectra-cli` vs `PrusaSlicer 2.9.2` vs `PrusaSlicer 3.0.0-alpha12` with direct Lean 4 formal specification checking and toolpath invariant validation. Report generated at `docs/audit/BENCHMARK_TRI_SLICER_2026-11-09.md`.

## 2026-11-09 — Audit findings verification + final audit report (CLAIM-243 VERIFIED)

- All 46 audit findings re-verified against current tree: 32 at-line, 14 shifted-but-present, 0 lost; 7 regex-misses manually corrected. Report: docs/audit/CODE_AUDIT_2026-11-09.md (register + issues log AUD-1..4 + P0-P3 roadmap + 9-item sign-off checklist). Red gate LIVE-01 (OOB print paths, 76 pts) recorded with repro. Gates: cargo check workspace exit 0; slicer lib 355/0; validate.sh ALL GREEN.

## 2026-11-09 — PrusaSlicer Arachne vs classic perimeter benchmark (CLAIM-247 VERIFIED)

- `scripts/bench_prusa_perimeter_modes.py`: benchy, matched ini, 5 runs + warmup per config, repo-local PrusaSlicer 2.9.2. Results: classic 19.91s min (fastest), arachne 20.51s, classic+speed-tweaks 22.56s (slower — avoid-crossing + 0.30mm layers; 160 vs 211 layers). 0 errors all configs. Report: docs/audit/PRUSA_PERIMETER_MODES_2026-11-09.md + CSV.
