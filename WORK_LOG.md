# Work Log - Tessera Slicer Project

- CLAIM-299 CLAIMED (plan-first): bridge round 7 — SlicerIroning. Survey resolves the CLAIM-293 "half-spacing convention" item as a genuine model bug (Lean lines at i·s / count ceil(w·s) vs real min_c+0.5·s+i·s with strict c<max_c; counts differ at half-multiple widths). Restatement + missing seams: is_top_layer, serpentine flip, flow-ratio bead height, apply_time_budget.
- CLAIM-302 CLAIMED (plan-first, direct to master per owner approval): raft 3-tier model restatement — closes the last documented model gap (CLAIM-297): Lean membership-only raft vs real 3-tier serpentine lattice (Base/Interface/Surface tiers, inclusive-bound count, z stack 750µm, model offset +airGap). Bridge pins via real generate_raft (8/20/53 lines on the 10×10+5mm case).
- CLAIM-301 VERIFIED (addendum 3): speed loop iter 4 — lib tests (384+29) folded into the single batched release cargo invocation (8/8 binaries ok); separate debug-profile lib graph deleted; --lib flag now a legacy no-op. Cold-cache benchmark: 112.58s 6/6 (54s lean-profile build fully hidden by thread overlap; ~107s genuine one-time compile). Final warm 6.08s 6/6 including 413 lib tests. PR #47 (PR #45 squash-merged by owner as 144ad9a with iters 1–3).
- CLAIM-301 VERIFIED (addendum 2): speed loop iter 3 — mtime freshness flaw fixed with FNV-1a content-hash sidecar (lake fingerprints by content; bare touch went permanently stale). All four paths verified (build 3.01s / fresh 0.02s / touch 0.02s / edit→rebuild 4.75s). Final warm wall 5.12s, 6/6 PASS — 23× faster than the 117.78s baseline; loop converged (residual = real test bodies + cargo overhead).
- CLAIM-301 VERIFIED: verify-suite speed loop iters 1+2 — default mode 117.78s→8.00s (14.7×, 6/6 PASS; --lib 7/7). Batched 5 slicer tests + bridge into one cargo invocation (parallel linking); perf gate builds lean-profile audit into isolated target-perf dir on a worker thread (kills feature-unification cache thrash) and execs the binary directly; new lake_exe contractdump (20ms native dump vs 5.4s interpreted, byte-identical golden) with mtime freshness skip. Remaining critical path: ~4.3s real test bodies + ~3.5s cargo overhead.
- CLAIM-301 CLAIMED (plan-first): verify-suite speed loop iter 1 — baseline 117.78s/11 PASS; batch the 5 serial cargo test links into one invocation (12.75s warm measured), isolate the lean-profile perf build in CARGO_TARGET_DIR=target/perf (kills feature-unification cache thrash, 49.73s→1.6s warm), overlap non-cargo steps via threads.
- CLAIM-300 CLAIMED (plan-first): bridge round 8 — SlicerTravel. Resolves the last CLAIM-293 convention item as a genuine model bug: real dist_2d is Euclidean, Lean modeled Manhattan. Restating to exact µm² squared-Euclidean distSq (argmin-equivalent; 2-opt sum conservatism recorded), order-lock prefix semantics, real plan_layer_travel_from pins (NN serpentine, retractions, locked chain).
- CLAIM-300 VERIFIED: SlicerTravel bridge — distSq squared-Euclidean restatement (real dist_2d is Euclidean; argmin-equivalent, 2-opt sum conservatism documented), order-lock prefix semantics (List Char — String.take does not kernel-reduce), real plan_layer_travel_from pins (NN serpentine orientations as-is/flipped/as-is/flipped, 120 vs 3·√1700 travel, 3 retractions + wipes, locked Skin chain traversed whole). Golden 160 lines; all gates green (lake build 0, bridge debug+release 1/1, formal 5/5, lib 384/384). Every Lean module now has a verified bridge or a documented convention.
- CLAIM-299 VERIFIED: SlicerIroning bridge — half-spacing restatement (lines at s/2+i·s, strict c<max_c; old ceil(w/s) model overcounts at half-multiple widths, e.g. 150µm/100µm → 1 not 2); new seams pinned via real calls: is_top_layer ×5, serpentine flip, flow-ratio bead height, apply_time_budget (30 of 100 beads at L=303 mm). Golden 145 lines; all gates green (lake build 0, bridge debug+release 1/1, formal 5/5, lib 384/384, export 32/32). Finding: exact model says 30 kept at L=300 but real keeps 29 — cos_f32² segment inflation (10.000072 mm) breaks the exact tie; boundary recorded. Lean note: by_contra unavailable in core.
- CLAIM-298 VERIFIED: SlicerVariableWidth — real is_thin_region (regime [0.5,1.3] mm), residual_gap_width, and FULL modulate_bead_widths calls (slots 1.2/2.0/2.4 mm → 300/500/600 µm; 3.0 mm gate leaves 999 untouched); clamp envelope with real fields. Golden 126 lines; all gates green (lake build 0, bridge debug+release 1/1, formal 5/5, lib 384/384). Finding: f64 boundary hazard at T=1.15 (gap 1 ULP below w_min → None vs exact model some 250) — test moved off-boundary, convention documented.
- CLAIM-297 VERIFIED: SlicerAdhesion — skirt convention confirmed matching (D+0.5W+i·W, real generate_skirt bbox pins 4210/4630/5050 µm); brimOffset restated to the (i+0.5)·W centerline convention (210/630/1050 µm, real generate_brim pins) with division-free outer-edge bound; phases pinned via real print_order_rank (1/2/3/5). Golden 111 lines; all gates green (lake build 0, bridge debug+release 1/1, formal 5/5, lib 384/384). Finding: mouse-ear deflection (r=4 mm) reshapes brim corners under default config — bridge zeroes the radius to isolate the offset convention.
- CLAIM-296 VERIFIED: SlicerGcode docstring repaired (no gcode writer exists; load_gcode parser is the only counterpart) + 4 parser-invariant pins (golden 101 lines); bridge runs real load_gcode on a generated well-formed program (Z parity, layer-count parity, duplicate-Z tolerance); all gates green (lake build 0, bridge debug+release 1/1, formal 5/5, viz lib 19/19).
- CLAIM-295 VERIFIED: SlicerExport restated as two explicit .vir formats (indexed 24+L·32+P·132+8, stream 64+P·128+L·64); 24 new bridge pins (container sizes end-to-end via real VirWriter/VirStreamContainerWriter, quinticEval↔eval_position Horner, beadWidth/clampHeight clamps); all gates green (lake build 0, bridge debug+release 1/1, formal 5/5, export lib 32/32).
- CLAIM-294 CLAIMED (plan-first, owner signed off): implement the pillarPlacementOK solid-collision gate in run_pass — even-odd vertical ray-cast isSolid at the pillar column, pub seams vertical_surface_crossings_z/model_solid_at_z, Lean slab pins, bridge upgrade to real seams + end-to-end gate proof. Signed-off .vir output change: pillar counts can only shrink.
- CLAIM-294 VERIFIED: pillarPlacementOK collision gate implemented in run_pass (even-odd vertical ray-cast isSolid at the pillar column; seams vertical_surface_crossings_z/model_solid_at_z; O(T) once + O(log T) per layer). Lean slab pins (half-open [6,8) mm) match the ray-cast boundary convention exactly; bridge stitches real geometry; end-to-end proof 8→6 pillars with a [2,4] collision box. Lib 384/384, bridge debug+release green, formal verification 5/5.
- CLAIM-293 CLAIMED (plan-first): bridge round 2 — SlicerLayers (real seams total_layers_for_span/layer_cut_plane_z), SlicerSafety (real gatekeeper verify_segment calls), SlicerFuzzySkin (subDivCount exact-expression mirror). Findings: ironing half-spacing offset convention; travel Manhattan-vs-Euclidean metric.
- CLAIM-293 VERIFIED: bridge round 2 landed — SlicerLayers (real seams total_layers_for_span/layer_cut_plane_z in pipeline.rs), SlicerSafety (real gatekeeper verify_segment: NaN/OOB Rejected, in-envelope Approved), SlicerFuzzySkin (subDivCount exact-expression mirror, SLC-08 min/cap). 14 new pins, golden 70 lines; bridge debug+release green, formal verification 5/5, pipeline lib 44/44.
## Purpose
Centralized work tracking for team members who prefer async coordination over meetings/chats.

**See Also:**
- `docs/development/CLAIMS_LEDGER.md` - Append-only evidence ledger (CLAIMED → VERIFIED)
- `docs/development/WORK_LOG.md` - Detailed implementation log with algorithms
- `docs/audit/LAYER_AUDIT_VS_SLICERS.md` - Layer-by-layer audit vs Prusa/Orca
- `docs/audit/GAP_AUDIT_REPORT.md` - Gap analysis
- `docs/audit/FINAL_AUDIT_SUMMARY.md` - Final audit summary
- `docs/testing/TEST_READY.md` - Test infrastructure status

---

## Current status (2026-11-12)

- **Slicer:** benchy 211 layers: release 1.237 s (median of 5), dev 1.379 s (min of 3); calibration cube 34 ms; dragon (318k tris) 3.627 s. Every perf change gates on `cmp`-identical `.vir` output (benchy: 10,161,808 bytes). Benchmarks record host fingerprints since `d27ac67`; numbers recorded before that are not comparable across hosts.
- **Ship set:** 3.79 MB, under the 5 MB target (CLAIM-253); release CLI 0.92 MB; firmware flash ≈160 KB total (baselines in `docs/audit/LEAN_SIZE_PASS_2026-11-11.md`).
- **Hot-path machinery:** bridging parity index built once per four-angle sweep with a Y-band edge index (`bridging.rs`); Y-band containment in `generate_multiwall_perimeters` (`polygon_clipper.rs`); bbox/grid prefilters on nesting, hole, collision-gate, support-seed, brim, travel and infill paths; spatial-hash schwarz-diamond infill; separable gyroid trig; BTreeSet brick constraints; linear `encode_bead`; per-layer streamed `.vir` writer (CLAIM-215, 253..271; evidence in the claims ledger).
- **Instrumentation:** opt-in stage ledger (`lean_profile.rs`, feature `lean-profile`) and the `audit_lean_algorithms` regression gate: stage ledger, doubling-experiment complexity exponents, output-waste budget (`docs/audit/LEAN_ALGO_AUDIT_2026-11-12.md`).
- **Scoreboard:** benchy vs PrusaSlicer 2.7.2 (same host, release, 5 runs each): 4.02× wall, 7.18× less CPU, 8.78× less RSS, layers 211 = 211; dragon: 1.86× / 3.43× / 8.15×.
- **Robustness:** stress and edge-case suite green (CLAIM-272..274): degenerate/flat/garbage inputs exit 1 with clear errors; dragon stress run RSS bounded at 20.5 MB; viewer smoke with slice PASS in both viewports; slicer lib 374/0.
- **Lean 4:** all FDM feature areas covered by 15 green modules (+ SlicerWallWinding on PR #42), zero `sorry`/`admit`, `lake build` green (lean4 v4.35.0, pure core, no Mathlib); GAP-L1..L14 invariant program with Rust traceability (`lean/README.md`). Proof-strength audit complete, zero `sorryAx` (CLAIM-281): 4 vacuous theorems restated with strictly stronger statements, `peakSpeed` dimensional bug fixed (`peakSpeedSq`), reversal sign-flip link `signedArea2 ring.reverse = -signedArea2 ring` proven (`docs/development/PLAN_2026-11-12_LEAN_PROOF_STRENGTH.md`).
- **Lean 4:** all FDM feature areas covered by 15 green modules, zero `sorry`/`admit`, `lake build` green (lean4 v4.35.0, pure core, no Mathlib); GAP-L1..L14 invariant program with Rust traceability (`lean/README.md`).
- **Firmware:** FW-09 (512 B command cap, bounded free-list allocator) and FW-10 (banded lookahead solver) in.
- **Viewer:** manual layer hold during progressive streaming, selector position authoritative (CLAIM-275).

## Active
- **Perf regression gate landed (CLAIM-293)**: the perf artifact now feeds a committed baseline per fixture
  (`tests/perf_baselines/<stem>.perf_baseline.json`) and the audit fails (exit 1) when the whole slice or any pinned
  stage exceeds `baseline + max(absolute_ms, baseline * pct)`. benchy baseline 904.4 ms / 30 stages; 3 consecutive release
  runs pass at 881-897 ms; a deliberately strict baseline fails with `LEAN-PERF-REGRESSION-FAIL` and exit 1. Record/refresh
  with `--write-baseline <path>`; `tools/verify_suite.rs` step 4d runs it on benchy. No slicing code touched.
- **System-level perf log landed (CLAIM-292)**: the stage table is now a run-scoped log — `begin_run`/`begin_layer`/
  `end_layer`/`finish_run` with one per-layer row of stage deltas, a size-capped JSON artifact (`ARTIFACT_CAP_BYTES`
  256 KiB, rows sub-sampled, `MAX_LAYER_ROWS` 8192) and a self-measured overhead. benchy: 36 613 spans, 69.5 ns/span,
  2.55 ms = **0.31%** of the slice; ship-vs-instrumented interleaved medians **1.008 s vs 1.013 s** (below noise);
  artifact 66 KB; `.vir` md5 unchanged. Enable with `--features lean-profile` + `VECTRA_PERF_LOG=<path>`.
- **Cost model now has no blind spots except one**: release benchy is 903 ms wall, of which the per-layer
  pipeline call is 657 ms (73%) and ~300 ms of that is inside the pass but outside every stage. Ruled out by
  measurement: entity scan + DAG order (3.8 ms), variable-width wall pass (6 ms), supports (skipped on the
  supportless intent). Next suspects: per-bead clones into print-order groups, `spawn_perimeter`, island hole map.
- **BROKEN-005 closed by measurement**: `audit_layer all` passes on benchy/dragon/torture/cube — zero model-role midpoints in
  voids or outside the hull; the only outside geometry is skirt + organic supports, which are off-part by design. The audit is
  now `vectra_cli::layer_audit` with two regression tests in the fast gate, so it cannot silently regress.
- **CLAIM-271 (VERIFIED)**: `lean/SlicerWallWinding.lean` — new pure-core Lean 4 module closing the last FOLLOWUP task-2 feature area (perimeter offset/winding): integer shoelace `signedArea2`, orientation classification soundness (mirrors `adhesion.rs` signed-area guard), nesting-depth parity, offset clamp, and the vertex-reversal sign flip `signedArea2 ring.reverse = -signedArea2 ring` with the `hole_not_outer` converse. 27 theorems, 0 sorry. **Lean-verified on v4.35.0 bootstrapped from GitHub releases** (no elan): module exit 0 + zero warnings, all 16 modules exit 0, `lake build` 18 jobs green from clean. Toolchain bootstrap method + `GH_TOKEN`/shared-IP-rate-limit gotcha documented in `lean/README.md`.
- **CLAIM-278 autopilot plan** (`docs/development/AUTOPILOT_PLAN_2026-11-12.md` §6, measured snapshot alongside CLAIM-277's queue): audit at
- **CLAIM-271 (VERIFIED)**: `lean/SlicerWallWinding.lean` — new pure-core Lean 4 module closing the last FOLLOWUP task-2 feature area (perimeter offset/winding): integer shoelace `signedArea2`, orientation classification soundness (mirrors `adhesion.rs` signed-area guard), nesting-depth parity, offset clamp, and the vertex-reversal sign flip `signedArea2 ring.reverse = -signedArea2 ring` with the `hole_not_outer` converse. 27 theorems, 0 sorry. **Lean-verified on v4.35.0 bootstrapped from GitHub releases** (no elan): module exit 0 + zero warnings, all 16 modules exit 0, `lake build` 18 jobs green from clean. Toolchain bootstrap method + `GH_TOKEN`/shared-IP-rate-limit gotcha documented in `lean/README.md`.
  upstream `926b225` is green (lean gate 0 violations, cube + benchy, all complexity rows PASS); queue is
  P0 CLAIM-276 OOB emit → P1 bridge spans (53.2% of instrumented benchy) → P2 append-only reconciliation of
  stale CLAIM-210..218 → P3 local playwright for `tools/validate.sh`.

- CLAIM-287 (Lean proof-strength remediation; renumbered four times — CLAIM-276 collided with the OOB-gate claim, CLAIM-279 with the Q1 CRC claim, CLAIM-281 with the autopilot design claim) code-complete and VERIFIED in the ledger: X1-X4 on `vibe/lean-proof-strength-1d74d0`, X5 on PR #42 (`106fada`); awaiting review/merge. Deferred: executable Lean↔Rust contract tests (offline host, no crates.io).
- CLAIM-289 VERIFIED: `OverhangSupportPass::support_max_layer` seam landed (exact expression, run_pass calls it); bridge test stitches the real call (debug+release green, overhang 9/9, support 5/5). Collision gate stays spec-only (owner sign-off needed). PR #42/#43 merges still policy-blocked — owner action.
- CLAIM-288 VERIFIED: executable Lean↔Rust contract bridge landed — `lean/ContractDump.lean` (42 pins from the real imported definitions, golden checked in) + `crates/vectra-cli/tests/lean_contract_bridge.rs` (all pins stitched to real Rust fns; release green; registered in verify_suite step 4b). The "executable contract tests" defer from CLAIM-287 is closed. Findings: deterministic cos_f32(0)=1.0000036 scales chord lattices (~3.6e-6); ray-cast vs countP parity equivalence needs even total crossings.
- CLAIM-290 CLAIMED (plan-first): SlicerWallWinding executable contract pins — extend the CLAIM-288 bridge with ~13 winding/nesting/clamp pins from the real definitions + Rust stitches (polygon_signed_area_mm2, ensure_winding_orientation, classify_contour_nesting 3-level, bead-width clamp envelope). Stacked branch vibe/lean-winding-pins-1d74d0 (PR #43 base + PR #42 merge).
- CLAIM-290 VERIFIED: SlicerWallWinding contract pins landed — 14 new executable pins (shoelace ±32/+4, isOuter/isHole, isHoleDepth 0/1/2, clampOffset envelope, reversal −32) + Rust stitches (polygon_signed_area_mm2 ×2-relation, ensure_winding_orientation reversal, 3-level nesting depths, bead-width clamp). Bridge debug+release green, formal verification 5/5.
- CLAIM-286 (Lean P2 round) VERIFIED in the ledger: `stopDistCeil` energy-coverage safety lemma (floor `stopDist` can under-cover `v²` by up to `2a−1`), local-interval `no_bridge_when_supported_on_interval`, `pillar_below_overhang_layer` + pillar-vs-solid collision gate. 6 new theorems, 0 `sorryAx`, all modules + `lake build` green (`docs/development/PLAN_2026-11-12_LEAN_P2_ROUND.md`).
- Bridge scan is 53% of instrumented time and is the owner-picked next target (Dan, 2026-11-12): first attempt an exact zero-crossing scanline skip on the parity index's Y-band edge index (byte-identical; design in the autopilot plan Q5), then a documented output change if the exact skip measures small (coarser `sample_step`, re-pinned md5, span-overestimate quality argument).
- ~700 ms of benchy wall time sits outside the instrumented passes (mesh slicing, DAG sort, support/brick/scarf/fins, `.vir` streaming): needs a slicer front-end bucket before it can be tuned.
- B1 = cross-layer multiwall ring cache; B3 = consolidate the per-pass spatial indexes into one shared per-layer index. Deterministic parallelism (C2/C1) is dropped: the deployment target exposes a single core (Dan, 2026-11-12).
- CLAIM-276 FIXED (addendum in the ledger): the 360 "out-of-bounds" points were all `Support::OrganicTree`
  (12 beads, worst 1.911 mm) — `pipeline.rs:2961` deliberately leaves roles 6/8/9/10 unclamped because they are
  off-part by design, so the gate was wrong, not the slicer. Gate is now role-aware (0.41 mm for model roles,
  unchanged) and pins off-part drift at 5.0 mm; `out_of_bounds_print_paths` is green.

## Blocked

- Deck 41-45 signal loss blocks benchy nightly promotion (WARN → block); unblock only with deck-gate evidence on the current binary.
- FW-03 OTA signing (needs a key-provisioning decision); FW-07/08 firmware behavior changes (need on-device validation).
- Defect backlog: BROKEN-002..005 (skirt drift, hole walls, spline overshoot, stray veto).
- Hardware-gated: Q9/Q10 sag rig, wave/tent/arch print validation, 3D ironing, union-hull merge, anchored-trim residual.

## Next

- LIVE-01 resolved (CLAIM-276): all 360 OOB points were Support-role beads, off-part by design; the gate was wrong, not the slicer. `out_of_bounds_print_paths` is now role-aware (0.41 mm for model roles, 5.0 mm off-part drift pin) and green.
- Roof anchor change (benchy layer 168): verify with a green slicer run in a private `CARGO_TARGET_DIR`.
- Reviewer proposals (2026-11-12): incremental `.vir` footer CRC (replaces the 1 MB read-back); per-layer reuse of the parity index in `bead_inside_solid`.
