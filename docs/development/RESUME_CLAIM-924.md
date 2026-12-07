# Resume: VectraFW/TesseraSlice — CLAIM-924 second pass (layer-0 text-gap fix)

Repo: `/private/var/code/code/vectrafw-tesseraslice`, branch `main`, synced with `origin/main`.
cargo lives at `/private/var/code/.cargo/bin` (export PATH first). Node 22 repo-local at `tools/node/bin`.
Never `--release` for iteration, never `cargo clean`, one commit per logical change, push to
`origin/main` when the fast gate is green (PRs are disabled). Full protocol in `AGENTS.md` at repo
root; claim tooling is `tools/claim.sh` (stake/record/prospect); ledger is append-only.

## Where things stand

- CLAIM-924 is STAKED and pushed (`fa1886d`): "fix(slicer): layer-0 solid infill gaps in
  text-emboss counter-holes (3/D/dot)". Files: `crates/tessera-slicer/src/solid_layers.rs`,
  `crates/tessera-slicer/tests/`.
- A background agent's first pass on CLAIM-924 produced **analysis only, no code, no measurements**
  — treat it as void. No agent commits exist; working tree was clean.
- Pushed this session: `9242fbb` turntable clamp, `0ba6e2e` look-point pivot, `c76ea70`
  model-always pivot, `93acc54` no-touch-reseat pivot, `c5936b3` FIFO stream pump (SSE events queue
  into `streamState.pending`, rAF pump drains in 6ms budget), `3b17971` idle-raycast pivot, `d5c3b3c`
  TDZ-safe picks (fixed a black-screen `typeof`-on-`let` TDZ throw — see `viewer/main.js:156-167`
  pattern, don't reintroduce), `5a8377d` Node 22 provisioning, `4cc86b9` CLAIM-923 black-canvas fix.
- Slicer lib gate: 445 passed. Viewer suite: 10/10 green. Headless-browser smoke is HOST-BLOCKED on
  this machine (every Playwright browser SIGILLs at launch — environmental, not fixable from the repo).
- Still owed: CLAIM-922/923 VERIFIED addenda (code landed, ledger entries still CLAIMED) — document
  passed gates + host-blocked smoke explicitly.

## The bug (CLAIM-924)

Layer 0 of `tests/fixtures/3d_benchy.stl` has embossed "3D." text forming counter-holes in the bottom
face. Solid-infill skin leaves gaps in the spans between "3"/"D" and "D"/"." where sparse infill
shows through a face that must be fully solid. Was flagged as slicer-side follow-up in CLAIM-923's
verification note.

## Ranked suspects in `crates/tessera-slicer/src/solid_layers.rs`

1. `min_chord_mm` (~line 1255): drops chords shorter than `width_mm * 1.5` when holes exist —
   inter-glyph spans may die here.
2. Hole-interval subtraction overshoot in `generate_classified_infill_multilayer_with_holes` (~line
   950; CLAIM-329 banding, CLAIM-340 hoisting).
3. Scanline quantization skipping narrow spans. Note `kind_at` (~line 408) comment: "filtering
   empties shifts k and hides air gaps".

Verify `combine_skin_and_sparse_infill` (~line 829) actually covers these gaps.

## Second-pass method

1. Reproduce with measurement: slice benchy dev-profile, `dump_layer`/`audit_layer` layer 0, report
   gap coordinates vs model XY. Numbers before code.
2. Root-cause at the generating pass. Fix + regression test in the same commit (synthetic case: two
   close holes in a solid plate, layer-0 bottom-zone must be continuous solid) + cube-fixture audit
   with no new violations.
3. Gates: focused `cargo test -p tessera-slicer`, fast gate on touched crates, record via
   `tools/claim.sh record CLAIM-924` (fetch-append-push until clean). Do not edit ledger files by hand.

## Standing user directives

Work unattended, no questions; self-verify every task (re-derive, re-run gates) before ending a turn;
never announce without the tool calls riding in the same message.
