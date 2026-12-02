#!/bin/sh
# Shared reader for tools/fixtures.md5 — the single source of truth for fixture
# .vir pins. Sourced by tools/check_benchy_md5.sh (doc gate),
# tools/verify_fixture_pins.sh (pin-still-true gate), tools/fixtures.sh (CLI)
# and tools/test_claim_sh.sh, so the manifest is parsed one way only and
# "current" cannot mean different things in different gates.
#
# Format: <fixture> <md5> <status> [<stl path>|-] [<tier>] [<stl-md5>|-]
#   current     the pin: docs/README.md must quote it, a slice must reproduce it
#   superseded  an earlier pin: a doc quoting it needs `md5-note: <fixture>`
#   recorded    measured for reference: verified when an stl is listed, never
#               required in docs
#
# Set FIXTURES_MANIFEST to point somewhere else (the suite does this to test
# broken manifests without touching the real one).

FIXTURES_LIB_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
# Sourced from a shell without a script path ($0=sh), $FIXTURES_LIB_DIR dirname
# resolves to the caller's cwd; fall back to the worktree's tools/ in that case.
if [ ! -f "$FIXTURES_LIB_DIR/fixtures.md5" ]; then
  _wl=$(git rev-parse --show-toplevel 2>/dev/null)
  if [ -n "$_wl" ] && [ -f "$_wl/tools/fixtures.md5" ]; then
    FIXTURES_LIB_DIR="$_wl/tools"
  fi
fi
FIXTURES_MANIFEST="${FIXTURES_MANIFEST:-$FIXTURES_LIB_DIR/fixtures.md5}"

# The one slice intent: tools/slice_fixture.sh slices with it and tools/serve.py
# serves with it, so the pins and the app cannot disagree about the profile.
FIXTURES_SLICE_INTENT="${FIXTURES_SLICE_INTENT:-supportless, fast prototype, structural}"

# Rows without the comment lines, normalized to
# "<fixture> <md5> <status> <stl> <tier> <stl-md5>"
# (tier defaults to full, stl-md5 to "-").
fixtures_rows() {
  awk '!/^[[:space:]]*#/ && NF >= 3 { print $1, $2, $3, ($4 == "" ? "-" : $4), ($5 == "" ? "full" : $5), ($6 == "" ? "-" : $6) }' "$FIXTURES_MANIFEST" 2>/dev/null
}

fixtures_current() {
  awk -v f="$1" '!/^[[:space:]]*#/ && $1 == f && $3 == "current" { print $2; exit }' "$FIXTURES_MANIFEST" 2>/dev/null
}

fixtures_status() {
  awk -v f="$1" -v m="$2" '!/^[[:space:]]*#/ && $1 == f && $2 == m { print $3; exit }' "$FIXTURES_MANIFEST" 2>/dev/null
}

fixtures_fixture_of() {
  awk -v m="$1" '!/^[[:space:]]*#/ && $2 == m { print $1; exit }' "$FIXTURES_MANIFEST" 2>/dev/null
}

# The stl to slice for a fixture: its current row's, or any non-superseded row's
# (recorded rows are verified too, they just are not required in docs).
fixtures_stl_of() {
  _stl=$(awk -v f="$1" '!/^[[:space:]]*#/ && $1 == f && $3 == "current" && $4 != "" && $4 != "-" { print $4; exit }' "$FIXTURES_MANIFEST" 2>/dev/null)
  if [ -z "$_stl" ]; then
    _stl=$(awk -v f="$1" '!/^[[:space:]]*#/ && $1 == f && $3 != "superseded" && $4 != "" && $4 != "-" { print $4; exit }' "$FIXTURES_MANIFEST" 2>/dev/null)
  fi
  [ -n "$_stl" ] && echo "$_stl"
  return 0
}

# The fixture file's recorded md5, when the manifest carries one. A swapped model
# would otherwise only show up as "the slicer emits another .vir".
fixtures_stl_md5_of() {
  _m=$(awk -v f="$1" '!/^[[:space:]]*#/ && $1 == f && $3 == "current" && NF >= 6 && $6 != "-" { print $6; exit }' "$FIXTURES_MANIFEST" 2>/dev/null)
  if [ -z "$_m" ]; then
    _m=$(awk -v f="$1" '!/^[[:space:]]*#/ && $1 == f && $3 != "superseded" && NF >= 6 && $6 != "-" { print $6; exit }' "$FIXTURES_MANIFEST" 2>/dev/null)
  fi
  [ -n "$_m" ] && echo "$_m"
  return 0
}

# Every fixture that has a current pin, one per line.
fixtures_current_names() {
  awk '!/^[[:space:]]*#/ && $3 == "current" { print $1 }' "$FIXTURES_MANIFEST" 2>/dev/null
}

# Superseded rows as "<fixture> <md5>".
fixtures_superseded_rows() {
  awk '!/^[[:space:]]*#/ && $3 == "superseded" { print $1, $2 }' "$FIXTURES_MANIFEST" 2>/dev/null
}

# The files the doc gates read. One list, shared by the md5 doc gate and by
# `fixtures.sh audit`, so a doc cannot be scanned by one and missed by the other.
fixtures_scan_files() {
  # Relative to the current directory: the doc gate cds to the tree it scans
  # (a temp tree in the suite), audit runs at the repo root.
  if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    git ls-files '*.md' '*.rs' '*.py' '*.js' '*.json' '*.html'
  else
    (
      find . \( -name '*.md' -o -name '*.rs' -o -name '*.py' -o -name '*.js' \
        -o -name '*.json' -o -name '*.html' \) \
        -not -path './.git/*' -not -path './target/*' -not -path './node_modules/*' |
        sed 's|^\./||'
    )
  fi
}

# Milliseconds since the epoch, or nothing when date cannot give sub-second time.
fixtures_now_ms() {
  _n=$(date +%s%N 2>/dev/null)
  case "$_n" in
    ''|*[!0-9]*) ;;
    *) echo $((_n / 1000000)) ;;
  esac
}

# Schema check: shape, vocabulary, uniqueness, one current per fixture, an
# existing stl for every row that names one, and an stl for every current pin
# (a current row without a model can never be verified by any tier).
_fixtures_tmp() {
  echo "${TMPDIR:-/tmp}/fixtures_lib.$$"
}

# Cheap stand-in for a build fingerprint: print the first slicer source newer
# than the given binary (empty when it is up to date). A binary older than its
# inputs can "verify" pins against code that is no longer in the tree.
fixtures_newer_source() {
  _cli="$1"
  [ -f "$_cli" ] || return 0
  _repo="$(fixtures_repo_dir)"
  _f=$(find "$_repo/crates" -newer "$_cli" \( -name '*.rs' -o -name 'Cargo.toml' \) -print -quit 2>/dev/null)
  if [ -z "$_f" ] && [ "$_repo/Cargo.toml" -nt "$_cli" ]; then
    _f="$_repo/Cargo.toml"
  fi
  if [ -z "$_f" ] && [ "$_repo/Cargo.lock" -nt "$_cli" ]; then
    _f="$_repo/Cargo.lock"
  fi
  if [ -n "$_f" ]; then
    echo "${_f#"$_repo"/}"
  fi
  return 0
}

# mtime alone cannot be trusted: a checkout or archive restore stamps every
# source with "now", which makes an up-to-date binary look stale. So record a
# content fingerprint of the slicer inputs beside the binary and compare that
# first; mtimes are only the fallback when no fingerprint was ever recorded.
# Bump when the digest formula changes: a stamp written by an older formula is
# then ignored (mtime fallback) instead of being read as "different sources".
FIXTURES_STAMP_VERSION=v1

fixtures_cli_stamp() {
  echo "$1.sources.md5"
}

# The manifest's directory is not always tools/ (the suite points
# FIXTURES_MANIFEST at a temp file) and $0 is not always a script path, so ask
# git for the worktree and fall back to the manifest location.
fixtures_repo_dir() {
  _r=""
  if _r=$(git rev-parse --show-toplevel 2>/dev/null) && [ -d "$_r/crates" ]; then
    echo "$_r"
    return 0
  fi
  _r="$(CDPATH= cd -- "$(dirname -- "${FIXTURES_MANIFEST:-$FIXTURES_LIB_DIR/fixtures.md5}")/.." && pwd)"
  if [ ! -d "$_r/crates" ]; then
    _r="$(CDPATH= cd -- "$FIXTURES_LIB_DIR/.." && pwd)"
  fi
  echo "$_r"
}

fixtures_source_digest() {
  _repo="$(fixtures_repo_dir)"
  (
    cd "$_repo" || exit 1
    {
      find crates -type f \( -name '*.rs' -o -name 'Cargo.toml' \) -print
      printf '%s\n' Cargo.toml Cargo.lock
      # Toolchain and cargo config change the binary without touching a crate.
      for _extra in .cargo/config.toml rust-toolchain.toml rust-toolchain; do
        [ -f "$_extra" ] && printf '%s\n' "$_extra"
      done
    } | LC_ALL=C sort | while IFS= read -r _f; do
      printf '%s  %s\n' "$(md5sum < "$_f" | cut -d' ' -f1)" "$_f"
    done
  ) | md5sum | cut -d' ' -f1
}

# Record the fingerprint of the tree a binary was just used/built from.
fixtures_stamp_cli() {
  [ -f "$1" ] || return 1
  printf '%s:%s\n' "$FIXTURES_STAMP_VERSION" "$(fixtures_source_digest)" > "$(fixtures_cli_stamp "$1")"
}

# missing | fresh | stale | stale-mtime
#   fresh        fingerprint matches (or, with no fingerprint, nothing is newer)
#   stale        a fingerprint exists and the tree has moved on from it
#   stale-mtime  no fingerprint and a source is newer — could be a checkout
fixtures_cli_freshness() {
  _cli="$1"
  [ -f "$_cli" ] || { echo missing; return 0; }
  _stamp="$(fixtures_cli_stamp "$_cli")"
  if [ -f "$_stamp" ]; then
    _s="$(cat "$_stamp")"
    case "$_s" in
      "$FIXTURES_STAMP_VERSION":*)
        if [ "${_s#*:}" = "$(fixtures_source_digest)" ]; then
          echo fresh
        else
          echo stale
        fi
        return 0
        ;;
    esac
    # A stamp from an older formula says nothing about this binary.
  fi
  if [ -n "$(fixtures_newer_source "$_cli")" ]; then
    echo stale-mtime
  else
    echo fresh
  fi
}

fixtures_validate() {
  _rc=0
  if [ ! -f "$FIXTURES_MANIFEST" ]; then
    echo "  manifest missing: $FIXTURES_MANIFEST"
    return 1
  fi
  if ! awk '
    !/^[[:space:]]*#/ && NF {
      if (NF < 3) { printf "  line %d: needs <fixture> <md5> <status> [<stl>]\n", NR; bad = 1 }
      if ($2 !~ /^[0-9a-f]{32}$/) { printf "  %s: md5 is not 32 lowercase hex chars: %s\n", $1, $2; bad = 1 }
      if ($3 != "current" && $3 != "superseded" && $3 != "recorded") {
        printf "  %s: unknown status %s (current|superseded|recorded)\n", $1, $3; bad = 1
      }
      if (NF >= 5 && $5 != "fast" && $5 != "full" && $5 != "-") {
        printf "  %s: unknown tier %s (fast|full)\n", $1, $5; bad = 1
      }
      if (NF >= 6 && $6 != "-" && $6 !~ /^[0-9a-f]{32}$/) {
        printf "  %s: stl md5 is not 32 lowercase hex chars: %s\n", $1, $6; bad = 1
      }
    }
    END { exit bad ? 1 : 0 }' "$FIXTURES_MANIFEST"; then
    _rc=1
  fi
  _dup=$(awk '!/^[[:space:]]*#/ && $3 == "current" { print $1 }' "$FIXTURES_MANIFEST" 2>/dev/null | sort | uniq -d)
  if [ -n "$_dup" ]; then
    echo "  more than one current row for: $(echo "$_dup" | tr '\n' ' ')"
    _rc=1
  fi
  _dup=$(awk '!/^[[:space:]]*#/ && NF >= 2 { print $1 " " $2 }' "$FIXTURES_MANIFEST" 2>/dev/null | sort | uniq -d)
  if [ -n "$_dup" ]; then
    echo "  duplicate fixture+md5 rows: $(echo "$_dup" | tr '\n' ' ')"
    _rc=1
  fi
  fixtures_current_names >/dev/null 2>&1 || true
  if [ -z "$(fixtures_current_names)" ]; then
    echo "  no current pin at all — every fixture gate would be vacuous"
    _rc=1
  fi
  # A current pin must name an stl: tiers verify by slicing, so a current row
  # without a model is verified by nobody.
  _nostl=$(awk '!/^[[:space:]]*#/ && $3 == "current" && ($4 == "" || $4 == "-") { print $1 }' "$FIXTURES_MANIFEST" 2>/dev/null)
  if [ -n "$_nostl" ]; then
    echo "  current row without an stl (cannot be verified by any tier): $(echo "$_nostl" | tr '\n' ' ')"
    _rc=1
  fi
  # A row that names an stl must name one that exists (relative to the repo).
  fixtures_rows | awk '$4 != "-" { print $1 " " $4 }' > "$(_fixtures_tmp)"
  while read -r _row _stl; do
    if [ ! -f "$FIXTURES_LIB_DIR/../$_stl" ]; then
      echo "  $_row: stl not found: $_stl"
      _rc=1
    fi
  done < "$(_fixtures_tmp)"
  rm -f "$(_fixtures_tmp)"
  return "$_rc"
}
