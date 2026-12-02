#!/bin/sh
# CLI over tools/fixtures.md5 — the single source of truth for fixture .vir pins.
#
#   sh tools/fixtures.sh check                 schema-validate the manifest
#   sh tools/fixtures.sh current <fixture>     print a fixture's current pin
#   sh tools/fixtures.sh superseded            list "<fixture> <md5>" old pins
#   sh tools/fixtures.sh recorded              list recorded-but-ungated rows
#   sh tools/fixtures.sh rows                  every row, normalized
#   sh tools/fixtures.sh audit                 age + remaining mentions per row
#   sh tools/fixtures.sh pin <fixture>         slice, then rewrite the manifest
#                                              (old current becomes superseded)
#   sh tools/fixtures.sh stl-pin <fixture>     re-record the fixture FILE's md5
#                                              after a deliberate model swap
#   sh tools/fixtures.sh table                 markdown table for docs/README.md
#   sh tools/fixtures.sh stamp [--build|--force]
#                                              record the source fingerprint of
#                                              the slicer binary (content, not
#                                              mtime: survives checkout/restore);
#                                              refuses a binary the tree has
#                                              moved past, --build rebuilds first,
#                                              --force declares it matches
set -u
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
. tools/fixtures_lib.sh

usage() {
  sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
}

case "${1:-}" in
  check)
    if fixtures_validate; then
      echo "[fixtures] OK: $(fixtures_rows | wc -l | tr -d ' ') rows, $(fixtures_current_names | tr '\n' ' ')"
    else
      echo "[fixtures] FAIL: tools/fixtures.md5 is not valid" >&2
      exit 1
    fi
    ;;
  current)
    [ -n "${2:-}" ] || { usage >&2; exit 2; }
    out=$(fixtures_current "$2")
    if [ -z "$out" ]; then
      echo "[fixtures] no current pin for '$2'" >&2
      exit 1
    fi
    echo "$out"
    ;;
  superseded) fixtures_superseded_rows ;;
  recorded) fixtures_rows | awk '$3 == "recorded" { print $1, $2 }' ;;
  rows) fixtures_rows ;;
  audit)
    # Age of each pin (first commit that introduced the hash) and how many
    # tracked files still mention it, so dead superseded rows can be pruned
    # deliberately instead of accumulating as archaeology.
    printf '%-9s %-9s %-34s %-11s %s\n' FIXTURE STATUS MD5 INTRODUCED MENTIONS
    fixtures_scan_files > "$(_fixtures_tmp)"
    fixtures_rows | while read -r fixture md5 status _stl; do
      when=$(git log -S"$md5" --format=%cs 2>/dev/null | tail -1)
      [ -n "${when:-}" ] || when=$(git log --diff-filter=A --format=%cs -- "$FIXTURES_MANIFEST" 2>/dev/null | tail -1)
      [ -n "${when:-}" ] || when='-'
      mentions=$(grep -l "$md5" $(cat "$(_fixtures_tmp)") 2>/dev/null | grep -v '^tools/fixtures.md5$' | wc -l | tr -d ' ')
      printf '%-9s %-9s %-34s %-11s %s\n' "$fixture" "$status" "$md5" "$when" "$mentions"
    done
    rm -f "$(_fixtures_tmp)"
    ;;
  pin)
    [ -n "${2:-}" ] || { usage >&2; exit 2; }
    fixture="$2"
    old=$(fixtures_current "$fixture")
    status=current
    if [ -z "$old" ]; then
      # A recorded row is a measurement, not a chain: re-measuring replaces it in
      # place instead of demoting a placeholder to superseded. This is how a
      # catalog model gets its first pin (CLAIM-981).
      old=$(awk -v f="$fixture" '!/^[[:space:]]*#/ && $1 == f && $3 == "recorded" { print $2; exit }' "$FIXTURES_MANIFEST" 2>/dev/null)
      status=recorded
      if [ -z "$old" ]; then
        echo "[fixtures] no current or recorded row for '$fixture' to replace — add one first" >&2
        exit 1
      fi
    fi
    stl=$(fixtures_stl_of "$fixture")
    if [ -z "$stl" ] || [ "$stl" = "-" ]; then
      echo "[fixtures] no stl for '$fixture' in tools/fixtures.md5 — add a current row first" >&2
      exit 1
    fi
    tier=$(awk -v f="$fixture" -v o="$old" '!/^[[:space:]]*#/ && $1 == f && $2 == o { print (NF >= 5 && $5 != "" ? $5 : "full"); exit }' "$FIXTURES_MANIFEST" 2>/dev/null)
    [ -n "$tier" ] || tier=full
    stlmd5=$(md5sum < "$stl" | cut -d' ' -f1)
    sh tools/slice_fixture.sh "$fixture" "target/$fixture.vir" >/dev/null || exit 1
    new=$(md5sum "target/$fixture.vir" | cut -d' ' -f1)
    if [ "$new" = "$old" ]; then
      echo "[fixtures] pin already current for $fixture: $new"
      exit 0
    fi
    tmp=$(mktemp)
    backup=$(mktemp)
    cp "$FIXTURES_MANIFEST" "$backup"
    awk -v f="$fixture" -v new="$new" -v stl="$stl" -v old="$old" -v tier="$tier" -v stlmd5="$stlmd5" -v st="$status" '
      BEGIN { done = 0 }
      /^[[:space:]]*#/ { print; next }
      $1 == f && $2 == old && $3 == st {
        if (st == "current") { print f, old, "superseded", "-", "-", "-" }
        print f, new, st, stl, tier, stlmd5
        done = 1
        next
      }
      { print }
      END { if (!done) exit 3 }
    ' "$FIXTURES_MANIFEST" > "$tmp" || { rm -f "$tmp"; echo "[fixtures] no current row for '$fixture' to replace" >&2; exit 1; }
    mv "$tmp" "$FIXTURES_MANIFEST"
    # The rewrite must still be a valid manifest: a pin command that silently
    # corrupts the source of truth is worse than one that refuses (CLAIM-970
    # shipped such a bug — it parsed slicer stdout and wrote "Slicing").
    if ! fixtures_validate; then
      mv "$backup" "$FIXTURES_MANIFEST"
      echo "[fixtures] rewrite was invalid — manifest restored, pin NOT applied" >&2
      exit 1
    fi
    rm -f "$backup"
    if [ "$status" = current ]; then
      echo "[fixtures] pinned $fixture: $old -> $new (old row demoted to superseded)"
    else
      echo "[fixtures] re-pinned $fixture (recorded, in place): $old -> $new"
    fi
    ;;
  stl-pin)
    [ -n "${2:-}" ] || { usage >&2; exit 2; }
    fixture="$2"
    stl=$(fixtures_stl_of "$fixture")
    if [ -z "$stl" ] || [ "$stl" = "-" ] || [ ! -f "$stl" ]; then
      echo "[fixtures] no usable stl for '$fixture' in tools/fixtures.md5" >&2
      exit 1
    fi
    md5=$(md5sum < "$stl" | cut -d' ' -f1)
    tmp=$(mktemp)
    backup=$(mktemp)
    cp "$FIXTURES_MANIFEST" "$backup"
    awk -v f="$fixture" -v m="$md5" -v stl="$stl" '
      /^[[:space:]]*#/ { print; next }
      $1 == f && $3 == "current" {
        tier = (NF >= 5 && $5 != "") ? $5 : "full"
        print f, $2, "current", stl, tier, m
        done = 1
        next
      }
      { print }
      END { if (!done) exit 3 }
    ' "$FIXTURES_MANIFEST" > "$tmp" || { rm -f "$tmp" "$backup"; echo "[fixtures] no current row for '$fixture'" >&2; exit 1; }
    mv "$tmp" "$FIXTURES_MANIFEST"
    if ! fixtures_validate; then
      mv "$backup" "$FIXTURES_MANIFEST"
      echo "[fixtures] rewrite was invalid — manifest restored, stl pin NOT applied" >&2
      exit 1
    fi
    rm -f "$backup"
    echo "[fixtures] stl-pinned $fixture: $stl -> $md5 (the .vir pin still needs pin <fixture> if the slice moved)"
    ;;
  table)
    # The tier table in docs/README.md is generated from here: the gate compares
    # the block against this output, so the docs cannot disagree with the pins.
    # Live rows only — the superseded history is the chain table above it.
    echo '| fixture | pin | status | tier |'
    echo '| --- | --- | --- | --- |'
    fixtures_rows | awk '$3 != "superseded" { printf "| %s | `%s` | %s | %s |\n", $1, $2, $3, $5 }'
    ;;
  stamp)
    # A stamp is a declaration that the binary was built from this tree, so it
    # must not be handed to a binary the tree has moved past: that is exactly how
    # an old slicer gets trusted again.
    cli="${VECTRA_CLI_BIN:-target/release/vectra-cli}"
    do_build=0
    force=0
    shift
    for arg in "$@"; do
      case "$arg" in
        --build) do_build=1 ;;
        --force) force=1 ;;
        *) echo "fixtures.sh stamp: unknown option: $arg" >&2; exit 2 ;;
      esac
    done
    if [ "$do_build" = 1 ]; then
      if ! command -v cargo >/dev/null 2>&1 && [ -x tools/rust/cargo/bin/cargo ]; then
        RUSTUP_HOME="${RUSTUP_HOME:-$PWD/tools/rust/rustup}" CARGO_HOME="${CARGO_HOME:-$PWD/tools/rust/cargo}" \
          PATH="$PWD/tools/rust/cargo/bin:$PATH" cargo build --release -p vectra-cli || exit 1
      elif command -v cargo >/dev/null 2>&1; then
        cargo build --release -p vectra-cli || exit 1
      else
        echo "[fixtures] --build needs cargo, and there is none on this host" >&2
        exit 1
      fi
    fi
    if [ ! -f "$cli" ]; then
      echo "[fixtures] no $cli to stamp — build it first (sh tools/fixtures.sh stamp --build)" >&2
      exit 1
    fi
    if [ "$force" = 0 ]; then
      newer=$(fixtures_newer_source "$cli")
      if [ -n "$newer" ]; then
        echo "[fixtures] refusing to stamp: $cli is older than $newer" >&2
        echo "[fixtures] rebuild (sh tools/fixtures.sh stamp --build), or pass --force if you know the binary matches the tree" >&2
        exit 1
      fi
    fi
    fixtures_stamp_cli "$cli" || { echo "[fixtures] could not fingerprint the tree" >&2; exit 1; }
    echo "[fixtures] stamped $cli with $(cat "$(fixtures_cli_stamp "$cli")")"
    ;;
  ''|-h|--help|help) usage ;;
  *)
    echo "fixtures.sh: unknown command: $1" >&2
    usage >&2
    exit 2
    ;;
esac
