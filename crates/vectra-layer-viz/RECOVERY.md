# Recovery across Linux restarts — `layer-viz-headless` (CLAIM-307)

## Status

Partly landed. `src/recovery.rs` (mirrored from
`/home/fff/headless_gcode_renderer/src/recovery.rs`, plus a `fingerprint`
field) is present and fully unit-tested standalone
(`rustc --test src/recovery.rs`: 12/12 green — save/load roundtrip, corrupt +
non-UTF-8 quarantine, job mismatch, escaping, atomic write, size+magic
validation, lock exclusivity + stale takeover, fingerprint gating).

**Not yet wired into `src/main.rs`.** That file is under active foreign work
(`git stash list` → `foreign-agent-wip-2`, 2026-11-14: exit-code/camera-API
modernization of the same `main()`). Per the no-two-agents-same-file rule the
wiring waits. Trigger to finish: the stash is popped/landed or confirmed
abandoned. Do NOT pop someone else's stash — re-apply the recipe below
cleanly against whatever `main()` shape lands.

## What the module persists

`$LVH_STATE_DIR` (else `~/.local/state/layer-viz-headless`) holds
`<job>.state` + `<job>.lock`. The checkpoint records the full render intent:

- input paths + byte lengths + mtimes (edited inputs change the fingerprint),
- `layer_idx`, `t_frac` bits, `layout`, `bg` bits, `w`, `h`,
- a `lvh1` codec tag (bump when the renderer changes so old `done` states
  cannot validate a skip for new pixels),
- output path + `expected_bytes` + `rendering`/`done` stage.

Job names embed an 8-hex FNV-1a intent suffix, so different intents sharing a
state dir never validate each other's outputs.

## Wiring recipe (for after the foreign landing)

1. `mod recovery;` in `main.rs`.
2. Parse a valueless `--no-resume` flag (must not consume the next token).
3. After model loads, build the intent string, `job_name_for_intent`,
   `expected_bytes`; `create_dir_all` the state dir (degraded-no-persistence
   on failure, with a warning).
4. `JobLock::acquire` → exit 1 with the message on live-holder refusal.
5. `load_checkpoint`: `Done` + `cp.out == out` + fingerprint match +
   `output_valid` → log and exit 0 without touching the GPU; `Rendering`/
   missing → log and continue; `Corrupt`/`JobMismatch` → log quarantine note
   and continue. (The `cp.out == out` guard matters: two paths can sanitize
   to one job name; always validate the checkpoint's own output.)
6. `save_checkpoint(Rendering)` before GPU init. Adapter/device failure keeps
   exit 2 + ICD hint and leaves `rendering` for the next boot.
7. Replace `std::fs::write(&out, &ppm)` with `recovery::atomic_write`
   (temp + fsync + rename + dir fsync); on success save `Done`.
8. Same `--help` resume lines as `headless_gcode_renderer`.

## Why mirrored instead of shared

`headless_gcode_renderer` lives outside the workspace; a shared crate would
couple its release builds to workspace churn. The module is small (~600 lines
with tests), dependency-free (`std` only), and pinned by identical test
suites in both places — duplication is deliberate and documented here.
