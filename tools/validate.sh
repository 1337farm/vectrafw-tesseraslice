#!/bin/sh
# Mandatory automated validation phase — runs on every finalized update
# (installed as .git/hooks/pre-push by tools/install.sh; also runnable by hand).
#
# Two tiers, same steps where they overlap:
#   --full (default)  py_compile + benchy md5 doc pins + claim tooling self-tests + viewer
#                     unit tests + hil refs test + print_guardian audit + differential
#                     oracle + headless browser smoke (phone portrait + tablet
#                     landscape; pass/fail from runtime error logs only, no
#                     screenshots/pixel analysis).
#   --fast            py_compile + fixture md5 doc pins + fast fixture pins
#                     (cube, overhang) + claim tooling self-tests
#                     + viewer unit tests
#                     only: no browser, no rustc audit builds, no smoke. On a
#                     credential-less cloud host a missing tool is an explicit
#                     SKIP line, not a failure, so `tools/claim.sh record` can
#                     run the meaningful part of the gate anywhere.
# Fast: no slicing unless SMOKE_WITH_SLICE=1.
set -eu
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"

usage() {
  cat <<'EOF'
usage: sh tools/validate.sh [--fast|--full|--help]

  --full   (default) every step: py_compile, claim tooling self-tests, viewer
           unit tests, hil refs test, print_guardian audit, differential
           oracle, headless smoke.
  --fast   py_compile, claim tooling self-tests, viewer unit tests. No browser,
           no rustc audit builds, no smoke; a missing tool is a SKIP line.
  --help   this message.
EOF
}

MODE=full
case "${1:-}" in
  ""|--full) MODE=full ;;
  --fast) MODE=fast ;;
  --help|-h) usage; exit 0 ;;
  *)
    echo "validate.sh: unknown option: $1" >&2
    usage >&2
    exit 1
    ;;
esac

# Repo-local Node 22 (tools/node): system node on some hosts is ancient (v12)
# and cannot parse the pinned playwright (??= operator). Prefer it when present,
# otherwise fall back to a system node for the steps that need one.
NODE=""
if [ -x "$ROOT/tools/node/bin/node" ]; then
  NODE="$ROOT/tools/node/bin/node"
  PATH="$ROOT/tools/node/bin:$PATH"
  export PATH
elif command -v node >/dev/null 2>&1; then
  NODE="$(command -v node)"
fi

# --- shared steps (both tiers) --------------------------------------------

step_py_compile() {
  echo "[validate] python compile checks"
  if ! command -v python3 >/dev/null 2>&1; then
    if [ "$MODE" = fast ]; then
      echo "[validate] SKIP python compile (python3 not found)"
      return 0
    fi
    echo "[validate] python3 not found — gate red" >&2
    exit 1
  fi
  python3 -m py_compile tools/serve.py tools/test_serve_slice.py tools/clean_artifacts.py scripts/bench_vs_prusa.py scripts/summarize_benchmark.py
}

# The canonical benchy slice every viewer golden and the smoke expect. It has to
# exist before the viewer tests run (the runtime probe exits 2 without it), so
# full mode slices it here — reproducible from a clean checkout. Fast mode never
# pays for it: there the probe skips on the missing file.
if [ "$MODE" = full ] && [ ! -f target/benchy.vir ]; then
  # cargo is not on the default PATH on every host (repo-local rustup shim).
  if ! command -v cargo >/dev/null 2>&1 && [ -x tools/rust/cargo/bin/cargo ]; then
    export RUSTUP_HOME="${RUSTUP_HOME:-$PWD/tools/rust/rustup}"
    export CARGO_HOME="${CARGO_HOME:-$PWD/tools/rust/cargo}"
    export PATH="$PWD/tools/rust/cargo/bin:$PATH"
  fi
  if command -v cargo >/dev/null 2>&1; then
    echo "[validate] canonical benchy slice (tools/slice_benchy.sh)"
    sh tools/slice_benchy.sh || { echo "[validate] canonical benchy slice FAILED — gate red" >&2; exit 1; }
  else
    echo "[validate] SKIP benchy slice (no cargo) — .vir-dependent steps skipped"
  fi
fi
SKIP_VIR=0
[ -f target/benchy.vir ] || SKIP_VIR=1

step_claim_tests() {
  echo "[validate] claim tooling self-tests (tools/test_claim_sh.sh)"
  # Hermetic (throwaway repo, no network by default); guards the credential-less
  # workflow in docs/CLAIM_PROTOCOL.md so a claim.sh regression cannot ship.
  if ! command -v bash >/dev/null 2>&1; then
    echo "  SKIP: bash not available on this host" >&2
    return 0
  fi
  if [ ! -f tools/test_claim_sh.sh ]; then
    if [ "$MODE" = fast ]; then
      echo "[validate] SKIP claim self-tests (tools/test_claim_sh.sh missing)"
      return 0
    fi
    echo "[validate] tools/test_claim_sh.sh missing — gate red" >&2
    exit 1
  fi
  bash tools/test_claim_sh.sh
}

step_fixture_md5_docs() {
  echo "[validate] fixture md5 doc pins (tools/check_fixture_md5.sh)"
  # Cheap doc drift gate: a non-archived doc may quote a pre-CLAIM-924 benchy
  # md5 only with the provenance note (CLAIM-965 removed eight bare ones).
  if [ ! -f tools/check_fixture_md5.sh ]; then
    if [ "$MODE" = fast ]; then
      echo "[validate] SKIP fixture md5 doc pins (tools/check_fixture_md5.sh missing)"
      return 0
    fi
    echo "[validate] tools/check_fixture_md5.sh missing — gate red" >&2
    exit 1
  fi
  sh tools/check_fixture_md5.sh
}

step_fixture_pins() {
  echo "[validate] fixture pins still true (tools/verify_fixture_pins.sh)"
  # The doc gate compares documents to the manifest; this compares the manifest
  # to a real slice, so a pin nobody can reproduce cannot sit there looking
  # consistent. Full only: it slices benchy.
  if [ ! -f tools/verify_fixture_pins.sh ]; then
    echo "[validate] tools/verify_fixture_pins.sh missing — gate red" >&2
    exit 1
  fi
  sh tools/verify_fixture_pins.sh --tier all
}

step_fixture_pins_fast() {
  echo "[validate] fast fixture pins (tools/verify_fixture_pins.sh --tier fast)"
  # cube and overhang slice in well under a second each, so a stale cheap pin
  # is caught at commit time instead of at the next full run. benchy and dragon
  # stay full-only, and a host without target/release/vectra-cli gets an
  # explicit SKIP rather than a cargo build.
  if [ ! -f tools/verify_fixture_pins.sh ]; then
    echo "[validate] SKIP fast fixture pins (tools/verify_fixture_pins.sh missing)"
    return 0
  fi
  # --release-only: if the binary is not there, SKIP — the fast gate must never
  # trigger a cargo build (it is the commit-level gate).
  sh tools/verify_fixture_pins.sh --tier fast --release-only
}

step_viewer_tests() {
  echo "[validate] viewer unit tests"
  if [ -z "$NODE" ]; then
    if [ "$MODE" = fast ]; then
      echo "[validate] SKIP viewer unit tests (node not found)"
      return 0
    fi
    echo "[validate] node not found — gate red" >&2
    exit 1
  fi
  for t in viewer/tests/*.js; do
    [ -e "$t" ] || continue
    echo "  - $t"
    # Capture so a fixture-only failure can be told apart from a real one.
    if test_out="$("$NODE" "$t" 2>&1)"; then
      continue
    else
      # Must be captured in the else-branch: after `fi` the status is the
      # `if`'s (0 when no branch runs), which made a failing viewer test exit
      # the gate GREEN in full mode and skip the browser smoke entirely.
      rc=$?
    fi
    if [ "$MODE" = fast ] && printf '%s' "$test_out" | grep -q "missing target/benchy.vir"; then
      echo "[validate] SKIP $t (needs target/benchy.vir — slice first)"
      continue
    fi
    printf '%s\n' "$test_out" >&2
    exit "$rc"
  done
}

step_py_compile
step_fixture_md5_docs
step_claim_tests
step_viewer_tests

step_fixture_pins_fast

if [ "$MODE" = fast ]; then
  echo "[validate] FAST GATE GREEN"
  exit 0
fi

# --- full-only steps -------------------------------------------------------

step_fixture_pins

echo "[validate] hil refs test (deleted arch_visualizer.js)"
"$NODE" tools/hil/hil_refs_test.js

echo "[validate] print guardian toolpath collision audit (all layers)"
if [ ! -x "tools/print_guardian" ] || [ "tools/print_guardian.rs" -nt "tools/print_guardian" ] || [ "tools/vpb1.rs" -nt "tools/print_guardian" ]; then
  rustc -O tools/print_guardian.rs -o tools/print_guardian
fi
if [ -f "target/benchy.vir" ]; then
  tools/print_guardian target/benchy.vir --layer all
fi

echo "[validate] differential slicer oracle (vs PrusaSlicer ground truth)"
if [ ! -x "tools/differential_oracle" ] || [ "tools/differential_oracle.rs" -nt "tools/differential_oracle" ] || [ "tools/vpb1.rs" -nt "tools/differential_oracle" ]; then
  rustc -O tools/differential_oracle.rs -o tools/differential_oracle
fi
if [ -f "target/benchy.vir" ] && [ -f "tests/fixtures/3d_benchy_prusa.gcode" ]; then
  tools/differential_oracle target/benchy.vir tests/fixtures/3d_benchy_prusa.gcode
fi

echo "[validate] headless smoke (phone-portrait + tablet-landscape)"
if [ "$SKIP_VIR" = 1 ]; then
  echo "[validate] SKIP headless smoke (no target/benchy.vir — slice needs cargo)"
elif "$NODE" tools/smoke_viewer.cjs; then
  echo "[validate] smoke PASS"
else
  # HOST-BLOCKED tolerance (standing order: record, don't chase): the harness
  # writes target/logs/smoke-<ts>.json with hostBlocked:true + zero viewports
  # when no browser can launch on this host. That is environmental, not an app
  # verdict — the gate continues. Any real verdict (viewports attempted) stays red.
  smoke_json="$(ls -t target/logs/smoke-*.json 2>/dev/null | head -1)"
  if [ -n "$smoke_json" ] && python3 -c "import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if (d.get('hostBlocked') and len(d.get('viewports',[]))==0) else 1)" "$smoke_json"; then
    echo "[validate] smoke HOST-BLOCKED (recorded in $smoke_json) — continuing gate"
  else
    echo "[validate] smoke FAILED with app verdict — gate red" >&2
    exit 1
  fi
fi

echo "[validate] ALL GREEN"
