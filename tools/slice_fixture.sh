#!/bin/sh
# Canonical slice of any manifest fixture, with the intent tools/serve.py uses.
# Prints the md5 of the .vir it produced; the pins themselves live in
# tools/fixtures.md5 (never here).
#
# usage: sh tools/slice_fixture.sh <fixture> [out]
#        out defaults to target/<fixture>.vir
#   VECTRA_CLI_BIN      slicer binary to trust (default target/release/vectra-cli)
#   FIXTURES_CARGO_SHIM cargo shim dir (default tools/rust/cargo/bin)
set -eu
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
. tools/fixtures_lib.sh

FIXTURE="${1:?usage: sh tools/slice_fixture.sh <fixture> [out]}"
OUT="${2:-target/$FIXTURE.vir}"
STL="$(fixtures_stl_of "$FIXTURE")"
if [ -z "$STL" ] || [ "$STL" = "-" ]; then
  echo "slice_fixture: no current row with an stl for '$FIXTURE' in tools/fixtures.md5" >&2
  exit 2
fi
[ -f "$STL" ] || { echo "slice_fixture: missing fixture file: $STL" >&2; exit 2; }
mkdir -p "$(dirname -- "$OUT")"

# Repo-local rustup shim: cargo is not on the default PATH on every host.
# FIXTURES_CARGO_SHIM points at the shim directory (default tools/rust/cargo/bin);
# an empty or missing directory means "this host has no shim", which is what the
# suite uses to reach the refuse-to-measure branch.
SHIM_DIR="${FIXTURES_CARGO_SHIM:-tools/rust/cargo/bin}"
case "$SHIM_DIR" in
  /*) ;;
  *) SHIM_DIR="$ROOT/$SHIM_DIR" ;;
esac
if ! command -v cargo >/dev/null 2>&1 && [ -x "$SHIM_DIR/cargo" ]; then
  export RUSTUP_HOME="${RUSTUP_HOME:-$PWD/tools/rust/rustup}"
  export CARGO_HOME="${CARGO_HOME:-$PWD/tools/rust/cargo}"
  export PATH="$SHIM_DIR:$PATH"
fi

INTENT="$FIXTURES_SLICE_INTENT"  # one intent for the pins and tools/serve.py
CLI="${VECTRA_CLI_BIN:-target/release/vectra-cli}"
CLI_KIND=""
case "$(fixtures_cli_freshness "$CLI")" in
  fresh) CLI_KIND=release ;;
  missing)
    if command -v cargo >/dev/null 2>&1; then
      CLI_KIND=cargo
    else
      echo "slice_fixture: no $CLI and no cargo — cannot slice" >&2
      exit 3
    fi
    ;;
  stale)
    if command -v cargo >/dev/null 2>&1; then
      echo "slice_fixture: $CLI was built from different sources than this tree (fingerprint mismatch) — rebuilding via cargo" >&2
      CLI_KIND=cargo
    else
      echo "slice_fixture: $CLI was built from different sources than this tree and there is no cargo — refusing to measure stale code" >&2
      exit 3
    fi
    ;;
  stale-mtime)
    if command -v cargo >/dev/null 2>&1; then
      echo "slice_fixture: $CLI is older than $(fixtures_newer_source "$CLI") — rebuilding via cargo" >&2
      CLI_KIND=cargo
    else
      echo "slice_fixture: $CLI is older than $(fixtures_newer_source "$CLI") and there is no cargo — refusing to measure stale code" >&2
      exit 3
    fi
    ;;
esac

# Slice to a unique temp file and rename atomically: parallel suite shards
# (and parallel suites) re-slice the same target/<fixture>.vir paths, and a
# reader md5sum-ing a half-written file measures garbage. mv(1) onto an
# existing path is atomic, so $OUT is always a complete slice.
# NOTE (CLAIM-1144): the temp name MUST end in ".vir". The slicer keys its
# writer on the output extension and silently writes nothing (rc 0) for any
# other suffix — verified 2026-12-12 — so ".slice.XXXXXX" pinned every
# fixture to the empty-file md5. --suffix keeps uniqueness + same-dir atomic
# rename while staying writable.
OUT_TMP="$(mktemp --suffix=.vir "$OUT.tmp.XXXXXX")" || exit 1
trap 'rm -f "$OUT_TMP"' EXIT
if [ "$CLI_KIND" = release ]; then
  # Fresh by mtime means the binary postdates every source, which is the same
  # evidence the pin workflow has always trusted; record it as a fingerprint so
  # a later checkout's newer mtimes cannot be mistaken for staleness.
  fixtures_stamp_cli "$CLI"
  "$CLI" slice "$STL" "$OUT_TMP" "$INTENT"
else
  cargo run -q -p vectra-cli -- slice "$STL" "$OUT_TMP" "$INTENT"
fi
mv -f "$OUT_TMP" "$OUT"
trap - EXIT

md5sum "$OUT"
