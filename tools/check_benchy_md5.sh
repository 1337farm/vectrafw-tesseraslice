#!/bin/sh
# Cheap doc gate: a non-archived doc may quote a superseded fixture md5 only as
# history. Without a provenance note the quote reads as a current pin that no
# current slice reproduces — exactly the drift CLAIM-965 removed from eight docs
# (see docs/README.md, "Benchy slice identity").
#
# Every hash comes from tools/fixtures.md5, the single source of truth shared
# with viewer/tests/runtime_nozzle_probe.js:
#   current      the pin — docs/README.md must quote it
#   superseded   quoting it needs the provenance note (any line containing
#                "then-canonical")
#   recorded     measured for reference, ignored here
# This script keeps no hash of its own, so a deliberate recapture updates one
# file instead of two-and-a-half.
#
# Exempt from the note: archived history (the append-only ledger and its JSONL
# mirror, the archived ledger copy, both work logs) records what held on its
# date. docs/README.md is also exempt as the authority that states the chain,
# but it must keep quoting every current pin.
#
# usage: sh tools/check_benchy_md5.sh [ROOT]     (ROOT defaults to this repo)
set -u
REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="${1:-$REPO}"
MANIFEST="$REPO/tools/fixtures.md5"
NOTE='then-canonical'
AUTHORITY='docs/README.md'

# Current pins, straight from the manifest.
pin() {
  [ -f "$MANIFEST" ] || return 0
  awk -v f="$1" '$1 == f && $3 == "current" { print $2; exit }' "$MANIFEST"
}
CURRENT=$(pin benchy)
CUBE_CURRENT=$(pin cube)
# Superseded prefixes, as one basic-regex alternation (ea0a39af\|24ca14d8\|…).
OLD=$(awk '$3 == "superseded" { print substr($2, 1, 8) }' "$MANIFEST" 2>/dev/null | tr '\n' '|' | sed 's/|$//; s/|/\\|/g')

if [ -z "$CURRENT" ] || [ -z "$OLD" ]; then
  echo "FAIL: cannot read the pins from $MANIFEST — it is the single source of truth for fixture md5s" >&2
  exit 1
fi

is_archive() {
  case "$1" in
    *CLAIMS_LEDGER*|*WORK_LOG*|*ARCHIVE*) return 0 ;;
  esac
  return 1
}

cd "$ROOT" || exit 2
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  LIST=$(git ls-files '*.md')
else
  LIST=$(find . -name '*.md' -not -path './.git/*' | sed 's|^\./||')
fi

bad=0
for f in $LIST; do
  [ -f "$f" ] || continue
  if is_archive "$f"; then
    continue
  fi
  if [ "$f" = "$AUTHORITY" ]; then
    for pair in "benchy:$CURRENT" "cube:$CUBE_CURRENT"; do
      if ! grep -q "${pair#*:}" "$f"; then
        echo "FAIL $f: the authority no longer quotes the current ${pair%%:*} md5 ${pair#*:}" >&2
        bad=$((bad + 1))
      fi
    done
    continue
  fi
  if ! grep -q "$OLD" "$f"; then
    continue
  fi
  if grep -q "$NOTE" "$f"; then
    continue
  fi
  bad=$((bad + 1))
  echo "FAIL $f: quotes a superseded fixture md5 as a pin, without the provenance note" >&2
  grep -n "$OLD" "$f" | cut -c1-140 | sed 's/^/       /' >&2
  echo "       fix: add one line saying the hash was the pin on that document's date and is not" >&2
  echo "       the current one (any line containing \"$NOTE\"), or quote the current md5 in" >&2
  echo "       docs/README.md (benchy $CURRENT, cube $CUBE_CURRENT)" >&2
done

if [ "$bad" -gt 0 ]; then
  echo "[benchy-md5] FAIL: $bad doc(s) present a stale fixture md5 pin — see tools/fixtures.md5 and docs/README.md" >&2
  exit 1
fi
echo "[benchy-md5] OK: no non-archived doc presents a stale fixture md5 pin"
