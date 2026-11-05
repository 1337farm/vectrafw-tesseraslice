# Claims CLI

A std-only Rust CLI for querying and appending to the append-only `CLAIMS_LEDGER.md`.

**Policy:** Agents must not edit `docs/development/CLAIMS_LEDGER.md` directly. All appends must go through this CLI. The ledger is append-only; existing entries are never modified.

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

Hard-coded to:

```
/home/fff/vectrafw-tesseraslice/docs/development/CLAIMS_LEDGER.md
```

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
