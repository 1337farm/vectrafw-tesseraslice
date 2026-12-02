#!/bin/sh
# Cheap doc gate: a non-archived doc may quote a pre-CLAIM-924 benchy md5 only
# as history. Without the provenance note the quote reads as a current pin that
# no current slice reproduces — exactly the drift CLAIM-965 removed from eight
# docs (see docs/README.md, "Benchy slice identity").
#
#   old pins   ea0a39af…  CLAIM-304 (2026-11-13) → CLAIM-924
#              24ca14d8…  before CLAIM-304
#   current    5b1323c73a7d5075a162acc46e737f7d   CLAIM-924 (0682718) — also
#              pinned by viewer/tests/runtime_nozzle_probe.js, which rejects a
#              .vir sliced any other way
#
# Exempt: archived history (the append-only ledger and its JSONL mirror, the
# archived ledger copy, both work logs) records what held on its date, and
# docs/README.md is the single authority stating the whole chain — it needs no
# note but must keep quoting the current hash.
#
# usage: sh tools/check_benchy_md5.sh [ROOT]     (ROOT defaults to this repo)
set -u
ROOT="${1:-$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)}"
OLD='ea0a39af\|24ca14d8'
NOTE='then-canonical slice'
CURRENT='5b1323c73a7d5075a162acc46e737f7d'
AUTHORITY='docs/README.md'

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
    if ! grep -q "$CURRENT" "$f"; then
      echo "FAIL $f: the authority no longer quotes the current benchy md5 $CURRENT" >&2
      bad=$((bad + 1))
    fi
    continue
  fi
  if ! grep -q "$OLD" "$f"; then
    continue
  fi
  if grep -q "$NOTE" "$f"; then
    continue
  fi
  bad=$((bad + 1))
  echo "FAIL $f: quotes a pre-CLAIM-924 benchy md5 as a pin, without the provenance note" >&2
  grep -n "$OLD" "$f" | cut -c1-140 | sed 's/^/       /' >&2
  echo "       fix: add one line saying the hash was the pin on that document's date and is not" >&2
  echo "       the current one (containing \"$NOTE\"), or quote $CURRENT" >&2
done

if [ "$bad" -gt 0 ]; then
  echo "[benchy-md5] FAIL: $bad doc(s) present a stale benchy md5 pin — see docs/README.md 'Benchy slice identity'" >&2
  exit 1
fi
echo "[benchy-md5] OK: no non-archived doc presents a stale benchy md5 pin"
