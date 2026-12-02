# Claims CLI

A std-only Rust CLI for querying and appending to the append-only
`CLAIMS_LEDGER.md` and its JSONL mirror `claims/claims.jsonl`.

**Policy:** Agents must not edit `docs/development/CLAIMS_LEDGER.md` or
`claims/claims.jsonl` directly. All appends must go through this CLI (or
`tools/claim.sh`, which drives it). Both stores are append-only; existing
entries are never modified.

**Mandatory workflow:** staking a claim and recording findings are not just
appends — they require fetch-latest → append → commit → verified push, with
iterative conflict resolution and yielding to a competitor who staked first.
Use **`tools/claim.sh`** (see `docs/CLAIM_PROTOCOL.md`), which automates that
ritual on top of this CLI. Use this CLI directly only for read-only queries
(`list` / `show` / `stats` / `stale` / `jlist` / `jshow` / `jcheck` / `jnext`).

## Build

The compiled binary is **host-local and not tracked in git** — agents on
different architectures (x86_64, aarch64) would otherwise keep overwriting
each other's executable. `tools/claim.sh` rebuilds it automatically whenever
it is missing, older than the source, or not runnable on the current host;
rustc is the only requirement.

```bash
cd tools
rustc claims_cli.rs -o claims_cli --edition 2021
```

## Usage

```
claims <command> [options]
```

### Commands

* `list [--status STATUS] [--since YYYY-MM-DD]`
  List claims. Filters are optional.

  Examples:
  ```bash
  ./claims_cli list --status CLAIMED
  ./claims_cli list --since 2026-11-01
  ```

* `show <CLAIM-ID>`
  Print details for a single claim.

  ```bash
  ./claims_cli show CLAIM-022
  ```

* `add <CLAIM-ID> <TITLE> --status STATUS --date DATE [--author AUTHOR] [--files FILES]`
  Append a new claim entry to the Markdown ledger. For staking, prefer
  `tools/claim.sh stake` (it syncs, mirrors into the JSONL store, commits, and
  pushes). `CLAIM-ID` must be `CLAIM-<n>`; pick the next unused number via
  `jnext` or `claim.sh prospect` — allocating an ID from a stale local copy is
  how duplicate claim IDs happen.

  ```bash
  ./claims_cli add CLAIM-999 'Short imperative title' \
    --status CLAIMED --date 2026-11-06 --author AUTO \
    --files 'crates/tessera-slicer/src/pipeline.rs,docs/README.md'
  ```

* `verify <CLAIM-ID> --date DATE [--note NOTE] [--ref REF]`
  Append a dated verification addendum beneath a `CLAIMED` claim (flips it to
  `VERIFIED` in practice). Existing entries are never modified — the addendum
  is appended underneath. `--ref` adds a `**Verified-against**: <REF>` line
  naming the upstream commit the entry was checked against.

  ```bash
  ./claims_cli verify CLAIM-999 --date 2026-11-06 --note 'Tests pass, gate green'
  ```

* `correct <TARGET> --date DATE --resolves duplicate|date [--note NOTE]`
  Append a `#### CORRECTION:` block that resolves a defect in an older entry
  without rewriting it. `TARGET` is a claim ID (`CLAIM-293`) or a full heading
  subject (`CLAIM-317 VERIFIED addendum (2026-11-15)`); a target with no
  matching heading is refused (exit 1), so a typo cannot silently correct
  nothing. `--resolves duplicate` accepts a repeated ID, `--resolves date`
  accepts an entry whose date is carried in its heading. `check` credits
  exactly what a correction names; anything unnamed still fails.

  ```bash
  ./claims_cli correct CLAIM-293 --date 2026-12-02 --resolves duplicate \
    --note 'two different claims collided on this ID in a merge'
  ```

* `check [--strict]`
  Validate ledger integrity: duplicate claim IDs, entries missing a
  `**Status**` line, and the `*End of Claims Ledger` marker (missing is always
  fatal; drifted off EOF is a warning, fatal with `--strict`). A duplicate ID
  or a dateless entry that an appended `#### CORRECTION:` names is reported as
  resolved rather than failed. Exits non-zero on failure. Run this after any
  append.

  ```bash
  ./claims_cli check
  ```

* `stale <days>`
  List claims that are still `CLAIMED`. The `days` argument is parsed for future date comparison; current implementation lists all `CLAIMED` entries.

  ```bash
  ./claims_cli stale 7
  ```

* `stats`
  Summary counts per status.

  ```bash
  ./claims_cli stats
  ```

* `help`
  Show help.

## Ledger location

Resolved in order:

1. `$CLAIMS_LEDGER` environment variable, if set;
2. repo-relative discovery: nearest `docs/development/CLAIMS_LEDGER.md` walking up from the CWD;
3. legacy fallback: `/home/fff/vectrafw-tesseraslice/docs/development/CLAIMS_LEDGER.md`.

## Format expectations

Parser looks for:

```
### CLAIM-<ID>: <Title>
**Status**: <STATUS>
**Date**: <YYYY-MM-DD>
**Author**: <...>
**Files**: <...>
```

The ledger is append-only. Do not modify existing entries.

Both appending commands (`add`, `verify`) write immediately **before** the
`*End of Claims Ledger` marker and leave it as the last non-empty line; a
marker that has already drifted below later entries is moved back to EOF, so
earlier appends that landed underneath it are repaired rather than lost. A
ledger with no marker keeps the historical append-at-EOF shape.

A claim's status is the entry's `**Status**` line, upgraded to `VERIFIED` by a
later addendum — `### VERIFICATION: <ID> on <date>` from `verify`/`record`, the
older `#### VERIFICATION:` form, or a legacy `<ID> VERIFIED addendum` heading.
A `**Note**: PENDING — …` addendum (`record --pending`) does not count, so
waiting work stays `CLAIMED` and keeps showing up in `stale`. Only `CLAIMED` is
upgraded: a release (`SUPERSEDED`) is never overwritten by an older
verification.

Corrections are `#### CORRECTION:` headings: four hashes keep them out of the
entry parser and out of JSONL import, and their fields use names the parser
does not read (`**Corrects**`, `**Resolves**`, `**Corrected-on**`), so a
correction can never overwrite the date, status or files of the entry above it.

## JSONL chain store (`claims/claims.jsonl`)

A machine-readable mirror of the ledger: one JSON object per line, where each
line is the **full state snapshot** of one claim at one revision (not a delta).
Store location resolves in order: `$CLAIMS_JSONL`; nearest `claims/claims.jsonl`
walking up from the CWD (or beside a discovered ledger); relative fallback.

Line format:

```
{"seq":1,"id":"CLAIM-001","rev":1,"status":"VERIFIED","date":"2026-10-30",
 "author":"AUTO","title":"...","files":"...","evidence":"...",
 "depends":"","note":"","prev":"0000000000000000","hash":"13ecec46fb5860a4"}
```

* `seq` — globally monotonic, strictly +1; a gap means a line was deleted or
  reordered (tamper).
* `rev` — per-claim revision, strictly +1 from 1.
* `prev` — hash of the previous revision **of the same claim ID**
  (`0000000000000000` for rev 1). This is the chain: every update is verified
  against the previous state of that row itself.
* `hash` — FNV-1a 64-bit over the `\x1f`-joined canonical field string.
  Drift detection, not cryptography; git is the authority.

Commands (all failure paths exit 1): missing/typo'd store or ledger file, unknown
or malformed arguments, and not-found IDs are hard errors — a read command never
silently returns empty output. Piping into `head` is safe: a closed downstream
pipe exits 141 (128+SIGPIPE) with no panic noise.

* `jimport <ledger.md> [more.md ...]` — backfill from Markdown ledgers
  (two-pass: creates before updates, since files are not chronological).
* `jadd <ID> <TITLE> --status S --date D [--author A] [--files F] [--evidence E] [--depends D] [--note N]` — append a claim as rev 1; refuses duplicate IDs.
* `jupdate <ID> [--status S] [--note N] [--date D] [--author A]` — append a new
  revision chained to the row's previous hash; unspecified fields carry forward.
* `jshow <ID>` — all revisions of one claim. `jlist [--status=PREFIX]` — current
  state of every row. `jnext` — next seq + next free claim ID.
* `jcheck` — replay the whole chain: `seq` strictly +1, every `hash` recomputes,
  every `rev`/`prev` link matches. Prints `JSONL chain OK: N records, M claim rows`.

Every write (`jadd`/`jupdate`/`jimport`) runs full chain verification first and
refuses to touch a tampered store.

Minimal-change guarantees: one operation appends exactly one line; existing
lines are never modified, reordered, or truncated; updates chain via hashes, not
file positions (so later sharding is relocation-safe); the git diff per
operation is exactly +1 line. `tools/claim.sh` mirrors every stake/record into
both stores in a single commit, so the JSONL diff of a normal claim lifecycle
is +1 line at stake and +1 line at record.

## Ledger maintenance (`vectra-cli ledger`)

Host-only subcommands for auditing, organizing, and compacting the ledger
(CLAIM-917). Read-only analysis never writes claim history; compaction moves
whole sections **verbatim** (byte ranges, SHA-256 verified) and records a
hash-chained manifest; status updates delegate to this CLI so output bytes
stay identical to `tools/claim.sh record`.

```
vectra-cli ledger audit [--json] [--strict]
vectra-cli ledger clean [--apply-quarantine] [--json]
vectra-cli ledger organize [--check|--dry-run] [--json]
vectra-cli ledger compact [--apply] [--keep-days N] [--max-bytes N] [--json]
vectra-cli ledger status <CLAIM-ID> <STATUS> [--note T] [--date D] [--author A]
  [--jsonl-only|--markdown-only] [--if-status S] [--dry-run]
vectra-cli ledger restore --run-id <ID> [--apply]
vectra-cli ledger verify-manifest [--json]
vectra-cli ledger citations [--json]
```

* `audit` — sizes, section/status counts, Markdown-vs-JSONL drift, chain
  status, duplication metrics, compaction potential. `--strict` exits 2 on
  any anomaly.
* `clean` — reports malformed sections; only `--apply-quarantine` moves
  ID-less sections verbatim to `docs/development/CLAIMS_LEDGER_QUARANTINE-<run>.md`.
* `organize` — writes/checks the derived `docs/development/CLAIMS_INDEX.md`
  (active claims + archive runs); never edits claim history.
* `compact` — dry-run by default. `--apply` relocates terminal (VERIFIED /
  SUPERSEDED) sections, oldest first, never moving the highest claim ID
  (allocator invariant), verifies every moved range by SHA-256, writes a
  dated archive plus a manifest line at
  `docs/development/LEDGER_COMPACTIONS.jsonl`, backs up pre-images under
  `target/ledger-backups/<run>/`, and refreshes the index. Requires a clean
  tree for the ledger/JSONL; refuses on chain failure.
* `status` — local status update via `claims_cli jupdate` (+ `verify` for
  VERIFIED), in the same order as `claim.sh record`. It is local-only:
  use `tools/claim.sh record` for the fetch/commit/push ritual.
* `restore` — hash-checked reinsertion of a compaction run (from the
  byte-exact backup), appending a manifest revert record.
* `verify-manifest` — replays the manifest hash chain and checks every
  archived range. `citations` lists `CLAIMS_LEDGER.md:<line>` references.

Exit codes: 0 ok · 1 usage/unknown ID/dirty tree · 2 anomalies
(`audit --strict`, `organize --check`) · 3 lock timeout · 4 concurrent
modification · 5 chain/manifest failure · 6 I/O failure · 141 broken pipe.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Failure: missing/typo'd store or ledger file, malformed or unknown arguments, not-found ID, failed write, tampered chain |
| 101 | Unexpected panic (bug — report it) |
| 141 | Downstream pipe closed early (`... \| head`) — normal pipeline behavior, not an error |

## Notes

* Zero third-party dependencies, std-only.
* Output is plain text for easy piping to grep/sort; piping into `head` is safe.
* For a full audit of stale claims, combine with `grep`:
  ```bash
  ./claims_cli list --status CLAIMED | sort
  ```
