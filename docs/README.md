# TesseraSlice Documentation

## Documentation Index

### Architecture
- [Architecture Overview](architecture/overview.md) - System architecture overview
- [Slicer Pipeline](architecture/slicer_pipeline.md) - End-to-end slicing pipeline
- [ECS World](architecture/ecs_world.md) - Entity Component System design
- [Brick Stacking](architecture/brick_stacking.md) - Interlocking brick layer system
- [Travel Optimization](architecture/travel_optimization.md) - Island-major travel planning

### API Reference
- [Pipeline API](api/pipeline.md) - Main slicer pipeline API
- [Profile Configuration](api/profile.md) - SynthesizedSliceProfile reference
- [Adaptive Width Config](api/adaptive_width.md) - AdaptiveWidthConfig reference
- [Bridge Config](api/bridge_config.md) - BridgeConfig reference
- [Intent Vector](api/intent_vector.md) - IntentVector & solver reference

### Development
- [Claims Ledger](../development/CLAIMS_LEDGER.md) - Immutable work claims
- [Work Log](development/WORK_LOG.md) - Detailed technical implementation log
- [Build & Test](development/build_test.md) - Build and test procedures
- [Debugging](development/debugging.md) - Debugging procedures

### Audit & Compliance
- [Layer Audit](audit/layer_audit.md) - Layer-by-layer comparison vs PrusaSlicer
- [Audit Summary](audit/summary.md) - High-level audit findings
- [Gap Analysis](audit/gap_analysis.md) - Remaining gaps vs standard slicers

### Testing
- [Test Infrastructure](testing/infrastructure.md) - Test suite organization
- [Benchmarks](testing/benchmarks.md) - Benchmark suite & results
- [Regression Tests](testing/regression.md) - Regression test suite

### Guides
- [Quick Start](guides/quick_start.md) - Getting started
- [Configuration](guides/configuration.md) - Profile configuration guide
- [Troubleshooting](guides/troubleshooting.md) - Common issues

---

## Quick Links

| Document | Purpose |
|----------|---------|
| [WORK_LOG.md](../development/WORK_LOG.md) | Complete technical implementation log |
| [CLAIMS_LEDGER.md](../development/CLAIMS_LEDGER.md) | Immutable work claims |
| [AUDIT_SUMMARY.md](../audit/summary.md) | High-level audit findings |
| [IMPLEMENTATION_SUMMARY.md](../IMPLEMENTATION_SUMMARY.md) | Implementation overview |

---

## Quick Start

```bash
# Build
export PATH=/home/dan/.cargo/bin:$PATH
cargo build -p tessera-slicer -p vectra-cli --release

# Test (900+ tests)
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
# Full test suite (900+ tests)
export PATH=/home/dan/.cargo/bin:$PATH
cargo test -p tessera-slicer -p vectra-cli

# Specific test
cargo test test_speed_for_bead_overhang -p tessera-slicer

# Release build
cargo build -p tessera-slicer -p vectra-cli --release
```