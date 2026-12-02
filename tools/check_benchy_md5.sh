#!/bin/sh
# Doc gate for fixture md5 pins.
#
# A non-archived file may quote a superseded fixture .vir md5 only as history:
# it must carry a structured `md5-note: <fixture>` tag for that fixture. Prose
# alone is not enough — an incidental phrase cannot vouch for a quote, and the
# tag names which fixture it covers, so one note cannot silently cover the
# wrong pin (CLAIM-970; the drift itself was CLAIM-965/967/968).
#
# Everything comes from tools/fixtures.md5 through tools/fixtures_lib.sh:
#   current     every current pin must be quoted by docs/README.md
#   superseded  quoting it needs the tag for its fixture
#   recorded    ignored here
#
# Scanned: tracked *.md *.rs *.py *.js *.json *.html — code comments quote these
# hashes too (bridging.rs did). Skipped: the manifest, tools/ (the suite pins its
# own tooling), the authority itself, and the explicit archive allowlist below.
#
# usage: sh tools/check_benchy_md5.sh [ROOT]     (ROOT defaults to this repo)
set -u
REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="${1:-$REPO}"
FIXTURES_MANIFEST="$REPO/tools/fixtures.md5"
export FIXTURES_MANIFEST
. "$REPO/tools/fixtures_lib.sh"
AUTHORITY='docs/README.md'
# Exact paths, not globs: a doc called WORK_LOG_RETRO.md must not slip through.
ARCHIVES="WORK_LOG.md docs/development/WORK_LOG.md docs/development/CLAIMS_LEDGER.md docs/development/CLAIMS_LEDGER_ARCHIVE.md"

if ! fixtures_validate; then
  echo "FAIL: tools/fixtures.md5 is not valid — see docs/README.md 'Benchy slice identity'" >&2
  exit 1
fi

is_archive() {
  for a in $ARCHIVES; do
    [ "$1" = "$a" ] && return 0
  done
  return 1
}

cd "$ROOT" || exit 2
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  LIST=$(git ls-files '*.md' '*.rs' '*.py' '*.js' '*.json' '*.html')
else
  LIST=$(find . \( -name '*.md' -o -name '*.rs' -o -name '*.py' -o -name '*.js' -o -name '*.json' -o -name '*.html' \) -not -path './.git/*' | sed 's|^\./||')
fi

bad=0
for f in $LIST; do
  [ -f "$f" ] || continue
  is_archive "$f" && continue
  [ "$f" = "$AUTHORITY" ] && continue
  case "$f" in tools/*) continue ;; esac
  for pair in $(fixtures_superseded_rows | awk '{ print $1 ":" $2 }'); do
    fixture=${pair%%:*}
    md5=${pair#*:}
    prefix=$(printf '%s' "$md5" | cut -c1-8)
    grep -q "$prefix" "$f" || continue
    if grep -i 'md5-note' "$f" | grep -qiw "$fixture"; then
      continue
    fi
    bad=$((bad + 1))
    echo "FAIL $f: quotes $fixture's superseded md5 ($prefix…) without an 'md5-note: $fixture' tag" >&2
    grep -n "$prefix" "$f" | cut -c1-140 | sed 's/^/       /' >&2
    echo "       fix: add a line 'md5-note: $fixture' (markdown: <!-- md5-note: $fixture -->)" >&2
  done
done

# The authority states the chain without tags, but must keep quoting every
# current pin — otherwise every tag in the repo points at a table that no
# longer pins anything.
if [ -f "$AUTHORITY" ]; then
  for fixture in $(fixtures_current_names); do
    pin=$(fixtures_current "$fixture")
    if ! grep -q "$pin" "$AUTHORITY"; then
      echo "FAIL $AUTHORITY: no longer quotes the current $fixture md5 $pin" >&2
      bad=$((bad + 1))
    fi
  done
fi

if [ "$bad" -gt 0 ]; then
  echo "[fixture-md5] FAIL: $bad stale-pin problem(s) — see tools/fixtures.md5 and docs/README.md" >&2
  exit 1
fi
echo "[fixture-md5] OK: no superseded fixture md5 quoted without a tag; the authority pins every current fixture"
