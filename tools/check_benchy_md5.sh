#!/bin/sh
# Cheap doc gate: a non-archived doc may quote a pre-CLAIM-924 benchy md5 only
# as history. Without the provenance note the quote reads as a current pin that
# no current slice reproduces — exactly the drift CLAIM-965 removed from eight
# docs (see docs/README.md, "Benchy slice identity").
#
#   benchy, old pins   24ca14d8…  before CLAIM-304
#                      ea0a39af…  CLAIM-304 (2026-11-13) → VPB1-only (b9580a9)
#                      0572c7dd…  b9580a9 (2026-11-22) → CLAIM-924
#                      20a9bb6f…  quoted for 2026-11-23 in a work log and a
#                                 cleanup plan, but reproducible from neither
#                                 the 11-22 nor the 11-23 tree under the
#                                 canonical intent — non-canonical or local
#   benchy, current    read from viewer/tests/runtime_nozzle_probe.js (VIR_MD5),
#                      never copied here: that probe also rejects a .vir sliced
#                      any other way, so it is the single source of truth
#   cube, old pin      8ae1d47b…  until between 2026-11-14 and 2026-11-19 (a
#                      fixture-specific output change, not CLAIM-924: benchy was
#                      still ea0a39af on 2026-11-19)
#   cube, current      a2aaffb9952087abe4d648a9cf0e99dd
#
# Exempt: archived history (the append-only ledger and its JSONL mirror, the
# archived ledger copy, both work logs) records what held on its date, and
# docs/README.md is the single authority stating the whole chain — it needs no
# note but must keep quoting the current hash.
#
# usage: sh tools/check_benchy_md5.sh [ROOT]     (ROOT defaults to this repo)
set -u
REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="${1:-$REPO}"
# The benchy pin has exactly one source of truth: the golden guard in the probe
# that consumes the .vir. Read it instead of keeping a second copy here, so a
# deliberate recapture (PROBE_RECAPTURE=1) cannot leave this gate pinning the
# hash the probe just stopped pinning.
PROBE="$REPO/viewer/tests/runtime_nozzle_probe.js"
OLD='ea0a39af\|24ca14d8\|0572c7dd\|20a9bb6f\|8ae1d47b'
NOTE='then-canonical'
CURRENT=''
if [ -f "$PROBE" ]; then
  CURRENT=$(sed -n "s/^const VIR_MD5 = '\([0-9a-f]\{32\}\)';.*/\1/p" "$PROBE" | head -1)
fi
CUBE_CURRENT='a2aaffb9952087abe4d648a9cf0e99dd'
AUTHORITY='docs/README.md'

is_archive() {
  case "$1" in
    *CLAIMS_LEDGER*|*WORK_LOG*|*ARCHIVE*) return 0 ;;
  esac
  return 1
}

if [ -z "$CURRENT" ]; then
  echo "FAIL: cannot read VIR_MD5 from $PROBE — the benchy pin must have one source of truth" >&2
  exit 1
fi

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
  echo "FAIL $f: quotes a superseded benchy/cube md5 as a pin, without the provenance note" >&2
  grep -n "$OLD" "$f" | cut -c1-140 | sed 's/^/       /' >&2
  echo "       fix: add one line saying the hash was the pin on that document's date and is not" >&2
  echo "       the current one (containing \"$NOTE\"), or quote $CURRENT" >&2
done

if [ "$bad" -gt 0 ]; then
  echo "[benchy-md5] FAIL: $bad doc(s) present a stale benchy md5 pin — see docs/README.md 'Benchy slice identity'" >&2
  exit 1
fi
echo "[benchy-md5] OK: no non-archived doc presents a stale benchy md5 pin"
