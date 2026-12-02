# TesseraSlice Documentation

## Documentation Index

### Architecture
- [Research Specification](architecture/RESEARCH_SPEC.md) - Deep mathematical derivations and pseudocode for all 5 Pillars
- [VFA Architecture](architecture/vfa.md) - Vector Field Algorithm reference architecture
- [System Architecture](architecture/System%20Architecture%20Specification_%20Bare-Metal%20Multi-Core%20Rust%20Control%20Stack%20&%20Out-of-Core%20Streaming%20Slicer%20(Flashforge%20Adventurer%205M%20Target).txt) - Bare-metal multi-core architecture
- [Technical White Paper](architecture/Technical%20White%20Paper_%20VectraFW%20&%20TesseraSlice%20Control%20Stack%20Architecture.txt) - Control stack architecture

### Audit & Compliance
- [Layer Audit](audit/LAYER_AUDIT_VS_SLICERS.md) - Layer-by-layer comparison vs PrusaSlicer/OrcaSlicer
- [Final Audit Summary](audit/FINAL_AUDIT_SUMMARY.md) - High-level audit findings
- [Gap Audit Report](audit/GAP_AUDIT_REPORT.md) - Remaining gaps vs standard slicers
- [Audit & Optimizations](audit/AUDIT_AND_OPTIMIZATIONS.md) - Audit findings and optimizations
- [Hardware Reference](audit/Flashforge%20Adventurer%205M%20(AD5M%20Non-Pro)%20Audited%20Hardware%20Reference%20Report.txt) - Hardware reference report

### Development
- [Feature and Work Ledger](development/FEATURE_WORK_LEDGER.md) - **Sole active human planning/work ledger** for firmware and slicer work
- [Ledger Cleanup Plan](development/LEDGER_CLEANUP_PLAN.md) - Source inventory, retention/removal derivation, and archive disposition
- [Claims Ledger](development/CLAIMS_LEDGER.md) - Append-only work claims (query/append via [claims_cli](CLAIMS_CLI.md)); CLAIM-276+ (older entries archived); hash-chained JSONL mirror at `claims/claims.jsonl`
- [Claims Ledger Archive](development/CLAIMS_LEDGER_ARCHIVE.md) - Frozen snapshot of CLAIM-001..275 + resolved BROKEN-001..007 (archived 2026-11-14, CLAIM-309)
- [Claim Protocol](CLAIM_PROTOCOL.md) - Mandatory claim-staking ritual (stake/record/push, yield rules) + `tools/claim.sh` automation

Historical records below are archived in place and are **not active queues**. See the cleanup plan for their disposition:
- [Root Work Log](../WORK_LOG.md) and [Detailed Work Log](development/WORK_LOG.md) - Delivery/session and engineering narratives
- [Master Feature Matrix](development/TODO_MASTER_750.md), [Session TODO](development/TODO.md), and [Phase 2 TODO](development/TODO_PHASE2.md) - Checked requirements/burndown history
- [Implementation Plan](development/IMPLEMENTATION_PLAN.md), [Implementation Summary](development/IMPLEMENTATION_SUMMARY.md), and [Roadmap](development/ROADMAP.md) - Original plans and completion snapshots
- [Kickoff](development/KICKOFF.md) and [Original Request](development/ORIGINAL_REQUEST.md) - Historical onboarding and requirements provenance
- [Efficiency Checklist](efficiency_overhaul_checklist_ledger.md) - Archived specialist campaign with hardware-validation lineage

### Testing
- [Test Infrastructure](testing/TEST_INFRA.md) - Test suite organization
- [Test Ready](testing/TEST_READY.md) - Test suite readiness checklist
- [Local LLM Testing](testing/LOCAL_LLM_TESTING_2026-11-09.md) - work_intake LLMAgent local-endpoint test report (2026-11-09)

### Guides
- [Air.md](guides/air.md) - Air reference

---

## Quick Links

| Document | Purpose |
|----------|---------|
| [FEATURE_WORK_LEDGER.md](development/FEATURE_WORK_LEDGER.md) | Active feature plan and remaining-work status |
| [CLAIMS_LEDGER.md](development/CLAIMS_LEDGER.md) | Append-only work claims |
| [LEDGER_CLEANUP_PLAN.md](development/LEDGER_CLEANUP_PLAN.md) | Source retention, archive, and exclusion map |
| [WORK_LOG.md](development/WORK_LOG.md) | Archived dated engineering log |
| [FINAL_AUDIT_SUMMARY.md](audit/FINAL_AUDIT_SUMMARY.md) | Dated high-level audit findings |
| [IMPLEMENTATION_SUMMARY.md](development/IMPLEMENTATION_SUMMARY.md) | Historical implementation overview |
| [LAYER_AUDIT_VS_SLICERS.md](audit/LAYER_AUDIT_VS_SLICERS.md) | Layer-by-layer comparison vs PrusaSlicer/OrcaSlicer |

---

## Quick Start

```bash
# Build
export PATH=/home/dan/.cargo/bin:$PATH
cargo build -p tessera-slicer -p vectra-cli --release

# Fast gate (slicer + CLI regression tests)
cargo test -p tessera-slicer -p vectra-cli

# Full audit on Benchy
# Canonical benchy slice for the viewer gates (writes target/benchy.vir; the
# runtime probe pins this slice's md5, and validate.sh --full slices it when missing)
sh tools/slice_benchy.sh
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl

**Benchy slice identity.** `sh tools/slice_benchy.sh` prints the md5 of the slice
it produces; that is the only canonical benchy `.vir`, and
the probe rejects a `.vir` hashed any other way. The pin has moved twice, both times with the slicer:

| fixture | md5 | era |
| --- | --- | --- |
| benchy | `5b1323c73a7d5075a162acc46e737f7d` | current — since CLAIM-924 (`0682718`, 2026-11-26) |
| benchy | `ea0a39af…` | CLAIM-304 (2026-11-13) → CLAIM-924 |
| benchy | `24ca14d8…` | before CLAIM-304 |
| benchy | `0572c7dd…` | VPB1-only delivery (`b9580a9`, 2026-11-22) → CLAIM-924 |
| benchy | `20a9bb6f…` | quoted for 2026-11-23; reproducible from neither the 11-22 nor 11-23 tree under this intent, so non-canonical or local |
| cube | `a2aaffb9952087abe4d648a9cf0e99dd` | current — since between 2026-11-14 and 2026-11-19 |
| cube | `8ae1d47b…` | the 2026-11-09…14 pin |

The cube's move is its own change, not CLAIM-924: the benchy slice was still
`ea0a39af…` on 2026-11-19 while the cube already hashed `a2aaffb9…`, so it is a
fixture-specific output change in that window.

The benchy pin moved more often than the two eras above: `b9580a9` (VPB1-only
delivery, 2026-11-22) emits `0572c7dd…`, which is why a doc quoting `ea0a39af…`
after that date was already wrong before CLAIM-924 touched the skin spans.

No doc pins a numeric md5 for the other benchmark fixtures, so they cannot drift
the way the cube did — the 2026-11-12 design note only says "dragon unchanged".
For the record, at HEAD: `dragon.stl` → `8cf06eb3…`, and
`generated/overhang_test.stl` (byte-identical STL to
`benchmark_models/overhang_torture.stl`) → `2a4ceb7c…`.

Every hash above lives in `tools/fixtures.md5` (`<fixture> <md5> <status>`:
current pins, superseded ones, and recorded-but-ungated measurements) — the one
machine-readable source that this gate, `tools/slice_benchy.sh` and
`viewer/tests/runtime_nozzle_probe.js` all read. A deliberate recapture edits
that one file; the gate fails outright if it cannot read a pin from it, and the
suite fails if the manifest, this table and the probe ever disagree.

Claims, plans and work logs that quote an older md5 are a record of what held on
their date, not a current gate: re-check with `sh tools/slice_benchy.sh`, and
re-pin deliberately (`PROBE_RECAPTURE=1 node viewer/tests/runtime_nozzle_probe.js`)
only when a slicer change is meant to move it.

That rule is enforced cheaply by `sh tools/check_benchy_md5.sh` (part of the
fast gate): any non-archived doc that quotes `ea0a39af…`, `24ca14d8…` or the cube's
`8ae1d47b…` must also carry a provenance note (any line containing "then-canonical") saying
the hash was the pin on its date and is no longer the current one; this table is the one place allowed to state the chain
without one. Archives — the ledger, its JSONL mirror and the work logs — are
exempt.

# Benchmark suite (16 models)
cargo run --release -p vectra-cli --example benchmark_runner

# Statistical analysis vs ground truth
cargo run --release -p vectra-cli --example statistical_slice_analysis -- tests/fixtures/3d_benchy.stl
```

---

## Architecture Overview

```
TesseraSlice Pipeline:
├── Intent Solver (5-axis → SynthesizedSliceProfile)
├── Mesh Slicer (STL → contours per layer)
├── Pipeline (per layer):
│   ├── Perimeters (concentric, inner-first)
│   ├── Infill (adaptive width, clipped vs inner walls)
│   ├── Bridging (multi-pass, stride=2 + gap fill)
│   ├── Brick Stacking (staggered Z, radial keyways)
│   ├── Scarf Seams (continuous Z-seam)
│   └── DAG Topological Sort (Z-elevation tie-break)
└── VectraIR Output (quintic spline packets)
```

---

## Key Configuration

```rust
// Standard quality profile
IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5)  // speed, quality, strength, economy, support_free

// Adaptive widths (SynthesizedSliceProfile.adaptive_width)
AdaptiveWidthConfig {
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
```

---

## Test Commands

```bash
# Fast gate (slicer + CLI regression tests)
export PATH=/home/dan/.cargo/bin:$PATH
cargo test -p tessera-slicer -p vectra-cli

# Specific test
cargo test test_speed_for_bead_overhang -p tessera-slicer

# Release build
cargo build -p tessera-slicer -p vectra-cli --release
```