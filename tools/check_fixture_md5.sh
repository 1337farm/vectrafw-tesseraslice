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
# Scanned: the shared fixtures_scan_files list (tracked *.md *.rs *.py *.js
# *.json *.html) — code comments quote these hashes too (bridging.rs did).
# Skipped: the manifest, tools/ (the suite pins its own tooling), the authority
# itself, and the explicit archive allowlist below.
#
# Also enforced here, because both are the same class of drift:
#   * a 32-hex token in a file that quotes a real pin must BE a manifest row —
#     a one-character typo is neither current nor superseded, so nothing else
#     would catch it. Tokens are matched on word boundaries (a 40-char commit id
#     is not a truncated pin), and `md5-not-a-pin` in a file exempts the digests
#     it legitimately carries for other purposes.
#   * the tier table in the authority must equal `sh tools/fixtures.sh table`,
#     so the docs cannot disagree with the manifest they describe.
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
LIST=$(fixtures_scan_files)
KNOWN=$(fixtures_rows | awk '{ print $2 }')
SUPS=$(fixtures_superseded_rows | awk '{ print $1 ":" $2 }')
start_ms=$(fixtures_now_ms)
rows_total=$(fixtures_rows | wc -l | tr -d ' ')
current_n=$(fixtures_current_names | wc -l | tr -d ' ')
sup_n=$(fixtures_superseded_rows | wc -l | tr -d ' ')
recorded_n=$((rows_total - current_n - sup_n))
files_scanned=0
archived_files=0
KTMP=$(mktemp)
TTMP=$(mktemp)
trap 'rm -f "$KTMP" "$TTMP"' EXIT INT TERM
printf '%s\n' $KNOWN | LC_ALL=C sort -u > "$KTMP"

bad=0
for f in $LIST; do
  [ -f "$f" ] || continue
  files_scanned=$((files_scanned + 1))
  if is_archive "$f"; then
    archived_files=$((archived_files + 1))
    continue
  fi
  [ "$f" = "$AUTHORITY" ] && continue
  case "$f" in tools/*) continue ;; esac
  # One scan of the file's hex runs (>=8 chars, so a shortened `ea0a39af…`
  # quote is seen too); everything below reads that list instead of re-grepping
  # the file once per manifest row, because this gate runs on every commit.
  TOKS=$(grep -oE '\b[0-9a-f]{8,}\b' "$f" 2>/dev/null | LC_ALL=C sort -u)
  [ -n "$TOKS" ] || continue
  for pair in $SUPS; do
    fixture=${pair%%:*}
    md5=${pair#*:}
    prefix=$(printf '%s' "$md5" | cut -c1-8)
    printf '%s\n' "$TOKS" | grep -q "^$prefix" || continue
    if grep -i 'md5-note' "$f" | grep -qiw "$fixture"; then
      continue
    fi
    bad=$((bad + 1))
    echo "FAIL $f: quotes $fixture's superseded md5 ($prefix…) without an 'md5-note: $fixture' tag" >&2
    grep -n "$prefix" "$f" | cut -c1-140 | sed 's/^/       /' >&2
    echo "       fix: add a line 'md5-note: $fixture' (markdown: <!-- md5-note: $fixture -->)" >&2
  done
  # A 32-hex token in a file that also quotes a real pin is either that pin or a
  # typo of it; nothing else would notice the typo.
  if ! grep -qi 'md5-not-a-pin' "$f"; then
    printf '%s\n' "$TOKS" | awk 'length($0) == 32' | LC_ALL=C sort -u > "$TTMP"
    if [ -s "$TTMP" ] && [ -n "$(LC_ALL=C comm -12 "$TTMP" "$KTMP")" ]; then
      for _tok in $(LC_ALL=C comm -23 "$TTMP" "$KTMP"); do
        bad=$((bad + 1))
        echo "FAIL $f: 32-hex $_tok matches no row in tools/fixtures.md5" >&2
        echo "       typo in a quoted pin? otherwise declare the file's other digests with an 'md5-not-a-pin' note" >&2
      done
    fi
  fi
done

# The authority states the chain without tags, but must keep quoting every
# current pin — otherwise every tag in the repo points at a table that no
# longer pins anything.
if [ -f "$AUTHORITY" ]; then
  # The authority must be exact: every 32-hex token in it is a manifest row.
  grep -oE '\b[0-9a-f]{32}\b' "$AUTHORITY" | LC_ALL=C sort -u > "$TTMP"
  for _tok in $(LC_ALL=C comm -23 "$TTMP" "$KTMP"); do
    bad=$((bad + 1))
    echo "FAIL $AUTHORITY: 32-hex $_tok matches no row in tools/fixtures.md5 (typo?)" >&2
  done
  # Its tier table is generated, not written.
  if grep -q 'fixtures-table:start' "$AUTHORITY"; then
    _have=$(awk '/fixtures-table:start/{f=1;next}/fixtures-table:end/{f=0}f' "$AUTHORITY")
    _want=$(sh "$REPO/tools/fixtures.sh" table)
    if [ "$_have" != "$_want" ]; then
      bad=$((bad + 1))
      echo "FAIL $AUTHORITY: the tier table is stale — regenerate it with: sh tools/fixtures.sh table" >&2
    fi
  else
    bad=$((bad + 1))
    echo "FAIL $AUTHORITY: missing the <!-- fixtures-table:start --> block (generated by tools/fixtures.sh table)" >&2
  fi
  for fixture in $(fixtures_current_names); do
    pin=$(fixtures_current "$fixture")
    if ! grep -q "$pin" "$AUTHORITY"; then
      echo "FAIL $AUTHORITY: no longer quotes the current $fixture md5 $pin" >&2
      bad=$((bad + 1))
    fi
  done
fi

# One line that says how much a green actually checked: manifest rows verified vs
# deliberately not gated, files scanned, archived files excluded, and the time.
end_ms=$(fixtures_now_ms)
elapsed=""
if [ -n "$start_ms" ] && [ -n "$end_ms" ]; then
  elapsed=$((end_ms - start_ms))
fi
summary() {
  _label=verified
  [ "$1" = OK ] || _label=checked
  printf '[fixture-md5] %s: %s %s of %s row(s) (%s current quoted, %s superseded guarded), %s recorded not gated' \
    "$1" "$_label" "$((current_n + sup_n))" "$rows_total" "$current_n" "$sup_n" "$recorded_n"
  if [ -n "$elapsed" ]; then
    printf ', %s ms' "$elapsed"
  fi
  printf ', %s file(s) scanned, %s archived excluded\n' "$files_scanned" "$archived_files"
}

if [ "$bad" -gt 0 ]; then
  summary FAIL
  echo "[fixture-md5] FAIL: $bad stale-pin problem(s) — see tools/fixtures.md5 and docs/README.md" >&2
  exit 1
fi
summary OK
