#!/bin/sh
# Pin-still-true gate: the manifest can go stale exactly the way the docs did
# (CLAIM-965/967 — pins no current slice emits), and a gate that only compares
# documents to the manifest cannot notice. This re-derives every current and
# recorded pin from a real slice and compares.
#
# Every row is re-sliced from its stl on every run — there is no cached .vir
# shortcut, not even for benchy: a .vir lying in target/ is one of the things
# this gate exists to disprove (it may have come from another binary, another
# intent, or an older tree), so trusting it would verify nothing. The cost is
# per fixture: cube and overhang take seconds, dragon a few, benchy the longest.
# Superseded rows are not verified — they are not reproducible by definition.
#
# usage: sh tools/verify_fixture_pins.sh [--tier fast|full|all] [--release-only] [fixture…]
#   --release-only   verify only against an already-built target/release/vectra-cli
#                    and SKIP otherwise: the fast gate must never start a cargo
#                    build, so on a host without the binary it says so and moves
#                    on. The full gate builds (or uses cargo) as before.
#   VECTRA_CLI_BIN    override the release binary path (default
#                    target/release/vectra-cli) — used by the suite to exercise
#                    the skip path without touching a real build.
#   --tier fast   only fast rows (cube, overhang): seconds, so the fast gate
#                 catches a stale cheap pin instead of waiting for a full run
#   --tier full   only full rows (benchy, dragon)
#   --tier all    every row (default, the full gate)
# exit 0 = every pin reproduced (or an explicit SKIP with no slicer on this
# host), 1 = a pin is stale.
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
. tools/fixtures_lib.sh

fixtures_validate || { echo "[fixture-pins] FAIL: tools/fixtures.md5 is not valid" >&2; exit 1; }

TIER=all
WANT=" "
RELEASE_ONLY=0
CLI_BIN="${VECTRA_CLI_BIN:-target/release/vectra-cli}"
expect_tier=0
for arg in "$@"; do
  if [ "$expect_tier" = 1 ]; then
    TIER=$arg
    expect_tier=0
    continue
  fi
  case "$arg" in
    --tier) expect_tier=1 ;;
    --tier=*) TIER=${arg#--tier=} ;;
    --release-only) RELEASE_ONLY=1 ;;
    -*) ;;
    *) WANT="$WANT$arg " ;;
  esac
done
case "$TIER" in
  fast|full|all) ;;
  *) echo "verify_fixture_pins: unknown tier '$TIER' (fast|full|all)" >&2; exit 2 ;;
esac

# Never build from the fast tier: cargo is only acceptable when this run is
# allowed to build (the full gate), otherwise a missing release binary is a SKIP.
have_slicer=0
skip_reason=""
case "$(fixtures_cli_freshness "$CLI_BIN")" in
  missing)
    if [ "$RELEASE_ONLY" = 0 ] && { command -v cargo >/dev/null 2>&1 || [ -x tools/rust/cargo/bin/cargo ]; }; then
      have_slicer=1
    fi
    ;;
  fresh)
    have_slicer=1
    ;;
  stale)
    # A recorded fingerprint that no longer matches: the binary is definitely
    # not built from this tree, whatever the mtimes say.
    if [ "$RELEASE_ONLY" = 1 ]; then
      skip_reason="$CLI_BIN was built from different sources than this tree (fingerprint mismatch); rebuild before trusting a pin"
    else
      have_slicer=1
    fi
    ;;
  stale-mtime)
    if [ "$RELEASE_ONLY" = 1 ]; then
      skip_reason="$CLI_BIN is older than $(fixtures_newer_source "$CLI_BIN") and carries no source fingerprint — this may be a false alarm after a checkout or archive restore; rebuild, or run sh tools/fixtures.sh stamp --force if you know the binary matches the tree"
    else
      have_slicer=1
    fi
    ;;
esac
if [ "$WANT" = " " ]; then
  WANT=" $(fixtures_rows | awk -v t="$TIER" '$3 != "superseded" && $4 != "-" && (t == "all" || $5 == t) { print $1 }' | sort -u | tr '\n' ' ') "
fi

ROWS="$(mktemp)"
trap 'rm -f "$ROWS"' EXIT INT TERM
fixtures_rows | awk -v t="$TIER" '$3 != "superseded" && $4 != "-" && (t == "all" || $5 == t)' > "$ROWS"
start_ms="$(fixtures_now_ms)"

bad=0
checked=0
skipped=0
while read -r fixture want_md5 status stl _tier want_stl_md5; do
  [ -n "${fixture:-}" ] || continue
  case "$WANT" in
    *" $fixture "*) ;;
    *) continue ;;
  esac
  if [ "$have_slicer" != 1 ]; then
    if [ -n "$skip_reason" ]; then
      echo "  SKIP $fixture — $skip_reason; the fast tier will not build (run the full gate, or cargo build --release -p vectra-cli)"
    elif [ "$RELEASE_ONLY" = 1 ]; then
      echo "  SKIP $fixture — no $CLI_BIN; the fast tier never builds (run the full gate, or sh tools/slice_fixture.sh once)"
    else
      echo "  SKIP $fixture — no slicer on this host ($CLI_BIN or cargo)"
    fi
    skipped=$((skipped + 1))
    continue
  fi
  # The model itself, when the manifest records it: a swapped or re-exported
  # fixture is then reported as "the fixture changed" instead of surfacing as a
  # mystery slicer difference.
  if [ "$want_stl_md5" != "-" ]; then
    got_stl_md5=$(md5sum < "$stl" | cut -d' ' -f1)
    if [ "$got_stl_md5" != "$want_stl_md5" ]; then
      echo "  FAIL $fixture ($status) — the fixture file changed: $stl is $got_stl_md5, the manifest records $want_stl_md5"
      echo "       deliberate swap? sh tools/fixtures.sh stl-pin $fixture, then sh tools/fixtures.sh pin $fixture"
      bad=$((bad + 1))
      continue
    fi
  fi
  # Always re-derive: an existing target/<fixture>.vir is overwritten, never
  # reused, so the compared hash is always something the slicer just emitted.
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
    echo "       sliced by $CLI_BIN with intent '$FIXTURES_SLICE_INTENT' ($(cat "$(fixtures_cli_stamp "$CLI_BIN")" 2>/dev/null || echo 'no source fingerprint'))"
    echo "       intended change? sh tools/fixtures.sh pin $fixture"
    bad=$((bad + 1))
  fi
done < "$ROWS"

end_ms="$(fixtures_now_ms)"
total=$(wc -l < "$ROWS" | tr -d ' ')
elapsed=""
if [ -n "$start_ms" ] && [ -n "$end_ms" ]; then
  elapsed=$((end_ms - start_ms))
fi

# One line that says how much a green actually verified: rows in this tier, rows
# verified, rows skipped, and the wall time it took.
summary() {
  _label=verified
  [ "$1" = OK ] || _label=checked
  printf '[fixture-pins] %s: %s %s of %s row(s), %s skipped' "$1" "$_label" "$checked" "$total" "$skipped"
  if [ -n "$elapsed" ]; then
    printf ', %s ms' "$elapsed"
  fi
  printf ' (tier %s)\n' "$TIER"
}

if [ "$bad" -gt 0 ]; then
  summary FAIL
  echo "[fixture-pins] FAIL: $bad pin(s) in tools/fixtures.md5 no longer match a slice" >&2
  exit 1
fi
# The fast tier is a promise about cost: if it grows past the budget, the tier
# assignment is wrong, not the clock.
if [ "$TIER" = fast ] && [ -n "$elapsed" ]; then
  budget="${FIXTURES_FAST_BUDGET_MS:-5000}"
  if [ "$elapsed" -gt "$budget" ]; then
    summary FAIL
    echo "[fixture-pins] FAIL: the fast tier took ${elapsed} ms (budget ${budget} ms) — a fast fixture has grown; move it to full in tools/fixtures.md5" >&2
    exit 1
  fi
fi
if [ "$checked" -eq 0 ]; then
  # A green gate has to mean "verified", so a run that verified nothing is red
  # unless the caller says out loud that this host cannot verify.
  if [ -n "$skip_reason" ]; then
    why="$skip_reason"
  elif [ "$RELEASE_ONLY" = 1 ]; then
    why="no $CLI_BIN"
  else
    why="$skipped pin(s) skipped"
  fi
  if [ "${FIXTURES_ALLOW_PIN_SKIP:-0}" = 1 ]; then
    summary SKIP
    echo "[fixture-pins] SKIP: $why — nothing was verified; allowed by FIXTURES_ALLOW_PIN_SKIP=1, so this is NOT a pass"
    exit 0
  fi
  summary FAIL
  echo "[fixture-pins] FAIL: nothing was verified ($why) — a green gate must mean verified" >&2
  echo "[fixture-pins]       build once (sh tools/fixtures.sh stamp --build), or set FIXTURES_ALLOW_PIN_SKIP=1 on a host that cannot slice" >&2
  exit 3
fi
summary OK
