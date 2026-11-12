# Work Log - Tessera Slicer Project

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

- **Slicer:** benchy 211 layers, release wall 4.89 s / dev ≈5.00 s (CLAIM-268/270), peak RSS 14.5 MB (CLAIM-258). Every perf change gates on `cmp`-identical `.vir` output (benchy: 10,161,808 bytes).
- **Ship set:** 3.79 MB, under the 5 MB target (CLAIM-253); release CLI 0.92 MB; firmware flash ≈160 KB total (baselines in `docs/audit/LEAN_SIZE_PASS_2026-11-11.md`).
- **Hot-path machinery:** uniform-grid parity index (bridging) plus bbox/grid prefilters on the multiwall, nesting, hole, collision-gate, support-seed, brim, travel and infill paths; spatial-hash schwarz-diamond infill; separable gyroid trig; BTreeSet brick constraints; linear `encode_bead` (CLAIM-215, 253..271; evidence in the claims ledger).
- **Robustness:** stress and edge-case suite green (CLAIM-272..274): degenerate/flat/garbage inputs exit 1 with clear errors; dragon stress run RSS bounded at 20.5 MB; viewer smoke with slice PASS in both viewports; `vectra-cli` 18/0.
- **Lean 4:** all FDM feature areas covered by 15 green modules, zero `sorry`/`admit`, `lake build` green (lean4 v4.35.0, pure core, no Mathlib); GAP-L1..L14 invariant program with Rust traceability (`lean/README.md`).
- **Firmware:** FW-09 (512 B command cap, bounded free-list allocator) and FW-10 (banded lookahead solver) in.

## Active

- Slicer performance: A = hoist the bridge parity index out of the 4-angle probe (`crates/tessera-slicer/src/bridging.rs`; the index is built per `collect_bridge_spans` call); B1 = cross-layer multiwall ring cache; B3 = consolidate the per-pass spatial indexes into one shared per-layer index; C2/C1 = deterministic parallelism (contour/geometry overlap, then frontier-scheduled per-island work over the print-order DAG).
- Scoreboard: re-run `scripts/bench_vs_prusa.py` on the current binary; recorded comparisons predate the lean/size/perf passes.

## Blocked

- Deck 41-45 signal loss blocks benchy nightly promotion (WARN → block); unblock only with deck-gate evidence on the current binary.
- FW-03 OTA signing (needs a key-provisioning decision); FW-07/08 firmware behavior changes (need on-device validation).
- Defect backlog: BROKEN-002..005 (skirt drift, hole walls, spline overshoot, stray veto).
- Hardware-gated: Q9/Q10 sag rig, wave/tent/arch print validation, 3D ironing, union-hull merge, anchored-trim residual.

## Next

- LIVE-01 (76 OOB print paths at benchy layer 0): wire the GAP-L4 quintic-overshoot bound into the runtime clamp (the current clamp covers vertices, not spline bulge).
- Roof anchor change (benchy layer 168): verify with a green slicer run in a private `CARGO_TARGET_DIR`.
- Reviewer proposals (2026-11-12): incremental `.vir` footer CRC (replaces the 1 MB read-back); per-layer reuse of the parity index in `bead_inside_solid`.
