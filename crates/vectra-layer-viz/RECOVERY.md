# Recovery across Linux restarts — `layer-viz-headless` (CLAIM-307)

## Status

**Landed (CLAIM-313).** `src/recovery.rs` (mirrored from the archived
`headless_gcode_renderer` repository's `src/recovery.rs`, plus a `fingerprint`
field; preservation remote: `github.com/1337farm/headless_gcode_renderer`) is
wired into `src/main.rs` per the recipe below and unit-tested
standalone (`rustc --test src/recovery.rs`: 14/14 green — save/load
roundtrip, corrupt + non-UTF-8 quarantine, job mismatch incl. intent-name
fingerprint gating, escaping, atomic write, size+magic validation, lock
exclusivity + stale takeover, fingerprint gating). Live matrix on a no-GPU
host: `--help` → 0; no-adapter run → exit 2 + ICD hint with the checkpoint
left at `rendering`; re-run → resume note + exit 2; `--no-resume` → ignores
state; `done` checkpoint + valid PPM → exit 0 skipping the GPU; corrupt
state → quarantined aside (never deleted) + clean start. No panics on any
path (exit 0/1/2 only).

Job-name note: `parse_checkpoint` accepts both plain jobs
(`<base>.<w>x<h>`, used by headless_gcode_renderer) and intent jobs
(`<tag>-<base>.<fp8>`, used here via `job_name_for_intent`), but an intent
job validates only when its embedded fingerprint matches the checkpoint's
own `fp` — a checkpoint can never validate a skip for a different render
intent.

## Exit code 2 — what an agent should do

`layer-viz-headless` exits **2** only when wgpu finds no Vulkan or Metal adapter (hardware first, software fallback second). That
is an environment property, not a code defect — do not open a defect claim for
it and do not re-run in a loop hoping it heals. The stderr message carries the
same playbook:

1. Install a headless-capable Vulkan ICD — `apt install mesa-vulkan-drivers`
   (lavapipe software Vulkan) is enough; the binary already requests
   `force_fallback_adapter`, so no real GPU is needed.
2. Or point `VK_ICD_FILENAMES` at an ICD already on the host.
3. Or run on a GPU host. No action is lost either way: the checkpoint stays at
   stage `rendering` and the next successful run resumes automatically
   (`--no-resume` ignores it).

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

`headless_gcode_renderer` was always outside the workspace and is now a
remote-only archive; a shared crate would couple its release builds to
workspace churn. The module is small (~600 lines
with tests), dependency-free (`std` only), and pinned by identical test
suites in both places — duplication is deliberate and documented here.
