# Claim Protocol — Staking, Working, and Assaying Gold in the TesseraSlice Goldfield

> **The law of the goldfield:** no agent sinks a single shovel into the ground
> until their claim is staked in the registry **and** recorded at the
> recorder's office (pushed to GitHub). No agent walks away from a dig site
> until their findings are recorded the same way. There are no exceptions.

This document is the operational contract for the claims-based work queue.
The ledger (`docs/development/CLAIMS_LEDGER.md`) is the **Claim Registry**
at the recorder's office. Every task — coding, docs, tests, triage — is a
**claim** on a piece of the goldfield. The registry is append-only; the
recorder never rewrites history.

The automation that enforces this protocol end-to-end is **`tools/claim.sh`**
(shared ritual, ~2 commands instead of ~10 manual steps — spend tokens on
evidence, not ceremony).

---

## 1. The staking ritual (before ANY work begins)

Agents failing to stake first is the single largest source of claim jumping
(duplicated work, conflicting claim IDs bound to divergent data, redundant
notes on duplicate claim issues). The sequence below is **mandatory and
ordered** — each step must complete before the next:

1. **Prospect the latest survey.** Never trust a local copy of the registry.
   Fetch the newest upstream version first:
   `git fetch origin && git rebase origin/<branch>` (or let `claim.sh` do it).
2. **Verify the ground is unclaimed.** Grep the registry for your topic and
   your intended claim ID. If another prospector holds it, the ground is
   **contested** — do not work it.
3. **Stake the claim.** Append a `CLAIMED` entry at the end of the registry
   via `tools/claim.sh stake` — never by hand, never with a bare
   `claims_cli add` (which skips the sync, the JSONL mirror, and the push).
4. **Record it at the recorder's office.** Commit the registry change and
   **push it to GitHub immediately** — directly to `origin/main` (the default
   branch; pull requests are disabled for this repository, owner directive
   2026-11-14). A claim that exists only on your machine does not exist. If
   the push is rejected or a merge conflict arises, **resolve it
   iteratively** — fetch, rebase, re-append, retry — until the push lands
   clean.
5. **Yield to the fastest prospector.** If at any point during this routine a
   competing agent records the identical claim before your push concludes,
   you **yield**: step back immediately, abandon that patch of ground, and
   prospect for a different open item to stake instead. Re-staking with a new
   claim ID is the correct move — never fight for contested ground.
6. **Only now sink the first shovel.** Implementation starts after the
   staking push is verified clean.

One-shot automation of steps 1–6:

```bash
tools/claim.sh stake CLAIM-<next> "Short imperative title" \
  --files crates/tessera-slicer/src/bridging.rs
# exit 0  -> staked, pushed, yours to work
# exit 2  -> YIELDED (a competitor staked it first) — prospect again:
tools/claim.sh prospect
```

## 2. Recording findings (before a task counts as finished)

Logging fresh findings — assay reports, gate output, benchmark numbers,
triage notes — follows the **exact same ritual**:

1. Fetch the newest upstream registry (never append onto a stale copy).
2. Append the addendum beneath your claim (`tools/claims_cli verify` or
   `tools/claim.sh record`) — the registry is append-only, existing entries
   are never modified.
3. Commit and push, resolving conflicts or operational failures iteratively
   until the push is clean and verified.

**A task is not officially finished until this push succeeds.** An unpushed
finding is ore still sitting in the sluice — nobody downstream can see it,
and the next prospector will re-dig the same ground.

```bash
tools/claim.sh record CLAIM-308 --note "Fast gate green: 471/0; audit OW=ok; exit 0"
```

## 3. Why the ritual is strict — failure modes it prevents

| Sloppy practice | Hazard on the goldfield |
| --- | --- |
| Working before staking (or before the staking push lands) | **Claim jumping** — two agents dig the same ground; wasted tokens, conflicting diffs |
| Appending onto a stale local registry | **Conflicting claim IDs bound to divergent information** — the same ID describes two different realities |
| Skipping the verified push | Findings invisible upstream → duplicate claim issues populated with redundant notes and overlapping manual work |
| Editing existing entries instead of appending | Registry tampering — the audit trail (assay history) is destroyed |
| Fighting a contested claim instead of yielding | Escalating duplication; the loser's entry collides with the winner's |

## 4. Goldfield glossary — mapping mining terms to the work queue

| Mining term | Meaning on this goldfield | Maps to |
| --- | --- | --- |
| **The goldfield** | The repository | The project (Rust workspace, firmware, viewer) |
| **Claim Registry / recorder's office** | `docs/development/CLAIMS_LEDGER.md`, pushed to GitHub | The shared work queue / audit trail |
| **Prospecting** | Fetch the latest registry and scan for open ground | Triaging `docs/development/TODO.md` / `TODO_PHASE2.md` / `TODO_MASTER_750.md` backlog for unclaimed items |
| **Staking a claim** | Append a `CLAIMED` entry and push it **before** starting work | Starting any standard coding task: bugfix, feature, perf, test, docs |
| **Claim stakes** | The entry fields: Status / Date / Author / Files / Evidence / Depends | Task metadata (scope boundary of what you intend to dig) |
| **Claim jumping** | Working ground another agent has staked | Duplicate PRs, parallel duplicate implementations, redundant notes |
| **Yielding** | Competitor staked first → abandon, re-prospect, stake elsewhere | Losing a staking race → pick the next unclaimed backlog item |
| **Working the claim / sinking a shaft** | Implementing the change | Writing the code/tests/docs for the claimed task |
| **Pay dirt** | A working implementation | The change builds and behaves correctly locally |
| **Assay** | Testing the ore's true value at the gates | Fast gate (`cargo test` on touched crates), `tools/validate.sh` push gate, cube-fixture audits |
| **Assay report** | Appended addendum with gate output, pushed | Verification evidence: commands, counts, exit codes, `file:line` pins |
| **Assayed & stamped (`VERIFIED`)** | Addendum appended + pushed | Task officially done; backlog checkbox may be ticked |
| **Worked-out claim** | `VERIFIED` / `SUPERSEDED` entries | Completed backlog items — never re-opened, never edited |
| **Mother lode** | A major multi-crate feature vein | Epics/phases (e.g. Phase 1–7 in `TODO.md`, `TODO_PHASE2.md`) |
| **Lode claim** | Deep vein requiring tunnels | Cross-crate features spanning several modules |
| **Placer claim** | Surface gold, shallow digging | Small bugfixes, doc tweaks, one-test additions |
| **Tailings pile** | Leftovers from previous digs worth re-sifting | Tech-debt / cleanup / refactor backlog items |
| **Fool's gold (pyrite)** | "Done" without assay evidence | Claims of completion with no gate output — rejected on sight |
| **Abandoned claim** | Stale `CLAIMED` with no activity | Items surfaced by `claims_cli stale` / `claim.sh prospect` — re-stakeable if the prospector is gone |
| **Dead work / quiescence** | Ending a turn with nothing staked and nothing recorded | Forbidden — see Autopilot in `AGENTS.md` |

**Standard task → claim lifecycle:**

```
prospect (fetch + scan TODO backlog)
  -> stake (CLAIMED entry pushed)          # claim.sh stake
  -> work the claim (code + tests)
  -> assay (fast gate, validate.sh)
  -> record findings (addendum pushed)     # claim.sh record
  -> VERIFIED                              # worked-out claim
```

## 5. Automation reference — `tools/claim.sh`

| Command | Ritual automated | Exit codes |
| --- | --- | --- |
| `claim.sh stake <ID> "<TITLE>" [--files f1,f2] [--author A]` | fetch → unclaimed check → append (ledger + JSONL chain store) → commit → push loop with registry-conflict auto-resolution → yield on competitor | 0 ok, 2 yielded, 3 sync failure, 4 push pending |
| `claim.sh record <ID> --note "..."` (alias `assay`) | fetch → append addendum → commit → push loop | 0 ok, 1 write failure, 3 sync failure, 4 push pending |
| `claim.sh prospect` | next free claim ID + credential-less handshake (in `CLAIM_PUSH_MODE=none`: verified upstream ref, behind status, upstream next free, stake command) + tail of open ground (CLAIMED/BROKEN) | 0 |

Every stake/record also appends to the hash-chained JSONL mirror
`claims/claims.jsonl` (per-claim revision chains, verified on every write — see
docs/CLAIMS_CLI.md, “JSONL chain store”); both files are registry files, so a
rebase conflict in either is resolved upstream-wins + re-append.

The push loop (`CLAIM_SYNC_ATTEMPTS`, default 20) fetches, rebases, resolves
registry conflicts (ledger and JSONL store) by letting the upstream version
win, re-appends our entry on top, and retries until the push is clean.
Conflicts outside the registry abort with exit 3 for manual resolution — the
script never force-pushes and never rewrites others' work. When it reports `YIELD` (exit 2), run
`claim.sh prospect` and stake different ground.

**Credential-less hosts (cloud sandboxes, credential-less CI).** When Git
cannot obtain a username/token, `claim.sh` stops at the first authentication
failure instead of retrying 20 times. `CLAIM_PUSH_MODE=none` skips the push
altogether: the ledger + JSONL entry is appended and committed, and the command
exits **4** ("committed locally, push pending"). Exit 4 is **not** success —
sync the registry and push the branch with the host's authenticated transport
before treating the claim as recorded. Because such a host cannot fetch
through plain Git, sync first (for example with the platform's managed Git
transport) so the ID you stake is free upstream.

**Stale-registry guard.** A `CLAIM_PUSH_MODE=none` stake never trusts the local
registry blindly: when the unauthenticated fetch fails, `claim.sh` refuses to
append unless `CLAIM_UPSTREAM_REF=<ref>` names the upstream commit you checked
(`FETCH_HEAD` or the fetched SHA). It then verifies your claim ID is absent
from that commit's ledger — exiting 2 (YIELD) if a competitor got there first —
and warns when local HEAD does not contain that ref (local registry behind
upstream; merge before treating the stake as current).

**Reading `prospect` on a credential-less host.** With `CLAIM_PUSH_MODE=none`,
`prospect` prints the handshake so you know exactly what to pass:

```
next free claim ID: CLAIM-339
--- credential-less handshake (CLAIM_PUSH_MODE=none) ---
  upstream ref:   FETCH_HEAD (137787d) — next free there: CLAIM-334
  local registry: current (HEAD 2e997bf contains FETCH_HEAD)
  stake with:     CLAIM_UPSTREAM_REF=FETCH_HEAD bash tools/claim.sh stake <ID> "..."
```

- `upstream ref` is the ref the stake will be checked against (`origin/<branch>`
  when a plain fetch works, otherwise your `CLAIM_UPSTREAM_REF`), with the next
  free ID computed from *that* registry.
- `local registry: current` means HEAD contains the ref; `BEHIND upstream`
  means it does not — merge the ref before treating a stake as current.
- `UNRESOLVED` means the ref is not a commit in this checkout: re-sync with the
  managed transport and pass its SHA.
- No ref and no `origin/<branch>` prints `unverified` plus the sync command to
  run first.

The next free ID is allocated from `### CLAIM-<n>` entry headings only, so
evidence prose that cites other claims ("fixed in CLAIM-317") never inflates
it.

Self-test for all of the above: `bash tools/test_claim_sh.sh` (hermetic; the
authentication-failure case runs with `CLAIM_SH_TEST_NETWORK=1`). The suite is
part of the push gate — `tools/validate.sh` runs it before the viewer checks, so
a regression in the fallback, the stale-registry guard, the handshake or the ID
allocator fails the next push (it skips itself only where rustc is absent).

**Delivery branch:** run `claim.sh` from a `main` checkout — `git push -u
origin HEAD` then lands the stake/record directly on the upstream registry
(`origin/main`). Task branches (`vibe/...`) are for WIP and parallel staking
only; there are no PRs to open (disabled repo-wide), so the direct push to
`main` IS the merge.

`tools/claims_cli` is the low-level registry reader/writer underneath (ledger
path resolves via `$CLAIMS_LEDGER`, then repo-relative discovery, then the
legacy absolute path). Its compiled binary is host-local and gitignored —
`claim.sh` rebuilds it automatically (rustc, std-only) whenever it is missing
or not runnable on the current host. `claim.sh` wraps the CLI with the
mandatory sync ritual — prefer `claim.sh` so the ritual cannot be skipped.

## 6. Scope

This protocol covers process/tooling and docs. Per repo convention, Lean
proof obligations apply to slicer-math contracts (`lean/`), not to workflow
automation — no slicer behavior, numerics, or output bytes are touched here.
