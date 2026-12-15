# Handoff: heat-lane tooling takeover (CLAIM-1144, 2026-12-12)
<!-- md5-note: cube -->

The heat lane went inactive with 6 uncommitted files. CLAIM-1144 adopted them
minus one bad hunk; everything below is on `origin/main` (stake `80c8071`,
land `5b0b489`, assay `01b5d7b`).

## Kept (as committed)

- `tools/install.sh` step 3b: python heat-smoke deps (pillow, playwright) +
  install-time `navigator.gpu` probe (READY vs HOST-BLOCKED verdict).
- `tools/smoke_heat_modes.py`: prefers full chromium (WebGPU-capable) over
  headless-shell; SwiftShader/lavapipe ICD wiring; honest HOST-BLOCKED
  record-and-pass when `navigator.gpu` is absent.
- `tools/slice_fixture.sh`: slices to a unique tmp file + atomic `mv`, so
  parallel shards never `md5sum` a half-written `.vir`.
- `tools/smoke_heat_native.py`, `tools/README.md` section, browser selection.

## Rejected: the cube re-pin to the empty-file md5

The lane's working tree re-pinned the cube fixture to `d41d8cd98` (the md5 of
an empty file). That pin is wrong: a fresh release slice reproduces
`a2aaffb9`, matching `target/cube.vir`. Cause of the bad row: the lane sliced
to a non-`.vir` tmp name while racing its own non-atomic write.

## Root cause (deeper than the race)

The slicer keys its writer on the `.vir` output extension and silently writes
nothing (exit 0) otherwise. Any `mktemp` template without a `.vir` suffix
produces an empty file with a success status. The committed template is:

```sh
mktemp --suffix=.vir "$OUT.tmp.XXXXXX"
```

If `fixtures.md5` ever shows the empty-md5 row again, check `slice_fixture.sh`
callers for a template regression before touching the pin — see the CLAIM-1144
assay addendum for the A/B proof.

## Gates at takeover

Fast pin tier green (cube + overhang); full `tools/validate.sh` ALL GREEN on
the landing push (pins 12/12, docs 7/17, catalog 12/12); `test_claim_sh.sh`
239/239 standalone (one timing-flake retry on the timeout-streak message).

## Open for the owner

- `CLAIM-1137` (heatmap-modes recolor) is still CLAIMED with no files and no
  evidence — it is open ground for whoever stakes it next.
- If you resume heat work, re-run `tools/verify_fixture_pins.sh --tier fast
  --release-only` first; any red there is the environment, not the pin.
