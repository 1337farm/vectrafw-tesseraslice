# /home/fff host workspace — layout, terminology, and repository boundaries

Written 2026-11-14. This document describes the **host workspace** `/home/fff`
so that no future agent or developer has to ask "what lives where, who owns
it, and which repo do I push to". All paths below were verified against the
filesystem on 2026-11-14.

## Host facts

- Host `dan-rpi`: Debian GNU/Linux 13 (trixie), **aarch64** (ARM64),
  Raspberry Pi-class (Pi 4), kernel `6.18.50+rpt-rpi-v8`.
- **No GPU software stack**: no Vulkan ICD, no libEGL/libGL. Every wgpu
  binary on this host takes the documented no-adapter path (exit 2 + hint),
  never a panic. That is an environment property, not a bug.
- Rust toolchain lives at `/home/dan/.cargo/bin` and is **not** on the
  default PATH: `export PATH=/home/dan/.cargo/bin:$PATH` first.
- `/tmp` is wiped on every reboot — anything under `/tmp/opencode` is gone.
  Durable artifacts belong in `/home/fff/.cache`. See
  `POST_REBOOT_RUNBOOK.md` (at `/home/fff`) for the full recovery procedure.

## Repository boundaries (read this before pushing anything)

`/home/fff` itself is **NOT a git repository**. Each subproject manages its
own git state; there is no umbrella repo and no umbrella remote.

| Directory | Git repo? | Remote | Branch | Notes |
|---|---|---|---|---|
| `/home/fff/vectrafw-tesseraslice` | yes (`.git`) | `github.com/1337farm/vectrafw-tesseraslice` (remote name `origin`) | delivery branch **`main`** (per root `AGENTS.md`; legacy `origin/master` removed 2026-11-15 after full content audit — all non-redundant logic ported, byte-identical items verified, backup tag `backup-pre-sync-origin-master-20261115`) | pre-push hook runs `tools/validate.sh` (py_compile + viewer tests + headless smoke) — pushes only when green |
| `/home/fff/prompt-expander` | yes (`.git`) | `github.com/1337farm/prompt-expander` (`origin`) | `main` | no hooks; gates are manual (see below) |
| `/home/fff/headless_gcode_renderer` | **no** — no `.git`, no remote | — | — | documentation lives only in its local `README.md`; nothing to push |
| `/home/fff` (root) | **no** | — | — | workspace overview lives in `/home/fff/README.md` (local file only) |
| `/home/fff/pw` | no | — | — | scratch: test charters + logs, not a project |

Rule: **stage and commit only files you intentionally changed**; other agents
work in the same repos concurrently (uncommitted modifications and stashes
that are not yours must be left untouched).

## Directory map of /home/fff

| Entry | Kind | Stack | Purpose |
|---|---|---|---|
| `headless_gcode_renderer/` | first-level effort | Rust (cargo, wgpu 30, png, bytemuck) | headless GPU→PPM (P6) render demo with checkpoint/resume; exit 0 ok / 1 usage-IO / 2 no-GPU. Not a git repo |
| `vectrafw-tesseraslice/` | first-level effort | Rust cargo workspace (18 members) + bare-metal firmware + vendored-JS viewer + Lean 4 specs | **this repo**: VectraFW firmware/control stack + TesseraSlice slicer pipeline |
| `prompt-expander/` | first-level effort | Node.js 22+ TypeScript (zero deps) + Python stdlib + vanilla JS | OpenCode `prompt`-hook plugin that rewrites prompts via an OpenAI-compatible LLM call, plus a ledger viewer |
| `pw/` | helper area | bash + Node/Playwright | agent test charters, probes, and historical run logs (logs are artifacts, not source of truth) |
| `pwprobe*.js` (root) | utility scripts | Node + Playwright | superseded crash-bisection probes (superseded by `pw/pwtest/`, `pw/disney-trip/`) |
| `favicon_generator.py`, `favicon_ico_generator.py` | utility scripts | Python | favicon/ico generation |
| `favicons/`, `users-list/`, `.ui-shots/` | asset exports | images/JSON | favicon exports for the viewers; UI screenshots; user list |
| `opencode.jsonc` | config | JSONC | OpenCode provider config: `nvidia-custom` → NVIDIA NIM endpoint `https://integrate.api.nvidia.com/v1`, model `mistralai/mistral-large-4-1t-a52b`, key from env `NVIDIA_API_KEY` (session cannot start without it) |
| `AGENTS.md` | agent rules | Markdown | mandatory output-format + tool-use rules for anything working under `/home/fff` |
| `README.md` | workspace overview | Markdown | this workspace's root overview (local only — root is not a repo) |
| `POST_REBOOT_RUNBOOK.md` | runbook | Markdown | post-reboot verification/recovery procedure for this host |
| `.opencode/` | OpenCode state | plugins/skills | plugins in use here: `bash-alias`, `prompt-expander` |
| `.cache/` | durable cache | — | survives reboot: worktrees (`wt-main`, `wt-opt`), cargo caches (`tgt-*`), logs |
| `.venv/`, `.llm-test/`, `.ori/` | scratch | Python venv / tests / originals backup | throwaway support state |

## Terminology — do not conflate these four names

| Term | What it is | Where |
|---|---|---|
| **VectraFW** | the printer **firmware / control-stack** family: bare-metal multi-core Rust stack for the Flashforge Adventurer 5M-class target — host SoC executive (Allwinner T113-S3), mainboard MCU (Nations N32G455), toolhead E-board, motion/safety/core/drivers | `vectrafw-tesseraslice/crates/vectra-*`, `vectrafw-tesseraslice/firmware/` |
| **TesseraSlice** | the **slicer** half of the same repo: out-of-core Z-slab streaming slicer, `.vir` export/estimators, native wgpu renderer, layer viewer, CLI, e2e tests | `vectrafw-tesseraslice/crates/tessera-*`, `crates/vectra-layer-viz`, `crates/vectra-cli`, `tests/` |
| **vectrafw-tesseraslice** (repo dir name) | the git repository containing **both** halves above (VectraFW + TesseraSlice). One repo, one workspace `Cargo.toml` | `/home/fff/vectrafw-tesseraslice` |
| **headless_gcode_renderer** | a **standalone** wgpu→PPM demo crate. It is NOT a member of the vectrafw-tesseraslice workspace, shares no code with it, and is NOT a git repo. Only the host and the exit-code convention (0 ok / 1 error / 2 no GPU) are shared | `/home/fff/headless_gcode_renderer` |
| **prompt-expander** | OpenCode agent tooling (prompt rewriting + ledger viewer) in its **own** repo. No relation to the 3D-printing code except co-location on this host | `/home/fff/prompt-expander` |

Relations between efforts: **co-location only**. There are no cross-crate
dependencies between the three efforts; each builds and tests independently.

## Entry points per effort

- `headless_gcode_renderer`: binary crate, entry `src/main.rs` (`mod recovery`
  for checkpoint/resume; CLI tests in `tests/cli.rs`). Default output
  `/tmp/opencode/headless_output.ppm` (1280x720 P6).
- `vectrafw-tesseraslice`: CLI `crates/vectra-cli` (binaries + audit examples
  such as `audit_print`, `benchmark_runner`), library crates under `crates/`,
  e2e suite in `tests/`, dev server `python3 tools/serve.py` (:8081, `/viewer/`
  + `/api/slice/*`), push gate `sh tools/validate.sh`, claims via
  `tools/claim.sh`.
- `prompt-expander`: plugin hook `plugins/prompt-expander/index.ts` (pure
  logic in `core.ts`), viewer server `python3 server/html-server.py`,
  skill `skills/prompt-expander/SKILL.md`.

## Configuration / environment variables

- Shell: `export PATH=/home/dan/.cargo/bin:$PATH` (cargo/rustc/clippy).
- OpenCode: `opencode.jsonc` (`NVIDIA_API_KEY` required).
- `headless_gcode_renderer`: `HEADLESS_FORCE_FALLBACK=1` (force lavapipe
  software rendering), `HGR_STATE_DIR` (checkpoint dir override; default
  `~/.local/state/headless_gcode_renderer`).
- `prompt-expander`: `OPENAI_API_KEY`, `PROMPT_EXPANDER_API_KEY`,
  `PROMPT_EXPANDER_BASE_URL`, `PROMPT_EXPANDER_MODEL`, `NVIDIA_API_KEY`,
  `LEDGER_FILE` (viewer ledger path).
- `vectrafw-tesseraslice`: `VECTRA_FULL_LAYER_BEADS=1` (unbounded layer-bead
  samples in reports); firmware crates build via
  `scripts/build-bare-metal.sh` (`RUSTC_BOOTSTRAP=1`).

## Failure modes and exit codes (host-wide conventions)

| Case | Behavior |
|---|---|
| wgpu binary, no GPU adapter (always the case on this host) | stderr hint with the agent playbook (install `mesa-vulkan-drivers` / set `VK_ICD_FILENAMES` / GPU host; checkpoint left at `rendering`, auto-resumes; see `crates/vectra-layer-viz/RECOVERY.md`) + **exit 2**, no panic, no output file |
| wgpu binary, usage/IO/map error | **exit 1** with stderr message |
| wgpu binary, success | **exit 0**, PPM written atomically |
| vts push gate `tools/validate.sh` red | push blocked by pre-push hook; fix or record why pre-existing |
| `/tmp/opencode` missing after reboot | expected; re-provision per `POST_REBOOT_RUNBOOK.md` |

## Maintenance — where future changes must be documented

1. Workspace-level changes (new/removed top-level dirs, host facts, this
   map): update `/home/fff/README.md` **and** this file
   (`vectrafw-tesseraslice/docs/WORKSPACE_LAYOUT.md`) plus the copy in
   `prompt-expander/docs/WORKSPACE-LAYOUT.md`; commit+push the two repo
   copies. The root file itself is local-only (root is not a repo).
2. `headless_gcode_renderer` behavior changes: update its local
   `README.md` (not a repo — no commit possible; say so in the work log).
3. `vectrafw-tesseraslice` behavior/claims: root `AGENTS.md` is
   authoritative for rules; work claims go through `tools/claim.sh` into
   `docs/development/CLAIMS_LEDGER.md` (append-only, never edit entries);
   docs-only changes must show **zero code diff** (`git diff --stat`).
4. `prompt-expander` behavior: `README.md`, `docs/`, `skills/.../SKILL.md`;
   both gates (`node --experimental-strip-types plugins/prompt-expander/test-expander.ts`,
   `bash viewer/run-tests.sh` → GATE PASS) must stay green.
5. Keep the **Terminology** table above in sync whenever a new top-level
   effort appears — that is the single source against name conflation.
