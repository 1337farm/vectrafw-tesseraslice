# LEAN Algorithm Audit & Slicer Tuning — 2026-11-12

> *md5 note (CLAIM-965): the md5 quoted here was the pin on this document's date. CLAIM-924 (`0682718`) has since moved the canonical benchy slice, so the current pin is `5b1323c7…` — see docs/README.md. The measurements below stand; they were taken against the then-canonical slice.*
<!-- md5-note: benchy -->

## Goal

Speed up the slicing algorithms with two deliverables:

1. **Lean algorithm audits** — a repeatable gate that measures where a slice spends its
   wall clock, whether each hot algorithm still matches its declared complexity, and
   whether the toolpaths carry wasted geometry.
2. **Tuning to the bare metal** — act on what the audit measured, keeping the `.vir`
   output byte-identical (AGENTS.md fidelity rule).

Repro (both profiles, feature off for ship builds):

```bash
# Audit gate (stage ledger on, three gates, exit 1 on violation)
cargo run -p vectra-cli --example audit_lean_algorithms --features lean-profile -- \
    tests/fixtures/3d_benchy.stl
# Ship behaviour is unchanged without the feature; the ledger compiles away.
cargo test -p tessera-slicer --lib
```

## Audit tool

`crates/vectra-cli/examples/audit_lean_algorithms.rs` runs three gates and prints
`LEAN-STAGE*`, `LEAN-COMPLEXITY-ROW`, `LEAN-WASTE*` lines plus a `PASS`/`FAIL` verdict:

| Gate | What it measures | Failure rule |
| --- | --- | --- |
| Stage ledger | Per-pass wall time and call count inside `execute_full_layer_with_infill_supports_and_lookahead`, summed across the slice | No pass ran, or instrumented time exceeds wall time (nested buckets) |
| Empirical complexity | Doubling experiment (`n` → `4n`, min of 3 runs) on `classify_contour_nesting`, `generate_multiwall_perimeters`, `offset_polygon_contour`, `generate_parallel_scanlines`, `plan_layer_travel` | Measured exponent exceeds the algorithm's declared budget |
| Output waste | Degenerate geometry in the produced beads (duplicate consecutive vertices, beads with < 2 vertices) | Zero-length segments above 1% of all segments (closed-loop seam repeats are benign and required for byte-identical output) |

The ledger itself is `crates/tessera-slicer/src/lean_profile.rs`: `Stage` (`:21`) and
`stage()` (`:108` enabled, `:118` disabled). With `lean-profile` off, `stage(st, f)` is
literally `f()` — no clock read, no atomics, so firmware/wasm/ship builds are unchanged.
With the feature on it links `std` for `Instant` and records into a fixed-size table read
back by `snapshot()`. 16 call sites are wrapped in `pipeline.rs` (nesting, adhesion,
walls, infill, medial fill, bridging, clip, travel, encode) and one in `bridging.rs`.

## What the audit found (benchy, 211 layers, before any tuning)

```
pass=bridge spans          calls=506   ms=755.48   share=80.4%
pass=bridge parity index   calls=2024  ms= 52.43   share= 8.0%
pass=spline encoding       calls=8721  ms= 82.92   share= 8.8%
pass=infill + solid skin   calls=512   ms= 35.90
pass=solid-region clip     calls=210   ms= 30.97
pass=multi-wall offsetting calls=664   ms= 18.66
pass=medial-axis walls     calls=510   ms= 14.78
pass=contour nesting       calls=210   ms=  0.98
```

Two real defects, both invisible before the ledger existed:

1. **Bridging = 80% of slice time.** `ContourParityIndex::point_in_solid_parity` asked the
   even-odd containment question with O(sum of previous-layer vertices) per sample point,
   and the bridge scan asks it on every chord sample of every island, four times (one per
   candidate angle). The index was also rebuilt per probe: 2024 builds per benchy slice.
2. **`generate_multiwall_perimeters` was quadratic in vertex count.** The complexity gate
   measured exponent **1.89** against a 1.40 budget: `contain_ring_vertices` ran
   `point_in_polygon_vertices` (O(base verts)) for every ring vertex, on every ring.

## Changes

| File | Change | Why it is output-identical |
| --- | --- | --- |
| `crates/tessera-slicer/src/bridging.rs:44` | `ContourParityIndex` is now a Y-band edge index: edges bucketed by Y span, a query visits only edges whose span covers its Y | Edges are stored in the same `(pts[i], pts[i-1])` order as `point_in_polygon_vertices` and evaluated with the same crossing predicate, so per-contour parity (and the even-odd count over contours) is unchanged. Pinned by `band_index_matches_brute_force_parity` (`:777`) over a 87k-point grid plus degenerate inputs |
| `crates/tessera-slicer/src/bridging.rs:357` | New `collect_bridge_spans_indexed(&…, &ContourParityIndex, …)`; `select_optimal_with_spans` builds the index once for all four angle probes | Same span set in the same order; `collect_bridge_spans` keeps its signature and behaviour for callers/tests. Pinned by `indexed_spans_match_public_collect` (`:818`) |
| `crates/tessera-slicer/src/polygon_clipper.rs:554` | `PolygonEdgeBands` Y-band index used by `contain_ring_vertices` (`:616`) instead of a ray cast per ring vertex | Same `(pts[i], pts[i-1])` edges + same predicate as `point_in_polygon_vertices`. Pinned by `banded_contains_matches_point_in_polygon` (`:1278`) on a dense grid over a concave 64-vertex star |
| `crates/tessera-slicer/src/lean_profile.rs` (new) | Opt-in stage ledger, zero-cost when the feature is off | Feature is off in every ship build; disabled `stage()` is the bare call |
| `crates/tessera-slicer/src/pipeline.rs` | 16 `stage(...)` wraps at pass call sites | Timing only; feature-gated away without `lean-profile` |
| `crates/vectra-cli/examples/audit_lean_algorithms.rs` (new) | The three-gate audit tool | Tooling only |

## Measurements (this VM, dev profile `opt-level=1`, min of 3 runs, CLI wall clock)

| Model | Before | After | Speedup | Output |
| --- | --- | --- | --- | --- |
| calibration_cube.stl (44 layers) | 42 ms | 34 ms | **1.21×** | byte-identical (`cmp`) |
| 3d_benchy.stl (211 layers) | 1984 ms | 1379 ms | **1.44×** | byte-identical (`cmp`), md5 `24ca14d8…b0b` before and after |

Stage ledger after tuning (same benchy slice): bridge spans 755.48 → **210.20 ms**,
bridge parity index 52.43 → **3.99 ms** (2024 → 506 builds), everything else unchanged
within run-to-run noise.

Complexity gate (benchy fixture, same command):

| Algorithm | Before exponent | After exponent | Budget | Verdict |
| --- | --- | --- | --- | --- |
| `generate_multiwall_perimeters` | 1.89 | **1.19** | 1.40 | FAIL → **PASS** |
| `offset_polygon_contour` | 0.99 | 1.00 | 1.40 | PASS |
| `generate_parallel_scanlines` | 0.89 | 0.89 | 1.60 | PASS |
| `classify_contour_nesting` | 2.02 | 2.02 | 2.35 | PASS (declared O(n²)) |
| `plan_layer_travel(NN+2opt)` | 1.98 | 1.99 | 2.40 | PASS (declared O(n²) × iterations) |

Waste gate: benchy 104 249 segments, 628 zero-length (0.602%, top role
`Perimeter::Outer:455`), 0 short beads, 0 empty layers → PASS at the 1% budget. Those
repeats are closed-loop seam vertices; removing them would change `.vir` bytes, so the
gate is a growth tripwire rather than a zero target.

## Verification

- `cargo test -p tessera-slicer -p vectra-core -p vectra-motion`: **374 lib tests + 17
  integration suites green, 0 failures** (includes the two new bridging pins and the new
  polygon-clipper pin).
- `cargo test -p tessera-slicer --lib --features lean-profile`: 374/374 green.
- `cargo test -p vectra-cli`: 17/17 green.
- `cargo check -p tessera-slicer` and `--features lean-profile`: clean.
- Audit tool: `LEAN-ALGO-AUDIT PASS (0 violations)` on cube and benchy.
- `.vir` byte identity on both fixtures via `cmp` against a pre-change binary's output.

## Residual waste (measured, not yet addressed)

| Candidate | Evidence | Risk |
| --- | --- | --- |
| Bridge scan still 52% of instrumented time | 210 ms/506 calls after the index fix; cost is the chord sample lattice itself | An "island fully supported" early-out must reproduce the exact sample lattice to stay byte-identical |
| Spline encoding 21% | 85 ms/8721 calls | Encoding is on the `.vir` byte path; any change is a fidelity decision |
| `plan_layer_travel` NN+2opt exponent ~1.99 | complexity gate, within the declared budget | 2-opt is order-locked by design (Lean GAP-L13) |
| ~700 ms unattributed | outside the instrumented passes: mesh slicing, DAG sort, support/brick/scarf/fins passes, `.vir` streaming | Needs a second instrumented band (slicer front-end) |

## Benchmark vs PrusaSlicer (2026-11-12)

### Getting a reference slicer that runs on this host

The repo-local aarch64 tree (`tools/prusaslicer/prusa-slicer-3x`, a flatpak wrapper needing
`flatpak-data/`) cannot run on this x86_64 VM. Resolution: assemble the distro build the same
way `tools/install.sh` handles the arm64 deb — repo-local, unprivileged, no flatpak:

```bash
# user-local apt state (no root needed: every Dir is redirected to /tmp)
apt-get -o Dir::State::lists=/tmp/apt/lists -o Dir::Cache=/tmp/apt/cache \
        -o Dir::Etc::SourceParts=/tmp/apt/etc/apt/sources.list.d \
        -o Dir::State::status=/var/lib/dpkg/status update
# prusa-slicer + its 121 deps from Ubuntu noble, fetched as .debs and unpacked, not installed
apt-get ... install --print-uris -y prusa-slicer   # -> 122 URLs, 167 MB
for d in cache-2x/*.deb; do dpkg -x "$d" root-2x; done
# wrapper: LD_LIBRARY_PATH -> root-2x/usr/lib/x86_64-linux-gnu, repo-local HOME
tools/prusaslicer/prusa-slicer --version   # PrusaSlicer-2.7.2+UNKNOWN based on Slic3r
```

Everything lives under the git-ignored `tools/prusaslicer/` (wrappers + `root-2x/` +
`cache-2x/`, 723 MB total); nothing is installed system-wide and no binary is committed.
**Version honesty:** Ubuntu noble ships **2.7.2**, so that is what every number below is
measured against — the harness now reads the version from the binary banner instead of
trusting `--prusa-version`, and labels the report `PrusaSlicer 2.7.2+UNKNOWN`. It is not
2.9.2 and not 3.0.

### How to re-run

```bash
python3 scripts/bench_vs_prusa.py --prusa-version 2.9 --runs 5   # 2.9 selects tools/prusaslicer/prusa-slicer
python3 scripts/bench_vs_prusa.py --prusa-version 2.9 --ours-binary /tmp/vectra-release-before --runs 5
```

(`--prusa-version 2.9` only picks which wrapper+profile pair to use; the label comes from
the binary.) The earlier aarch64-only failure mode is still reported clearly on hosts without
any wrapper: `error: PrusaSlicer wrapper not found ... exit=2`.

### Head-to-head, release profile, same host (`tests/fixtures/3d_benchy.stl`, 5 runs each)

| | vectra-cli **before** | vectra-cli **after** | PrusaSlicer 2.7.2 |
| --- | --- | --- | --- |
| Wall clock (median) | 1.860 s | **1.199 s** | 4.824 s |
| CPU total (median) | 1.859 s | **1.198 s** | 8.596 s |
| CPU % of wall | 100.0% | 99.9% | 177.8% (~1.8 of 2 cores) |
| Peak RSS (median) | 15.3 MB | **15.2 MB** | 133.4 MB |
| Layers | 211 | 211 | 211 (1.00×) |
| Filament (ours / Prusa) | — | 1.019× | — |

Ratios from the harness math, after the tuning: **4.02× faster wall clock**, **7.18× less CPU**,
**8.78× less peak memory**, identical layer count. Before the tuning the same measurement was
2.54× / 4.54× / 8.58× — i.e. the tuning moved the wall-clock ratio from 2.54× to 4.02×.

### dragon (318k triangles, 213 layers, 3 runs each)

| | vectra-cli after | PrusaSlicer 2.7.2 | Ratio |
| --- | --- | --- | --- |
| Wall clock | 3.562 s | 6.607 s | **1.86×** |
| CPU total | 3.561 s | 12.228 s | **3.43×** |
| Peak RSS | 21.4 MB | 174.4 MB | **8.15×** |
| Layers | 213 | 212 | 1.005× |

Filament differs by +15.5% on dragon (a multi-perimeter organic model where our wall count and
seam handling differ from Prusa's profile) — reported, not smoothed over.

Generated reports: `docs/audit/bench_2026-11-12/` (`prusa_benchy_before.md`,
`prusa_benchy_after.md`, `prusa_dragon_after.md`, plus the ours-only before/after A/B).

### Remaining benchmark gaps

- PrusaSlicer 3.0.0-alpha12 (flathub-beta) still needs a flatpak runtime; the x86_64 route is
  `flatpak --user install flathub-beta com.prusa3d.PrusaSlicer//beta` once a flatpak binary and
  Ubuntu package lists exist. Not attempted here to keep the reference unambiguous.
- PrusaSlicer rejects `calibration_cube.stl` (all-zero facet normals); use
  `tools/regen_ref_cube.sh`'s normal-recomputed copy, or benchmark cube against our own builds
  with `--ours-only` (done: 1.21× dev / release A/B in the table above).
