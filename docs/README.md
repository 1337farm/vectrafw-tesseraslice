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
- [Claims Ledger](development/CLAIMS_LEDGER.md) - Append-only work claims (query/append via [claims_cli](CLAIMS_CLI.md)); CLAIM-276+ (older entries archived); hash-chained JSONL mirror at `claims/claims.jsonl`
- [Claims Ledger Archive](development/CLAIMS_LEDGER_ARCHIVE.md) - Frozen snapshot of CLAIM-001..275 + resolved BROKEN-001..007 (archived 2026-11-14, CLAIM-309)
- [Claim Protocol](CLAIM_PROTOCOL.md) - Mandatory claim-staking ritual (stake/record/push, yield rules) + `tools/claim.sh` automation
- [Work Log](development/WORK_LOG.md) - Team coordination / dated implementation log
- [Implementation Plan](development/IMPLEMENTATION_PLAN.md) - Fix 10 high-impact defects
- [Implementation Summary](development/IMPLEMENTATION_SUMMARY.md) - Implementation overview
- [Roadmap](development/ROADMAP.md) - Prioritized engineering TODO list
- [Kickoff](development/KICKOFF.md) - Kickoff document with task references
- [Original Request](development/ORIGINAL_REQUEST.md) - Original request specification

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
| [WORK_LOG.md](development/WORK_LOG.md) | Dated team-coordination implementation log |
| [CLAIMS_LEDGER.md](development/CLAIMS_LEDGER.md) | Append-only work claims |
| [FINAL_AUDIT_SUMMARY.md](audit/FINAL_AUDIT_SUMMARY.md) | High-level audit findings |
| [IMPLEMENTATION_SUMMARY.md](development/IMPLEMENTATION_SUMMARY.md) | Implementation overview |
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
cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl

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