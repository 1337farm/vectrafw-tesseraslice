#!/bin/sh
# Pin-still-true gate: the manifest can go stale exactly the way the docs did
# (CLAIM-965/967 — pins no current slice emits), and a gate that only compares
# documents to the manifest cannot notice. This re-derives every current and
# recorded pin from a real slice and compares.
#
# Cheap by construction: cube and overhang slice in seconds, dragon in a few,
# and benchy reuses target/benchy.vir when it is already there. Superseded rows
# are not verified — they are not reproducible by definition.
#
# usage: sh tools/verify_fixture_pins.sh [fixture…]
# exit 0 = every pin reproduced (or an explicit SKIP with no slicer on this
# host), 1 = a pin is stale.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
. tools/fixtures_lib.sh

fixtures_validate || { echo "[fixture-pins] FAIL: tools/fixtures.md5 is not valid" >&2; exit 1; }

have_slicer=0
if [ -x target/release/vectra-cli ]; then
  have_slicer=1
elif command -v cargo >/dev/null 2>&1 || [ -x tools/rust/cargo/bin/cargo ]; then
  have_slicer=1
fi

if [ "$#" -gt 0 ]; then
  WANT=" $* "
else
  WANT=" $(fixtures_rows | awk '$3 != "superseded" && $4 != "-" { print $1 }' | sort -u | tr '\n' ' ') "
fi

ROWS="$(mktemp)"
trap 'rm -f "$ROWS"' EXIT INT TERM
fixtures_rows | awk '$3 != "superseded" && $4 != "-"' > "$ROWS"

bad=0
checked=0
skipped=0
while read -r fixture want_md5 status stl; do
  [ -n "${fixture:-}" ] || continue
  case "$WANT" in
    *" $fixture "*) ;;
    *) continue ;;
  esac
  if [ "$have_slicer" != 1 ]; then
    echo "  SKIP $fixture — no slicer on this host (target/release/vectra-cli or cargo)"
    skipped=$((skipped + 1))
    continue
  fi
  out="target/$fixture.vir"
  if ! sh tools/slice_fixture.sh "$fixture" "$out" >/dev/null 2>&1; then
    echo "  FAIL $fixture — slicing $stl failed (tools/slice_fixture.sh)"
    bad=$((bad + 1))
    continue
  fi
  got_md5=$(md5sum "$out" | cut -d' ' -f1)
  checked=$((checked + 1))
  if [ "$got_md5" = "$want_md5" ]; then
    echo "  ok   $fixture ($status) $want_md5"
  else
    echo "  FAIL $fixture ($status) — manifest says $want_md5, the slicer emits $got_md5"
    echo "       intended change? sh tools/fixtures.sh pin $fixture"
    bad=$((bad + 1))
  fi
done < "$ROWS"

if [ "$bad" -gt 0 ]; then
  echo "[fixture-pins] FAIL: $bad pin(s) in tools/fixtures.md5 no longer match a slice" >&2
  exit 1
fi
if [ "$checked" -eq 0 ]; then
  echo "[fixture-pins] SKIP: $skipped pin(s) skipped, none verified — not a pass"
  exit 0
fi
if [ "$skipped" -gt 0 ]; then
  echo "[fixture-pins] OK: $checked pin(s) reproduced from a slice ($skipped skipped)"
else
  echo "[fixture-pins] OK: $checked pin(s) reproduced from a slice"
fi
