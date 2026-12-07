# FULL PLAN — all outstanding work (CLAIM-922/923/924/925 closure)

Repo: `/private/var/code/code/vectrafw-tesseraslice`, branch `main`, synced with `origin/main`.
cargo at `/private/var/code/.cargo/bin` (export PATH first). Node 22 repo-local at `tools/node/bin`.
Standing orders: unattended, no questions; self-verify every task before ending a turn; one logical
change per commit; never `--release` for iteration; never `cargo clean`; push `origin/main` when the
fast gate is green (PRs disabled). Never hand-edit ledger files — `tools/claim.sh record` only.

## Baseline (verified 2026-11-26)
- HEAD `936c1c1` (CLAIM-925 addendum). Tree clean except `?? docs/development/RESUME_CLAIM-924.md`.
- CLAIM-925 pre-lock fix landed (`eaa2ff2`): touch pre-locks pivot with one exact center ray.
- Still open: CLAIM-924 full second pass (staked `fa1886d`, first pass void); VERIFIED addenda
  owed for CLAIM-922, CLAIM-923, CLAIM-925 (pre-lock), CLAIM-924 (after fix).

## Checklist

- [x] STEP 0 — state verified: main clean, HEAD known, open items enumerated
- [ ] STEP 1 — CLAIM-924 reproduce: `dump_layer` benchy L0 (dev), Python gap analysis
      (hole bboxes, skin-coverage raster, gap coords). Numbers before code.
- [ ] STEP 2 — CLAIM-924 root-cause at generating pass (`solid_layers.rs`: `min_chord_mm`
      ~1255, hole-subtraction overshoot ~950, quantization; verify
      `combine_skin_and_sparse_infill` ~829)
- [ ] STEP 3 — CLAIM-924 fix + regression test in ONE commit (synthetic: two close holes
      in solid plate, L0 bottom-zone continuous solid) + cube-fixture audit, no new
      violations; focused `cargo test -p tessera-slicer`, fast gate touched crates, push
- [ ] STEP 4 — VERIFIED addenda via `tools/claim.sh record` (fetch-append-push until clean):
      CLAIM-922, CLAIM-923, CLAIM-925 (pre-lock), CLAIM-924 (post-fix). Document passed
      gates + host-blocked smoke explicitly each time.
- [ ] STEP 5 — full validation: py_compile + all `viewer/tests/*.js` + `hil_refs_test` +
      fast gate on touched crates. Smoke expected HOST-BLOCKED (record, don't chase:
      `chrome-headless-shell` SIGTRAPs at launch on this host).
- [ ] STEP 6 — push `origin/main` until clean; final summary (files, test output, CLAIMs)

## Per-claim gate evidence to record
- CLAIM-922: TDZ-safe picks (`viewer/main.js` try/catch guards), viewer suite green
- CLAIM-923: foreground repaint (pageshow/visibilitychange/pageshow sync present),
      `foreground_repaint_test.js` + viewer suite green
- CLAIM-925: pre-lock (`eaa2ff2`) — `node --check` OK, viewer 10/10 PASS,
      `orbit_clamp_test` clause (e) exact-lock pin, HIL 16/16, py_compile OK
- CLAIM-924: focused slicer tests + fast gate + cube audit (to be measured in STEP 1-3)

## Known environment limits (do not re-chase)
- Headless-browser smoke HOST-BLOCKED on this machine (SIGILL/SIGTRAP at browser launch).
- Max 1 cargo build at a time (lock serializes). Benchy = nightly-only, backgrounded.
