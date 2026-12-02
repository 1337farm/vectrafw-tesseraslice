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
  sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'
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
    fixtures_rows | while read -r fixture md5 status _stl; do
      when=$(git log -S"$md5" --format=%cs 2>/dev/null | tail -1)
      [ -n "${when:-}" ] || when=$(git log --diff-filter=A --format=%cs -- "$FIXTURES_MANIFEST" 2>/dev/null | tail -1)
      [ -n "${when:-}" ] || when='-'
      mentions=$(grep -rl "$md5" --include='*.md' --include='*.rs' --include='*.py' --include='*.js' --include='*.json' . 2>/dev/null | grep -v '^./tools/fixtures.md5$' | wc -l | tr -d ' ')
      printf '%-9s %-9s %-34s %-11s %s\n' "$fixture" "$status" "$md5" "$when" "$mentions"
    done
    ;;
  pin)
    [ -n "${2:-}" ] || { usage >&2; exit 2; }
    fixture="$2"
    old=$(fixtures_current "$fixture")
    if [ -z "$old" ]; then
      echo "[fixtures] no current row for '$fixture' to replace — add one first" >&2
      exit 1
    fi
    stl=$(fixtures_stl_of "$fixture")
    if [ -z "$stl" ] || [ "$stl" = "-" ]; then
      echo "[fixtures] no stl for '$fixture' in tools/fixtures.md5 — add a current row first" >&2
      exit 1
    fi
    sh tools/slice_fixture.sh "$fixture" "target/$fixture.vir" >/dev/null || exit 1
    new=$(md5sum "target/$fixture.vir" | cut -d' ' -f1)
    if [ "$new" = "$old" ]; then
      echo "[fixtures] pin already current for $fixture: $new"
      exit 0
    fi
    tmp=$(mktemp)
    backup=$(mktemp)
    cp "$FIXTURES_MANIFEST" "$backup"
    awk -v f="$fixture" -v new="$new" -v stl="$stl" -v old="$old" '
      BEGIN { done = 0; demoted = 0 }
      /^[[:space:]]*#/ { print; next }
      $1 == f && $3 == "current" {
        if (!demoted && old != "") { print f, old, "superseded", "-"; demoted = 1 }
        print f, new, "current", stl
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
    echo "[fixtures] pinned $fixture: $old -> $new (old row demoted to superseded)"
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
