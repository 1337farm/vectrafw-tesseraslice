# Allocation Inversion & Cross-Bucket Pool Stealing Playbook

This playbook documents how to detect, prove, and resolve **ops-down / bytes-up inversions** in `tessera-slicer` using `VECTRA_PERF_LOG`, `tools/diff_perf_log.py`, and AnTT invariants in `antt/src/SlicerVertexPools.antt`.

## Why Existing Tooling Missed Pass 114 → Pass 120

Between Pass 114 (`3d86ca7`) and Pass 120 (`9ea5d6a`) on `dragon_high_poly.stl`:
- `alloc_excl_ops`: `29,493 → 27,906` (**−1,587 ops, −5.38%**)
- `alloc_excl_bytes`: `82.62 → 83.62 MB` (**+1.01 MB, +1.22%**)

`audit_perf_algorithms.rs` and `perf_baseline.rs` currently guard wall-time regressions, complexity exponents, and output waste, but **do not compare `alloc_excl_ops`, `alloc_excl_bytes`, or `avg_bytes = bytes / ops` across two runs**. Because each wall/clip buffer miss costs **~14× more bytes** than a `640 B` skin/infill hit saves, just **+351** extra misses in `wall ring loop`, `bead clip + veto`, and `brick/fins/scarf` (**+1.93 MB**) erased **−1,914** ops (**−1.22 MB**) saved in `classified infill gen`.

## 1. Detection Workflow

1. Build with allocation profiling enabled:
   ```sh
   cargo build --release --features vectra-cli/perf-profile --bin vectra-cli
   ```
2. Capture two `VECTRA_PERF_LOG` JSONs on the same fixture:
   ```sh
   VECTRA_PERF_LOG=/tmp/before.json ./target/release/vectra-cli slice tests/fixtures/benchmark_models/dragon_high_poly.stl /tmp/before.vir
   VECTRA_PERF_LOG=/tmp/after.json  ./target/release/vectra-cli slice tests/fixtures/benchmark_models/dragon_high_poly.stl /tmp/after.vir
   ```
3. Run the automated diff and recommendation engine:
   ```sh
   python3 tools/diff_perf_log.py /tmp/before.json /tmp/after.json --strict
   ```
   Remember to inspect both `sum(stages[].alloc_excl_*)` and top-level `work_op.alloc_*` (since `layer_data[]` omits per-layer allocs, and `dealloc` is uncounted).

## 2. Root-Cause Classification & Recommendation Rules

| Rule ID | Trigger | Root Cause | Tooling Recommendation |
| :--- | :--- | :--- | :--- |
| `INVERSION_RUN` | `Δtotal_excl_ops < 0` and `Δtotal_excl_bytes > 0` | Run-level Pareto trade-off | Do not claim a win from ops alone; inspect top `Δalloc_excl_bytes` stages. |
| `INVERSION_STAGE` | `Δops <= 0` and `Δbytes >= 4,096` | Fewer calls, larger slabs (`realloc` doubling or oversized `with_capacity`) | Check capacity hints or pool-bucket promotion in that stage. |
| `AVG_JUMP` | `avg_after >= 1.25 × avg_before` and `Δbytes >= 8,192` | Buffer size class shifted up (e.g., `bridge spans`: `121 → 647 B`) | Audit push/pop bucket alignment or cold-miss `Vec::with_capacity`. |
| `BYTE_AMP` | `sum(Δbytes > 0) / abs(sum(Δbytes < 0)) > 1.0` | Heavy-stage misses outweighed light-stage savings (Pass 120: **1.70×**) | Check cross-bucket stealing (`pop_fit` scanning `start..16`, `pop()` scanning `(0..16).rev()`). |
| `COLD_SMALL` | `Δops > 50` and `avg_after < min_bucket_bytes` | Unpoolable small allocs (`cap < 16` dropped on `push`) | Route through reusable scratch `Vec` or poolable buffer size. |

## 3. Empirical Pareto Findings (Passes 114–123 on `dragon_high_poly.stl`)

| Pass | Change | `alloc_excl_ops` | `alloc_excl_bytes` | Verdict |
| :--- | :--- | ---: | ---: | :--- |
| Pass 114 (`3d86ca7`) | Isolated `wall_clip_scratch` | 29,493 | **82.62 MB** | Lower bytes, higher ops |
| Pass 120 (`9ea5d6a`) | Unified `BeadVertexPool` + pooled `Bridge::Line` | **27,906** | 83.62 MB | **Kept** (−1,587 ops) |
| Pass 119 | Bounded `pop_fit` (`start..=(start+2)`) | 29,231 | 84.14 MB | Reverted (starved skin/infill/clip) |
| Pass 122 | Hard two-tier pool split + `solid_layers::pop_any` | 29,565 | 84.07 MB | Reverted (starved `medial-axis walls` +457 ops, `classified` +209 ops) |
| Pass 123 | `solid_layers` `pop()` → `pop_any()` only | 28,608 | 83.83 MB | Reverted (masked runs grow past `cap=16`) |
| No-Retain Probe | `keep_layer_beads = false` (diagnostic only) | **15,279** | **51.74 MB** | **Proves 12,627 ops / 31.88 MB are the 16 retained sample layers** |

**Key takeaway:** Within the per-bead `Vec<BeadVertex>` + 16-retained-layer architecture, bucket-routing tweaks sit on a tight Pareto frontier (`~27.9K–29.5K` ops, `~82.6–84.1 MB`). Breaking both axes decisively requires either:
1. Dropping default retention of the 16 preview layers on pure `.vir` CLI slices (`15,279` ops, `51.74 MB` — measured today), or
2. Moving `ExtrusionBeadComponent.vertices` to a flat per-layer `Vec<BeadVertex>` slab arena + `start..end` ranges (`~500–1,500` ops, `~15–25 MB`).

## 4. AnTT Proof Checklist

Section 8 of `antt/src/SlicerVertexPools.antt` encodes the formal regression guards (zero `?` holes; typecheck locally when `antt` is installed):
- **`bounded_pop` / `bounded_pop_same_bucket` / `bounded_pop_plus_one`**: bounds upward bucket stealing to `pool_max_steal_span = 1`.
- **`small_tier_disjoint_from_wall` / `tier_isolated_pop_preserves_wall`**: proves small-tier pops never decrement wall-tier counts.
- **`poolable_cap` / `poolable_implies_non_tiny`**: separates `push` retention (`cap >= 16`) from `pop_fit` acceptance.
- **`bounded_amp_bytes_bound` / `pass120_steal_14x_bytes` / `pass120_steal_waste_bytes`**: proves byte amplification bound and witnesses the `14×` (`8,320 B`) steal cost.
- **`pool_byte_regression_witness`**: encodes why `ops_after < ops_before` alone does **not** imply `WorkOp::dominates`.

## 5. Verification Gate

Before committing any pool or allocation optimization:
1. `python3 tools/diff_perf_log.py /tmp/before.json /tmp/after.json --strict` (or explicitly justify any accepted Pareto trade-off in the commit message).
2. Verify bit-identical `.vir` output (`md5sum`) and exact byte size.
3. Run `cargo test -p tessera-slicer --lib -- --quiet` (0 warnings, 100% passing).
4. Run `antt` typecheck locally when adding/editing `.antt` proofs (note: `antt` binary is not installed in the sandbox VM).
