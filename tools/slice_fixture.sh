#!/bin/sh
# Canonical slice of any manifest fixture, with the intent tools/serve.py uses.
# Prints the md5 of the .vir it produced; the pins themselves live in
# tools/fixtures.md5 (never here).
#
# usage: sh tools/slice_fixture.sh <fixture> [out]
#        out defaults to target/<fixture>.vir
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
if ! command -v cargo >/dev/null 2>&1 && [ -x tools/rust/cargo/bin/cargo ]; then
  export RUSTUP_HOME="${RUSTUP_HOME:-$PWD/tools/rust/rustup}"
  export CARGO_HOME="${CARGO_HOME:-$PWD/tools/rust/cargo}"
  export PATH="$PWD/tools/rust/cargo/bin:$PATH"
fi

INTENT="supportless, fast prototype, structural"
if [ -x target/release/vectra-cli ]; then
  target/release/vectra-cli slice "$STL" "$OUT" "$INTENT"
elif command -v cargo >/dev/null 2>&1; then
  cargo run -q -p vectra-cli -- slice "$STL" "$OUT" "$INTENT"
else
  echo "slice_fixture: no target/release/vectra-cli and no cargo — cannot slice" >&2
  exit 3
fi

md5sum "$OUT"
