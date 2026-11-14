# Claims CLI

A std-only Rust CLI for querying and appending to the append-only `CLAIMS_LEDGER.md`.

**Policy:** Agents must not edit `docs/development/CLAIMS_LEDGER.md` directly. All appends must go through this CLI. The ledger is append-only; existing entries are never modified.

**Mandatory workflow:** staking a claim and recording findings are not just
appends — they require fetch-latest → append → commit → verified push, with
iterative conflict resolution and yielding to a competitor who staked first.
Use **`tools/claim.sh`** (see `docs/CLAIM_PROTOCOL.md`), which automates that
ritual on top of this CLI. Use this CLI directly only for read-only queries
(`list` / `show` / `stats` / `stale`).

## Build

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
  Append a new claim entry. This is the ONLY way to add a claim — agents must
  never edit the ledger by hand. `CLAIM-ID` must be `CLAIM-<n>`; pick the next
  unused number (see `list`). The append is validated and written atomically.

  ```bash
  ./claims_cli add CLAIM-999 'Short imperative title' \
    --status CLAIMED --date 2026-11-06 --author AUTO \
    --files 'crates/tessera-slicer/src/pipeline.rs,docs/README.md'
  ```

* `verify <CLAIM-ID> --date DATE [--note NOTE]`
  Append a dated verification addendum beneath a `CLAIMED` claim (flips it to
  `VERIFIED` in practice). Existing entries are never modified — the addendum
  is appended underneath.

  ```bash
  ./claims_cli verify CLAIM-999 --date 2026-11-06 --note 'Tests pass, gate green'
  ```

* `check`
  Validate ledger integrity: duplicate claim IDs and entries missing a
  `**Status**` line. Exits non-zero on failure. Run this after any append.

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

## Notes

* Zero third-party dependencies, std-only.
* Output is plain text for easy piping to grep/sort.
* For a full audit of stale claims, combine with `grep`:
  ```bash
  ./claims_cli list --status CLAIMED | sort
  ```
