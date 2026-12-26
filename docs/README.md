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
- [Allocation Inversion Playbook](audit/ALLOC_INVERSION_PLAYBOOK.md) - Detecting ops-down/bytes-up pool stealing with `diff_perf_log.py` and AnTT invariants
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
the probe rejects a `.vir` hashed any other way. The pin has moved several times, each time with the slicer:

| fixture | md5 | era |
| --- | --- | --- |
| benchy | `410d3dcd126878bdb367d01256d6af48` | current — since 2026-12-26 (VPB3 variable-length packet codec, up-ported perf waves, BROKEN-005 gate alignment) |
| benchy | `4fbd3391…` | 2026-12-26 (out-of-core `.vslab`, BeadVertices enum migration, collision/clipper passes) |
| benchy | `79e68528…` | 2026-12-15 → 2026-12-26 (analytic continuous-wave 1:1 Gyroid infill) |
| benchy | `b8a8c4d5…` | 2026-12-15 Marching Squares 0.5mm / 3x Z-stretch Gyroid infill | <!-- md5-note: benchy -->
| benchy | `fe57c9bb…` | 2026-12-15 sparse infill hole-clipping fix |
| benchy | `5b1323c7…` | CLAIM-924 (`0682718`, 2026-11-26) → 2026-12-15 |
| benchy | `ea0a39af…` | CLAIM-304 (2026-11-13) → CLAIM-924 |
| benchy | `24ca14d8…` | before CLAIM-304 |
| benchy | `0572c7dd…` | VPB1-only delivery (`b9580a9`, 2026-11-22) → CLAIM-924 |
| benchy | `20a9bb6f…` | quoted for 2026-11-23; reproducible from neither the 11-22 nor 11-23 tree under this intent, so non-canonical or local |
| cube | `be374aa674e2827495484fe4f3f1036d` | current — since 2026-12-26 (VPB3 variable-length packet codec, up-ported perf waves, BROKEN-005 gate alignment) |
| cube | `36c00514…` | 2026-12-15 → 2026-12-26 (analytic continuous-wave 1:1 Gyroid infill) |
| cube | `66c316ca…` | 2026-12-15 Marching Squares 0.5mm / 3x Z-stretch Gyroid infill | <!-- md5-note: cube -->
| cube | `a2aaffb9…` | 2026-11-19 → 2026-12-15 |
| cube | `8ae1d47b…` | the 2026-11-09…14 pin |

The cube's move is its own change, not CLAIM-924: the benchy slice was still
`ea0a39af…` on 2026-11-19 while the cube already hashed `a2aaffb9…`, so it is a
fixture-specific output change in that window.

The benchy pin moved more often than the two eras above: `b9580a9` (VPB1-only
delivery, 2026-11-22) emits `0572c7dd…`, which is why a doc quoting `ea0a39af…`
after that date was already wrong before CLAIM-924 touched the skin spans.

No doc pins a numeric md5 for the other benchmark fixtures, so they cannot drift
the way the cube did — the 2026-11-12 design note only says "dragon unchanged".
For the record, at HEAD: `dragon.stl` → `f8538289…`, and
`generated/overhang_test.stl` (byte-identical STL to
`benchmark_models/overhang_torture.stl`) → `31c60c9b…`.

Every hash above lives in `tools/fixtures.md5`, the one machine-readable source:

```
<fixture>  <md5>  <status>  <stl|->  [<tier>]  [<stl-md5>|-]
```

`current` pins must be quoted here and reproduced by a slice, `superseded` ones
need an `md5-note: <fixture>` tag wherever they are quoted, `recorded` rows are
measurements: the verifier slices them, but no doc has to quote them. `tier`
decides when a pin is re-derived: the `fast` row (cube — ~2s a slice on a
USB-backed target dir, measured 1895ms for the tier 2026-12-13) is checked by
the **fast** gate, everything else (benchy, dragon, overhang and the ten
catalog models) only by the full one, so a stale cheap pin fails at
commit time instead of at the next full run. The catalog rows stay `full` on
purpose: `tools/slice_fixture.sh` re-stamps the slicer fingerprint per slice, so
six rows in the fast tier cost 5.6 s against a 5 s budget, while the catalog gate
covers their *identity* in 0.2 s. The fast pass runs with
`--release-only`: if `target/release/vectra-cli` is missing or stale it prints an
explicit SKIP, because the commit-level gate must never start a cargo build and
an old binary would verify pins against code that is no longer in the tree.
Staleness is a **content fingerprint** of the slicer inputs — the `*.rs` and
`Cargo.toml` files of the normal+build dependency closure of `vectra-cli`
(resolved via `cargo metadata --offline`, so renderer-only crates such as
`tessera-render`/`vectra-layer-viz` never force a rebuild), plus `Cargo.toml`,
`Cargo.lock` and, when present, `.cargo/config.toml` and the `rust-toolchain*`
files — recorded beside
the binary (`vectra-cli.sources.md5`, written whenever the tooling uses or builds
it, or by `sh tools/fixtures.sh stamp`), not an mtime: a checkout or archive restore
stamps every source with "now" and would otherwise make a fresh binary look
stale. mtimes are only the fallback when no fingerprint exists, and that SKIP
says so — it names the newer file and warns it may be a false alarm after a
checkout, which `sh tools/fixtures.sh stamp --force` clears. `stamp` refuses a
binary the tree has moved past and `--build` rebuilds before recording, so a
stamp can never launder an out-of-date slicer back into the gate. `tools/slice_fixture.sh` applies
the same rule and rebuilds through cargo instead of slicing with a stale binary;
with no cargo in reach it refuses (exit 3) rather than measure stale code, and
`FIXTURES_CARGO_SHIM` points it at the cargo shim (default
`tools/rust/cargo/bin`) so a host without one can be exercised. Everything reads it through `tools/fixtures_lib.sh`
(doc gate, pin verifier, CLI), and `viewer/tests/runtime_nozzle_probe.js` reads
the benchy row directly — none of them keeps a hash of its own.

The live rows below are **generated**, not written: `sh tools/fixtures.sh table`
prints them and the doc gate fails when this block disagrees with the manifest.
Superseded history stays in the chain table above, so there is one place per fact.

<!-- fixtures-table:start -->
| fixture | pin | status | tier |
| --- | --- | --- | --- |
| benchy | `410d3dcd126878bdb367d01256d6af48` | current | full |
| cube | `be374aa674e2827495484fe4f3f1036d` | current | fast |
| dragon | `f85382892bf34c31f5969cc8aa49217e` | recorded | full |
| overhang | `31c60c9b0f5d7561341312de60de3aea` | recorded | full |
| calibration_cube | `5412e32ebe4b43c5adbbc2dccdf87c95` | recorded | full |
| tolerance_gauge | `6905315dc60ed896dc1a665411813796` | recorded | full |
| bridge_torture | `1a76e5ca16d0e7706c10693f174a7379` | recorded | full |
| thin_feature_stress | `da9182784f07d51df02c49625f78da3f` | recorded | full |
| autodesk_kickstarter_fdm | `3d317dd70845a0433096ca34e411ca62` | recorded | full |
| all_in_one_torture | `7c3939c188c9cd954c39512ba0e7b1ea` | recorded | full |
| print_in_place_flexi_rex | `e9ede5daa79bda10ee36f17b247de6b7` | recorded | full |
| stanford_bunny | `101499e9bf271f7c72c408dba6398eb0` | recorded | full |
| dragon_high_poly | `b9cd8e73b88be92dc275b3945326b355` | recorded | full |
<!-- fixtures-table:end -->

`stl-md5` is the fixture file's own md5. A re-exported or swapped model is then
reported as "the fixture file changed" instead of surfacing as a mystery "the
slicer emits a different .vir"; re-record it with
`sh tools/fixtures.sh stl-pin <fixture>` (and re-pin the slice if it moved).

A gate run that verifies **nothing** is red, not green: the pin verifier exits 3
when every row was skipped, and only `FIXTURES_ALLOW_PIN_SKIP=1` turns that into
an explicitly-flagged pass ("NOT a pass") on a host that cannot slice. The fast
tier also carries a cost budget (`FIXTURES_FAST_BUDGET_MS`, default 5000): if a
`fast` fixture grows past it the gate fails and tells you to move it to `full`.

The app's catalog is a **second list of fixtures**, so it gets its own gate:
every STL `tools/serve.py` can serve (`BENCHMARK_MODELS` plus the `DEFAULT_STL`
behind `/api/slice?default=`) must be a model some manifest row pins. Identity is
the row's `stl-md5`, not the path — `benchmark_models/overhang_torture.stl` and
`generated/overhang_test.stl` are byte-identical and share one pin — so a model
that appears, or is swapped, in the catalog fails the gate even though no doc
mentions it.

| tool | what it does |
| --- | --- |
| `sh tools/fixtures.sh check` | schema-validate the manifest (hex, statuses, one current per fixture, stl exists) |
| `sh tools/fixtures.sh pin <fixture>` | slice, then rewrite the manifest (old current demoted to superseded) |
| `sh tools/fixtures.sh audit` | per row: when the hash appeared and how many files still mention it (same file list as the doc gate) |
| `sh tools/fixtures.sh stl-pin <fixture>` | re-record the fixture file's md5 after a deliberate model swap |
| `sh tools/fixtures.sh table` | print the tier table this section must contain |
| `sh tools/fixtures.sh stamp [--build\|--force]` | record the slicer's source fingerprint beside the binary |
| `sh tools/slice_fixture.sh <fixture>` | canonical slice of any fixture (`slice_benchy.sh` delegates to it) |
| `sh tools/verify_fixture_pins.sh --tier fast\|full\|all` | **pin-still-true gate**: slice each current/recorded pin and compare (fast gate runs `fast`, full runs `all`) |
| `sh tools/check_fixture_md5.sh` | **doc gate**: every current pin quoted here, no untagged superseded quote, no 32-hex token that is not a manifest row, tier table current |
| `sh tools/check_catalog_pins.sh` | **catalog gate**: every STL `serve.py` can serve is pinned, matched by the row's `stl-md5` so one model at two paths is one pin |

Claims, plans and work logs that quote an older md5 are a record of what held on
their date, not a current gate: re-check with `sh tools/slice_benchy.sh`, and
re-pin deliberately (`PROBE_RECAPTURE=1 node viewer/tests/runtime_nozzle_probe.js`)
only when a slicer change is meant to move it.

That rule is enforced by two cheap gates — the doc gate and the pin verifier,
both of which run in the fast tier (cheap rows) and in the full tier (all rows),
described above. Each ends with one summary line saying how much it actually
checked, so a green gate is not mistaken for a thorough one:

```
[fixture-md5] OK: verified 7 of 17 row(s) (2 current quoted, 5 superseded guarded), 10 recorded not gated, 2958 ms, 596 file(s) scanned, 4 archived excluded
[fixture-catalog] OK: verified 12 of 12 served model(s) pinned, 0 missing, 0 unpinned, 205 ms
[fixture-pins] OK: verified 2 of 2 row(s), 0 skipped, 1537 ms (tier fast)
[validate] FAST GATE GREEN — pins 2 of 2 rows verified, 0 skipped, 1537 ms; docs 7 of 17 rows verified, 2958 ms; catalog 12 of 12 models verified, 205 ms
```

The gate's own verdict carries those counts, so a green cannot hide a run that
verified nothing: when every pin row was skipped it says
`FAST GATE GREEN — PINS NOT VERIFIED (0 of 2 rows verified, 2 skipped …)` instead,
and the step line reads `0 of 2 rows verified` rather than a bare OK.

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