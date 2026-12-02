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

if [ "$CLI_KIND" = release ]; then
  # Fresh by mtime means the binary postdates every source, which is the same
  # evidence the pin workflow has always trusted; record it as a fingerprint so
  # a later checkout's newer mtimes cannot be mistaken for staleness.
  fixtures_stamp_cli "$CLI"
  "$CLI" slice "$STL" "$OUT" "$INTENT"
else
  cargo run -q -p vectra-cli -- slice "$STL" "$OUT" "$INTENT"
fi

VIR_MD5=$(md5sum "$OUT" | cut -d' ' -f1)
# Provenance: which intent, fixture and slicer produced this .vir, so a pin that
# moves can be attributed without re-running the whole gate.
{
  echo "fixture=$FIXTURE"
  echo "vir_md5=$VIR_MD5"
  echo "stl=$STL"
  echo "stl_md5=$(md5sum < "$STL" | cut -d' ' -f1)"
  echo "intent=$INTENT"
  echo "cli=$CLI"
  echo "cli_kind=$CLI_KIND"
  echo "cli_sources=$(cat "$(fixtures_cli_stamp "$CLI")" 2>/dev/null || echo '-')"
  echo "sliced_at=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > "$OUT.provenance"
echo "$VIR_MD5"
