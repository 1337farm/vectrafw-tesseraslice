# CLAIM-301 — Verify-suite speed loop (full scraping: time → optimize → re-time)

## Goal (owner directive)

"run the full scraping, time it and in a parallel agent, identify faster flows, test
them, and run again until fastest. cycle this on loop."

The full scraping entry point is `tools/verify_suite.rs` (rustc-compiled standalone
aggregator, `tools/README.md` §0). This claim is iteration 1 of the loop.

## Baseline (measured 2026-11-13, branch `vibe/lean-bridge-round2-1d74d0`, master `b52c101`)

`./tools/verify_suite` default mode: **117.78s wall, 11/11 PASS** (cold-ish cargo cache):

| step | dur | note |
|---|---|---|
| print_guardian | 0.14s | rustc-compiled binary, `needs_compile` gate |
| viewer_unit_tests | 0.61s | 7 node suites, serial |
| hil_refs_test | 0.07s | node |
| 5× `cargo test --release --test <bin>` | 55.22s | 5.96–13.14s EACH — serial release linking |
| lean_contract_bridge | 9.01s | separate cargo invocation |
| lean spec (4c) | 2.25s | direct `lean TesseraSliceSpec.lean` |
| perf gate (4d) | 49.73s | `cargo run --features lean-profile` |

## Root-cause findings (measured, not guessed)

1. **Serial linking**: each of the 5 slicer test invocations pays its own
   compile+link of a release test binary (the test bodies run in milliseconds —
   direct binary exec measured 13ms). One batched
   `cargo test --release -p tessera-slicer -p vectra-cli --test a … --test f`
   invocation lets cargo link all 6 binaries in parallel (5 cores).
   Measured warm: 12.75s for all 6 (vs 64.2s serial in-suite).
2. **Feature-unification cache thrash (the big one)**: step 4d's
   `cargo run --features lean-profile` builds the whole vectra-cli graph with a
   different feature set in the SHARED `target/`, invalidating the plain-feature
   cache. Every subsequent plain `cargo test` then rebuilds everything again
   (~30–50s each way). Fix: build the lean-profile audit example into an isolated
   `CARGO_TARGET_DIR=target/perf` (inside the already-ignored `target/`), then exec
   `target/perf/release/examples/audit_lean_algorithms` directly.
   Measured: cold perf build 53.9s (one-time), warm rebuild 0.5s, audit exec 1.58s.
   The gate semantics are unchanged — the audit binary is byte-identical; stage
   baselines in `tests/perf_baselines/*.json` measure internal slicer stages, not
   cargo overhead.
3. **Overlap**: the perf build (separate target dir → separate cargo lock) can run
   concurrently with the main cargo batch; the non-cargo steps (viewer, HIL, lean
   spec) can also overlap the cargo work via threads.

## Planned changes (tools/verify_suite.rs only; no audited slicer code touched)

- Step 4 + 4b: batch all 5 slicer test bins + the bridge test into ONE cargo
  invocation. On failure, `handle_failure` still prints the last 25 lines (which
  name the failing binary). Bridge skip detection (no Lean toolchain) parses the
  same SKIP marker from the combined output.
- Step 4d: `CARGO_TARGET_DIR=target/perf cargo build --release -p vectra-cli
  --example audit_lean_algorithms --features lean-profile` (run on a worker thread
  started BEFORE the main cargo batch, so the two cargo graphs build in parallel),
  then exec the built binary directly with the same args.
- Steps 2/3/4c (viewer, HIL, lean spec): run on worker threads concurrently with
  the main cargo batch; join before summary. Failure handling unchanged
  (first failure wins, exit 1).
- Summary lines keep the same `[PASS] <label> (<s>s)` shape so agents' logs stay
  parseable; per-test granularity for the 5 slicer tests collapses into one line
  listing the bins.

## Expected result

Warm-cache wall ≈ 15–18s (from 117.78s). Cold-cache wall ≈ 60–70s (parallel
linking + overlapped perf build). The loop then re-times after each change.

## Non-goals / guards

- Do NOT touch anything the perf gate audits (slicer stage code paths).
- Do NOT change gate semantics: same commands' worth of checking, same pass/fail
  criteria, same log file.
- `--lib` / `--smoke` / `--slice` keep working.
