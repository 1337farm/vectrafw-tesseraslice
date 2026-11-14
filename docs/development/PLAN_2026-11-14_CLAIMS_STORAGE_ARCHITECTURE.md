# PLAN 2026-11-14 — Claims Storage Architecture: Freshness, Integrity, and Rolling Archival

> Plan-first claim (CLAIM-311). Owner asked for a systematic audit of the
> claims tooling/workflow and a reasoned set of architectural options for
> (a) keeping the active claims document continuously fresh and
> discrepancy-free, (b) archiving historical claims at scale, and (c) the
> Markdown-vs-database trade-off. This document is the audit + options +
> recommendation; implementation follows the owner's direction pick.

## 1. Current-state audit (measured 2026-11-14, main @ 5e78cb4)

### 1.1 Inventory

| Component | Role | Properties |
| --- | --- | --- |
| `docs/development/CLAIMS_LEDGER.md` | active registry (CLAIM-276..311) | 1,071 lines / 139.5 KB / 33 entries, append-only |
| `docs/development/CLAIMS_LEDGER_ARCHIVE.md` | frozen snapshot (CLAIM-001..275) | 3,321 lines / 342.9 KB, verbatim cut from CLAIM-309 |
| `tools/claims_cli.rs` | std-only Rust parser/append CLI (`list/show/add/verify/check/stale/stats`) | zero deps, no git awareness, no freshness check |
| `tools/claim.sh` | staking ritual automation (`stake/record/prospect`) | bash; fetch → append → commit → push loop, ledger-conflict auto-resolution, competitor yield |
| `AGENTS.md` + `docs/CLAIM_PROTOCOL.md` | procedural contract | stake-before-work, record-before-done, direct push to `origin/main` (PRs disabled) |

### 1.2 Load profile (evidence: `**Date**:` census across both files)

- Sustained rate **~15–25 claims/day** (peak 109 on 2026-11-01), ~30–45 KB of
  ledger text/day.
- Total registry corpus 482 KB ≈ **~120k tokens** if an agent ingests it all —
  more than most models' practical working context. The pre-housekeeping
  ledger (4,345 lines) was already past the point where "tail the ledger"
  (AGENTS.md startup step 2) was safe: the tail is exactly where addenda
  supersede older entries, so tail-only reads risk acting on superseded state.
- At the observed rate the active file regrows to the pre-housekeeping size in
  **~10–15 days**. CLAIM-309's manual cut/paste archive is a reset, not a
  mechanism — the owner's assessment ("does not scale well over the long
  haul") is correct and this plan replaces it.

### 1.3 Observed failure points (all reproduced this session, with fixes)

1. **Hard-coded absolute ledger path** in `claims_cli.rs` — tool silently
   bound to one host layout (fixed CLAIM-308: env → repo-relative → legacy).
2. **False-yield race** in `claim.sh` — competitor check grepped the *local
   working tree* (which always contains our own just-staked entry), so any
   push rejection falsely yielded and silently rolled back the stake (fixed
   by independent reviewer, commit `c0bb69cf`: check reads
   `git show origin/<branch>:LEDGER_REL`).
3. **Livelock + foreign-commit rewrite** — after a ledger-conflict rebase the
   upstream-wins resolution can empty our stake commit; the rebase drops it,
   HEAD becomes the competitor's commit, and `commit --amend` rewrote a
   *foreign* commit → permanent divergence, 20 futile attempts (fixed same
   commit: re-append as a NEW commit).
4. **Parser-format drift** — `**Status: X**` vs `**Status**: X`, addendum
   headings at `###` level mistaken for claims, two mid-file end markers
   (~30 `check` errors before CLAIM-309 normalization). The parser accepts
   the *first* status line of a block, so an addendum can shadow a claim's
   real status.
5. **Duplicate claim IDs** — CLAIM-020/124-126/161/190/243/259/271/276-281/293
   each label two distinct entries; root cause is parallel agents picking "next
   ID" from stale local copies (documented in CLAIM-287: "renumbered four
   times"). The append-time duplicate check only sees the *local* copy.
6. **No integrity/freshness verification** — `claims_cli add/verify` append
   blindly to whatever working-tree copy exists; nothing verifies the copy is
   upstream-current or uncorrupted. `check` is manual and advisory.
7. **Stale-status debt** — ~100 entries sat `CLAIMED` for days after landing
   (flagged in CLAIM-278); no liveness mechanism distinguishes "in progress"
   from "abandoned".

### 1.4 What already works and must be kept

- **Git as the serialization point.** `git push` is an atomic
  compare-and-swap: a rejected push is a detected race, and rebase+retry is a
  correct resolution path. Any new design should keep git as the only
  coordination substrate — it is the one thing all agents (ephemeral
  sandboxes, different hosts) already share.
- **Append-only discipline.** Immutable entries + superseding addenda give a
  tamper-evident audit trail. Rewriting entries (vs appending) destroyed
  traceability twice in early history (CLAIM-161 COLLISION NOTE).
- **Ritual automation.** `claim.sh` reduced the ~10-step manual protocol to 2
  commands and its two bugs were found by exactly the kind of harness the
  reviewer ran. Consolidation below removes the remaining bash fragility.

## 2. Requirements

- **R1 Freshness on every call**: any read/append/reserve verifies the local
  registry matches `origin/main` (fetch + compare) before acting; stale
  copies are refused or auto-synced.
- **R2 Integrity**: detect corruption/partial writes/drift — content hash
  recorded per append, verified per call.
- **R3 Race safety**: two agents staking simultaneously must both detect the
  collision; loser yields (existing semantics, kept).
- **R4 Scale**: archival must be automatic and rolling; the active surface an
  agent must read stays bounded (target: < 30 KB hot text + < 10 KB index).
- **R5 No fragmentation for active claims**: an agent can always answer "what
  is open, what is claimed, what is verified" from ONE small queryable
  surface; full prose is secondary.
- **R6 Human readability**: spot-checks and debugging remain possible with
  zero tooling (Markdown stays viewable/renderable/grabbable).
- **R7 Zero new dependencies**: std-only Rust (`rustc`, no crates) — repo
  constraint (AGENTS.md: no new JS/packages; tooling is std-only by
  convention). Git operations via `std::process::Command` are fine.
- **R8 Token economy**: machine reads (status checks, ID allocation, duplicate
  detection) must not require parsing prose.

## 3. Architectural options

### Option A — Hardened single Markdown ledger (status quo++)

Keep one append-only `CLAIMS_LEDGER.md`; add to the tooling: fetch+hash
verification on every call (R1/R2), a machine-preamble block (last-entry
sequence number + SHA-256 of everything before it — std-only Rust has no
SHA-256, but a simple FNV-1a 64-bit rolling hash suffices for drift
detection and is already used in this repo's verify-suite), automatic
size-triggered archival (when the file crosses N KB, oldest VERIFIED entries
roll into `CLAIMS_LEDGER_<year>-<month>.md` shards, scripted, not manual).

- **Pros:** smallest change; zero format migration; fully human-readable; git
  race semantics untouched.
- **Cons:** the active file still mixes machine data and prose; archival
  still *moves text between files* (scripted, but the moving-parts risk the
  owner flagged remains); agents answering "what's open repo-wide" must parse
  prose or read every shard; ID allocation still races without the push-loop
  (mitigated, not eliminated).

### Option B — Hybrid: JSONL canonical index + rolling full-text shards + generated Markdown view (RECOMMENDED)

Split the two jobs the ledger currently does badly:

- **`claims/index.jsonl`** — canonical machine store, one JSON object per
  line: `{seq, id, status, date, author, title, files[], evidence_ref,
  depends[], prev_hash}`. Append-only; `prev_hash` chains entries (tamper
  detection = R2 for free). ~150 bytes/claim → **313 claims ≈ 47 KB today,
  ~1.4 KB/day growth**; an agent gets the COMPLETE registry state (all 313
  claims, not a tail) for ~12k tokens — and `claims_cli` subcommands filter
  server-side so a status check costs < 100 tokens.
- **`claims/2026-11.jsonl` / `claims/2026-10.jsonl`** — rolling monthly
  shards holding the full prose (evidence, command output). Written once at
  append time (file chosen by date — no moving of old content, ever); closed
  shards are immutable. This replaces cut/paste archival with write-time
  routing: nothing ever migrates.
- **`docs/development/CLAIMS_LEDGER.md`** — becomes a *generated* human view
  of the hot window (current month + all non-VERIFIED claims), regenerated by
  the tool, never hand-edited, with a header pointing at the index. Humans
  keep their readable surface (R6); agents stop reading it (R8).
- **One consolidated std-only Rust tool** (`claims_cli` gains
  `stake`/`record`/`prospect`/`sync` subcommands, absorbing `claim.sh`'s
  logic via `std::process::Command` git calls): every invocation does
  fetch → verify chain hash vs `origin/main` → act → append → commit → push
  loop (R1 on every call, as the owner specified). Bash fragility (failure
  points 2–3) is engineered out.
- **ID allocation** becomes `next_seq` from the verified upstream index —
  duplicate IDs (failure point 5) become structurally impossible rather than
  checkable.

- **Pros:** bounded active surface; complete-state reads are cheap; archival
  is write-time routing (no migration, no race windows on old files); hash
  chain gives integrity; Markdown view retained for humans; std-only; git
  remains the sole substrate (JSONL is line-oriented → git merges of the
  index are per-line and rebase-friendly, unlike a binary DB).
- **Cons:** one-time migration (backfill index from 313 existing entries —
  scriptable, verified by `check`-equivalent); two artifacts instead of one
  (mitigated: the index is the only one agents must read); generated-MD
  discipline needs the tool to be the only writer.

### Option C — Embedded database (SQLite) canonical store

- **Pros:** true indexing, transactions, compaction, no parsing ambiguity.
- **Cons (decisive here):** a binary artifact in git cannot be merged by
  rebase — two agents appending concurrently produce an unresolvable
  conflict, *destroying the one race-detection mechanism we have*; violates
  the std-only/no-new-dependency constraint (SQLite C amalgamation vendored
  = ~9 MB, rusqlite = crates); kills zero-tooling human review (R6). The
  file-locking/parsing problems a DB solves are already solved by git CAS +
  JSONL for this topology. **Reject for a git-coordinated, multi-host agent
  fleet.** Revisit only if the project ever runs a persistent registry server.

### Option D — Registry service (HTTP API + DB backend)

- **Pros:** eliminates file races entirely; richest queries.
- **Cons:** a stateful service must be hosted, monitored, and backed up
  outside git; ephemeral agent sandboxes would depend on its uptime;
  AGENTS.md forbids externally hosted dependencies; failure modes shift from
  "stale file" to "unavailable oracle". **Reject for now** — same trigger as
  Option C.

## 4. Reassessment of prior plans in this domain

- **CLAIM-308 (protocol + claim.sh):** assumptions still valid (git CAS,
  append-only, ritual automation), but it treated "push loop" as sufficient
  freshness. R1 upgrades it: verification must happen on *every* tool call,
  not only around pushes. No contradiction — an extension.
- **CLAIM-309 (manual archive):** its assumption — that a one-time verbatim
  cut is adequate housekeeping — is invalidated by the growth math (§1.2:
  reset lasts ~2 weeks). Its *output* (frozen snapshot) becomes shard
  `2026-10.jsonl`-era material in Option B; nothing is lost.
- **CLAIM-310 (direct-push-to-main convention):** orthogonal and kept; the
  consolidated tool must target `origin/main` explicitly.

## 5. Phased roadmap (Option B)

1. **Phase 1 — hardening (option-agnostic, do first):** consolidate
   stake/record/prospect into `claims_cli` (Rust, git via
   `std::process::Command`); fetch+verify freshness and chain hash on every
   call; `check` becomes blocking for all appends; FNV-1a chain in the
   ledger preamble. Retire `claim.sh` to a thin wrapper.
2. **Phase 2 — index + shards:** backfill `claims/index.jsonl` from all 313
   existing entries (scripted, cross-validated against `claims_cli check`);
   start monthly prose shards; keep the Markdown ledger as the generated hot
   view; update AGENTS.md/CLAIM_PROTOCOL.md startup steps to "read the index,
   not the tail."
3. **Phase 3 — flip canonical:** Markdown becomes fully derived; the tool
   refuses manual edits; archival reduces to "close last month's shard," a
   no-op for readers.
4. **Phase 4 — optional liveness:** `heartbeat` timestamps on CLAIMED entries
   via addenda; `stale` flags entries with no activity in N days; the
   registry self-summarizes drift.

## 6. Decision ask

Owner picks: **A** (hardened Markdown, minimal), **B** (hybrid JSONL index +
shards + generated view — recommended), or defer Phase 1 (worthwhile under
any option). C/D are documented as rejected with triggers for reassessment.
