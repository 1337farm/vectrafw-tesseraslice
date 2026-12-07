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
   are never modified. `record` refuses to stamp `VERIFIED` without evidence:
   pass `--gate "<command>"` (run, must exit 0, its command line and exit code
   land in the addendum) or `--pending` (no gates yet — the claim stays
   `CLAIMED`).
3. Commit and push, resolving conflicts or operational failures iteratively
   until the push is clean and verified.

**A task is not officially finished until this push succeeds.** An unpushed
finding is ore still sitting in the sluice — nobody downstream can see it,
and the next prospector will re-dig the same ground.

```bash
tools/claim.sh record CLAIM-308 --note "Fast gate green; audit OW=ok" \
  --gate "cargo test -p tessera-slicer"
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
| `claim.sh stake <ID> "<TITLE>" [--files f1,f2] [--author A] [--json]` | fetch → registry verification → unclaimed check → append (ledger + JSONL chain store) → commit → push loop with registry-conflict auto-resolution → yield on competitor | 0 ok, 1 guard/integrity error, 2 yielded, 3 sync failure, 4 committed locally / push pending |
| `claim.sh record <ID> --note "..." (--gate "<cmd>" ... \| --pending) [--date YYYY-MM-DD] [--force] [--json]` (alias `assay`) | fetch → registry verification → fast repo gate → evidence capture → append addendum → commit → push loop | 0 ok, 1 evidenceless/integrity/gate refusal, 2 yielded, 3 sync failure, 4 committed locally / push pending |
| `claim.sh release <ID> --reason "..." [--date YYYY-MM-DD] [--json]` | fetch → registry verification → RELEASED addendum + SUPERSEDED status → commit → push loop | 0 ok, 1 guard/integrity error, 3 sync failure, 4 committed locally / push pending |
| `claim.sh prospect [--files a,b] [--json]` | next free claim ID + tail of open ground (CLAIMED/BROKEN) + stale-claim summary, and with `--files` the contested ground | 0 ok, 5 CONTESTED |

Exit codes: `exit 0` ok, `exit 1` usage/env/guard/gate/integrity error,
`exit 2` YIELDED (claim jumped — prospect again), `exit 3` unrecoverable sync
failure, `exit 4` committed locally / push pending (`CLAIM_PUSH_MODE=none`, or
the remote refused credentials), `exit 5` CONTESTED (`prospect --files`).

Every stake/record/release also appends to the hash-chained JSONL mirror
`claims/claims.jsonl` (per-claim revision chains, verified on every write — see
docs/CLAIMS_CLI.md, “JSONL chain store”); both files are registry files, so a
rebase conflict in either is resolved upstream-wins + re-append.

**Staleness guard (both modes).** The registry is *verified* when the fetch of
`origin/<branch>` succeeds, or when `CLAIM_UPSTREAM_REF` names the upstream
commit you fetched with your managed transport (the credential-less cloud
workflow passes `FETCH_HEAD`). A failed fetch in **either** mode — `git` or
`CLAIM_PUSH_MODE=none` — refuses the append with `exit 1`: findings never land
on an unverified ledger, and nothing is written. A successful unauthenticated
fetch in `CLAIM_PUSH_MODE=none` counts as verified too, and a stake
additionally YIELDs (`exit 2`) when the verified registry already holds the ID.

**Evidence is mandatory.** `record` refuses (`exit 1`) unless it is handed at
least one `--gate "<command>"` or `--pending`. Each `--gate` command is run,
must exit 0, and its command line, exit code and output tail are embedded in
the addendum; a red command records nothing. `--pending` is the explicit “no
gates yet” path: the addendum is prefixed `PENDING` and the claim stays
`CLAIMED`, never `VERIFIED`. This is the *no fool's gold* rule made mechanical.

**Addendum provenance and idempotence.** Every guarded addendum carries
`**Verified-against**: <ref> (<sha>)`, so the audit trail states which upstream
commit the guard accepted. A byte-identical repeat of the claim's last
addendum is refused (`exit 1`) unless `--force`, and recording against an
already-`VERIFIED` claim warns unless `--force`.

**Pre-append integrity and locking.** Before anything is written the JSONL
hash chain is verified (a corrupt chain is `exit 1`, nothing appended), an ID
that resolves to more than one entry heading is refused, and both stores are
snapshotted so a failed append restores them — a half-written registry cannot
ship. Appends take a per-clone lock (`<git-dir>/claims.lock`, via `flock`) so
parallel agents sharing one checkout cannot interleave registry writes;
`CLAIM_LOCK=off` disables it on hosts without `flock`.

**Fast gate before recording.** When the repo ships `tools/validate.sh`,
`record` runs `sh tools/validate.sh --fast` before committing; a red gate means
the findings are not recorded. `CLAIM_GATE=off` skips it deliberately.

**Hand-back, contest, JSON.** `release <ID> --reason "..."` appends a
`RELEASED` addendum and sets the claim `SUPERSEDED`, handing abandoned ground
back to the goldfield under the same guard, lock and exit rules. `prospect`
also prints a stale-claim summary (`claims_cli stale 3`), and with
`--files a,b` lists open `CLAIMED` claims whose `**Files**` intersect —
exiting **5 (CONTESTED)** when any do, the preflight against claim jumping.
`--json` on `stake`, `record`, `release` and `prospect` prints one
machine-readable object on stdout; human prose stays on stderr.

**Environment.** `CLAIM_SYNC_ATTEMPTS` (default 20) bounds the push/rebase
loop; `CLAIM_PUSH_MODE=git|none` picks the transport (`none` commits locally
and exits 4 for an authenticated transport to push — missing credentials in
`git` mode also exit 4 instead of retrying); `CLAIM_UPSTREAM_REF=<ref>` names
the upstream commit the guard accepts when the fetch failed; `CLAIM_GATE=off`
skips the fast repo gate; `CLAIM_LOCK=off` skips the per-clone lock.
Every network git op (fetch/push) runs under a portable shell watchdog
(`claim_net`: macOS has no GNU timeout): `CLAIM_NET_TIMEOUT=<secs>` bounds
it (default 120, 0 disables), a hung op aborts with 124 like GNU timeout,
and three consecutive push timeouts abort the push loop instead of burning
`CLAIM_SYNC_ATTEMPTS` slow retries. `GIT_TERMINAL_PROMPT=0` is exported
script-wide so a credential prompt can never hang a headless run.

The authoritative surface is `claim.sh help` plus this file
(`docs/CLAIM_PROTOCOL.md`); the drift check in `tools/test_claim_sh.sh` fails
when the two disagree about a command, an exit code or an environment variable.

The push loop (`CLAIM_SYNC_ATTEMPTS`, default 20) fetches, rebases, resolves
registry conflicts (ledger and JSONL store) by letting the upstream version
win, re-appends our entry on top, and retries until the push is clean.
Conflicts outside the registry abort with exit 3 for manual resolution — the
script never force-pushes and never rewrites others' work. When it reports `YIELD` (exit 2), run
`claim.sh prospect` and stake different ground.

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

Host-side maintenance lives in `vectra-cli ledger` (CLAIM-917 — audit, clean,
organize, compact, restore, verify-manifest plus a local `status` update;
see `docs/CLAIMS_CLI.md`, “Ledger maintenance”). `ledger status` delegates
the mutation to `claims_cli` (`jupdate`, then `verify`) in the same order as
`claim.sh record`, so valid-claim bytes are identical by construction — but it
is local-only and does **not** replace the fetch/commit/push ritual above.
Compaction never rewrites history: it relocates whole terminal sections
verbatim with a hash-chained manifest (`docs/development/LEDGER_COMPACTIONS.jsonl`),
and requires a quiet window (no in-flight ledger claims) because a rebase
conflict resolves upstream-wins.

## 6. Scope

This protocol covers process/tooling and docs. Per repo convention, Lean
proof obligations apply to slicer-math contracts (`lean/`), not to workflow
automation — no slicer behavior, numerics, or output bytes are touched here.
