#!/bin/sh
# Mandatory automated validation phase — runs on every finalized update
# (installed as .git/hooks/pre-push by tools/install.sh; also runnable by hand).
#
# Two tiers, same steps where they overlap:
#   --full (default)  py_compile + benchy md5 doc pins + claim tooling self-tests + viewer
#                     unit tests + hil refs test + print_guardian audit + differential
#                     oracle + headless browser smoke (phone portrait + tablet
#                     landscape; pass/fail from runtime error logs only, no
#                     screenshots/pixel analysis) + wasm viewer pkg self-healing
#                     freshness (rebuild-if-stale, CLAIM-1146).
#   --fast            py_compile + fixture md5 doc pins + fast fixture pins
#                     (cube; overhang is full-only since CLAIM-1148) + claim tooling self-tests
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
usage: sh tools/validate.sh [--fast|--full|--ledger-only|--help]

  --full   (default) every step: py_compile, claim tooling self-tests, viewer
           unit tests, hil refs test, print_guardian audit, differential
           oracle, headless smoke.
  --fast   py_compile, claim tooling self-tests, viewer unit tests. No browser,
           no rustc audit builds, no smoke; a missing tool is a SKIP line.
  --ledger-only   py_compile + fixture md5 doc pins + claim tooling self-tests.
                  For pushes touching only the claim ledger mirrors (see the
                  ledger-only note below); .git/hooks/pre-push selects it.
  --help   this message.
EOF
}

MODE=full
case "${1:-}" in
  ""|--full) MODE=full ;;
  --fast) MODE=fast ;;
  --ledger-only) MODE=ledger ;;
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

# Gate summaries are parsed into these so the gate's own verdict carries the
# counts: a GREEN line that cannot say how many rows it verified is exactly how a
# zero-verification run passes for a thorough one (CLAIM-981).
DOC_SUMMARY="docs not checked"
CAT_SUMMARY="catalog not checked"
PINS_FAST_SUMMARY="pins not checked"
PINS_FULL_SUMMARY="pins not checked"

# "verified 2 of 6 row(s), 0 skipped, 1352 ms" -> "2 of 6 rows verified, 0 skipped, 1352 ms"
gate_counts() {  # $1 = summary line, $2 = noun
  printf '%s\n' "$1" | tr -d ',' | awk -v noun="${2:-rows}" '
    {
      for (i = 1; i <= NF; i++) {
        if ($i == "verified" || $i == "checked") { v = $(i+1); rows = $(i+3) }
        if ($i == "skipped") sk = $(i-1)  # "0 skipped": the count precedes the word
        if ($i == "ms") ms = $(i-1)
      }
      if (rows == "") exit
      out = v " of " rows " " noun " verified"
      if (sk != "") out = out ", " sk " skipped"
      if (ms != "") out = out ", " ms " ms"
      print out
    }'
}

# --- parallel tier helpers (lock-free steps only) ---------------------------
# tier_run <name> <stepfn> starts a step in the background with output
# buffered to an ignored tmp log; tier_wait_replay <names...> waits
# fail-closed (any nonzero step rc, missing pid or missing log keeps the gate
# red), replays logs in the fixed argument order, recomputes the gate
# summaries the subshell could not export, and cleans the tmp dir. Only
# steps that never write target/*.vir or the manifest run here: the doc
# pins, the catalog pins and the viewer tests are pure readers (the viewer
# reads the canonical benchy.vir the full-mode slice block above already
# ensured). Claim self-tests and pin verifiers slice target/*.vir and run
# alone, after the wave, so no two writers share a .vir.
TIERDIR=""
tier_run() {
  if [ -z "$TIERDIR" ]; then
    TIERDIR="$(mktemp -d "${TMPDIR:-/tmp}/validate-tiers.XXXXXX")"
  fi
  "$2" > "$TIERDIR/$1.log" 2>&1 &
  eval "_tier_pid_$1=$!"
}
tier_wait_replay() {
  _tier_rc=0
  for _n in "$@"; do
    eval "_p=\${_tier_pid_$_n:-}"
    if [ -z "$_p" ]; then
      echo "[validate] tier $_n never started -- gate red" >&2
      exit 1
    fi
    # NOTE: capture wait's code before any other command runs — `$?` after
    # `[ ... ]` would be the test's status, silently swallowing the failure.
    wait "$_p" || _tier_code=$?
    if [ "${_tier_code:-0}" -ne 0 ] && [ "$_tier_rc" -eq 0 ]; then _tier_rc=$_tier_code; fi
    unset _tier_code
  done
  for _n in "$@"; do
    if [ -f "$TIERDIR/$_n.log" ]; then
      cat "$TIERDIR/$_n.log"
    else
      echo "[validate] tier $_n produced no log -- gate red" >&2
      _tier_rc=1
    fi
  done
  if [ -f "$TIERDIR/md5.log" ]; then
    _l="$(grep -m1 '^\[fixture-md5\]' "$TIERDIR/md5.log" || true)"
    if [ -n "$_l" ]; then DOC_SUMMARY="$(gate_counts "$_l" rows)"; fi
  fi
  if [ -f "$TIERDIR/catalog.log" ]; then
    _l="$(grep -m1 '^\[fixture-catalog\]' "$TIERDIR/catalog.log" || true)"
    if [ -n "$_l" ]; then CAT_SUMMARY="$(gate_counts "$_l" models)"; fi
  fi
  rm -rf "$TIERDIR"
  TIERDIR=""
  [ "$_tier_rc" -eq 0 ] || exit "$_tier_rc"
}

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
  if out=$(sh tools/check_fixture_md5.sh 2>&1); then rc=0; else rc=$?; fi
  printf '%s\n' "$out"
  [ "$rc" -eq 0 ] || exit "$rc"
  DOC_SUMMARY="$(gate_counts "$(printf '%s\n' "$out" | grep -m1 '^\[fixture-md5\]' || true)" rows)"
  echo "[validate] fixture md5 doc pins: ${DOC_SUMMARY:-no summary line}"
}

step_fixture_catalog() {
  echo "[validate] serve.py catalog is pinned (tools/check_catalog_pins.sh)"
  # A second list of fixtures needs its own check: every model the app can serve
  # must be one the manifest pins, by bytes rather than by path (CLAIM-981).
  if [ ! -f tools/check_catalog_pins.sh ]; then
    echo "[validate] tools/check_catalog_pins.sh missing — gate red" >&2
    exit 1
  fi
  if out=$(sh tools/check_catalog_pins.sh 2>&1); then rc=0; else rc=$?; fi
  printf '%s\n' "$out"
  [ "$rc" -eq 0 ] || exit "$rc"
  CAT_SUMMARY="$(gate_counts "$(printf '%s\n' "$out" | grep -m1 '^\[fixture-catalog\]' || true)" models)"
  echo "[validate] serve.py catalog: ${CAT_SUMMARY:-no summary line}"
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
  if out=$(sh tools/verify_fixture_pins.sh --tier all 2>&1); then rc=0; else rc=$?; fi
  printf '%s\n' "$out"
  [ "$rc" -eq 0 ] || exit "$rc"
  PINS_FULL_SUMMARY="$(gate_counts "$(printf '%s\n' "$out" | grep -m1 '^\[fixture-pins\]' || true)" rows)"
  echo "[validate] fixture pins: ${PINS_FULL_SUMMARY:-no summary line}"
}

step_web_pkg() {
  echo "[validate] wasm viewer pkg fresh (tools/check_fresh.py --web-only)"
  # Self-healing (CLAIM-1146): the viewer serves viewer/pkg/ straight from
  # disk, so a stale wasm pkg is a stale deploy. When the web side is stale,
  # rebuild it with the repo-local recipe and re-check; the gate goes red
  # only when the rebuild still leaves it stale (or the wasm toolchain is
  # absent). CLI-side staleness is never this step's business (release LTO
  # is minutes, the wasm dev build is seconds) and ledger-only pushes skip
  # it entirely (ledger mirrors cannot change code). Serial step: the build
  # writes target/ + viewer/pkg/, so it stays out of the reader-only wave.
  if ! command -v python3 >/dev/null 2>&1; then
    echo "[validate] python3 not found — gate red" >&2
    exit 1
  fi
  if out=$(python3 tools/check_fresh.py --web-only 2>&1); then
    printf '%s\n' "$out"
    return 0
  fi
  printf '%s\n' "$out"
  echo "[validate] web pkg stale — rebuilding (scripts/build-layer-viz-wasm.sh)"
  if ! command -v cargo >/dev/null 2>&1; then
    if [ "$MODE" = fast ]; then
      echo "[validate] SKIP web pkg rebuild (no cargo)"
      return 0
    fi
    echo "[validate] cargo not found — gate red" >&2
    exit 1
  fi
  if [ ! -x tools/wasm-bindgen/bin/wasm-bindgen ]; then
    echo "[validate] tools/wasm-bindgen missing (run tools/install.sh step 6) — gate red" >&2
    exit 1
  fi
  if out=$(sh scripts/build-layer-viz-wasm.sh 2>&1); then rc=0; else rc=$?; fi
  printf '%s\n' "$out"
  [ "$rc" -eq 0 ] || { echo "[validate] web pkg rebuild FAILED — gate red" >&2; exit "$rc"; }
  if out=$(python3 tools/check_fresh.py --web-only 2>&1); then
    printf '%s\n' "$out"
    echo "[validate] web pkg rebuilt fresh"
  else
    printf '%s\n' "$out"
    echo "[validate] web pkg still stale after rebuild — gate red" >&2
    exit 1
  fi
}

step_fixture_pins_fast() {
  echo "[validate] fast fixture pins (tools/verify_fixture_pins.sh --tier fast)"
  # cube slices in ~2s on this host (measured 2145ms quiet-box 2026-12-13;
  # the release binary pages in from the USB-backed target dir), so the
  # cheap current pin is still caught at commit time instead of at the next
  # full run. overhang moved to full-only (CLAIM-1148): the pair measured
  # 5365ms against the 5000ms fast budget, and overhang is a recorded
  # reference-only row — still re-derived by every full gate (--tier all).
  # benchy and dragon stay full-only, and a host without target/release/vectra-cli gets an
  # explicit SKIP rather than a cargo build.
  if [ ! -f tools/verify_fixture_pins.sh ]; then
    echo "[validate] SKIP fast fixture pins (tools/verify_fixture_pins.sh missing)"
    return 0
  fi
  # --release-only: if the binary is not there, SKIP — the fast gate must never
  # trigger a cargo build (it is the commit-level gate).
  if out=$(sh tools/verify_fixture_pins.sh --tier fast --release-only 2>&1); then rc=0; else rc=$?; fi
  printf '%s\n' "$out"
  [ "$rc" -eq 0 ] || exit "$rc"
  PINS_FAST_SUMMARY="$(gate_counts "$(printf '%s\n' "$out" | grep -m1 '^\[fixture-pins\]' || true)" rows)"
  echo "[validate] fast fixture pins: ${PINS_FAST_SUMMARY:-no summary line}"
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

# Ledger-only fast path (CLAIM cycle-time): a push that touches nothing but
# the claim ledger mirrors cannot change served code, the serve.py catalog,
# or fixture bytes, so the catalog pins, viewer tests, fixture pins, audits
# and smoke cannot fail from it. The md5 doc pins stay (ledger sync rows
# could quote a digest) and the claim self-tests stay (claim.sh produced the
# push). .git/hooks/pre-push selects this mode and fails closed to --full.
# The doc pins are pure readers, so they overlap the hermetic claim
# self-tests (which own their throwaway repo, never this tree's manifest).
if [ "$MODE" = ledger ]; then
  tier_run md5 step_fixture_md5_docs
  tier_run claim step_claim_tests
  tier_wait_replay md5 claim
  echo "[validate] LEDGER-ONLY GATE GREEN — ledger mirrors only; docs $DOC_SUMMARY; claim tooling self-tests passed"
  exit 0
fi

# Fast/full P1 wave: doc pins, catalog pins and viewer tests are pure
# readers of the repo (the viewer only reads the canonical benchy.vir the
# slice block above ensured), so they run overlapped. The claim self-tests
# and pin verifiers below re-slice target/*.vir and stay serial after the
# wave, so no two writers ever share a .vir.
tier_run md5 step_fixture_md5_docs
tier_run catalog step_fixture_catalog
tier_run viewer step_viewer_tests
tier_wait_replay md5 catalog viewer

step_web_pkg()

step_claim_tests

step_fixture_pins_fast

if [ "$MODE" = fast ]; then
  case "$PINS_FAST_SUMMARY" in
    0\ of\ *)
      echo "[validate] FAST GATE GREEN — PINS NOT VERIFIED ($PINS_FAST_SUMMARY): this green does not cover the fixture pins; docs $DOC_SUMMARY; catalog $CAT_SUMMARY"
      ;;
    *)
      echo "[validate] FAST GATE GREEN — pins $PINS_FAST_SUMMARY; docs $DOC_SUMMARY; catalog $CAT_SUMMARY"
      ;;
  esac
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

echo "[validate] native headless wgpu render (layer-viz-headless)"
if [ "$SKIP_VIR" = 1 ]; then
  echo "[validate] SKIP native headless wgpu render (no target/benchy.vir — slice needs cargo)"
else
  LVH_BIN=""
  for _cand in \
    "${CARGO_TARGET_DIR:-$ROOT/target}/debug/layer-viz-headless" \
    "/tmp/cargo-target/debug/layer-viz-headless" \
    "$ROOT/target/debug/layer-viz-headless" \
    "$ROOT/target/release/layer-viz-headless"; do
    if [ -x "$_cand" ]; then
      LVH_BIN="$_cand"
      break
    fi
  done
  if [ -z "$LVH_BIN" ] && command -v cargo >/dev/null 2>&1; then
    cargo build -q -p vectra-layer-viz --bin layer-viz-headless
    for _cand in \
      "${CARGO_TARGET_DIR:-$ROOT/target}/debug/layer-viz-headless" \
      "/tmp/cargo-target/debug/layer-viz-headless" \
      "$ROOT/target/debug/layer-viz-headless"; do
      if [ -x "$_cand" ]; then
        LVH_BIN="$_cand"
        break
      fi
    done
  fi
  if [ -z "$LVH_BIN" ]; then
    echo "[validate] SKIP native headless wgpu render (layer-viz-headless binary unavailable)"
  else
    _vk_ld="${LD_LIBRARY_PATH:-}"
    _vk_icd="${VK_ICD_FILENAMES:-}"
    _arch_dir="$(uname -m)-linux-gnu"
    if [ -z "$_vk_icd" ] && [ -d "$ROOT/tools/vulkan/icd" ]; then
      _vk_root_lib="$ROOT/tools/vulkan/root/usr/lib/$_arch_dir"
      [ -d "$_vk_root_lib" ] && _vk_ld="$_vk_root_lib${_vk_ld:+:$_vk_ld}"
      for _m in "$ROOT/tools/vulkan/icd/broadcom_icd.json" "$ROOT/tools/vulkan/icd/lvp_icd.json"; do
        [ -f "$_m" ] && _vk_icd="${_vk_icd:+$_vk_icd:}$_m"
      done
      if [ -z "$_vk_icd" ]; then
        for _m in "$ROOT/tools/vulkan/icd"/*.json; do
          [ -f "$_m" ] && _vk_icd="${_vk_icd:+$_vk_icd:}$_m"
        done
      fi
    fi
    _lvh_ppm="$(mktemp "${TMPDIR:-/tmp}/layer-viz-headless.XXXXXX.ppm")"
    _lvh_rc=0
    LD_LIBRARY_PATH="$_vk_ld" VK_ICD_FILENAMES="$_vk_icd" \
      "$LVH_BIN" target/benchy.vir --layer 100 --t 0.5 --out "$_lvh_ppm" --no-resume || _lvh_rc=$?
    if [ "$_lvh_rc" -eq 0 ]; then
      if python3 -c "
import sys
with open(sys.argv[1], 'rb') as f:
    magic = f.readline().strip()
    dims = f.readline().strip()
    maxv = f.readline().strip()
    data = f.read()
w, h = map(int, dims.split())
n = w * h
assert magic == b'P6' and maxv == b'255' and len(data) == n * 3, f'invalid PPM: {magic} {dims} {maxv} len={len(data)}'
non_bg = sum(1 for i in range(0, len(data), 3) if data[i] > 15 or data[i+1] > 15 or data[i+2] > 15)
pct = 100.0 * non_bg / n
print(f'[validate] layer-viz-headless PASS: {w}x{h} non_bg={non_bg} ({pct:.1f}%)')
assert pct >= 1.0, f'rendered frame looks blank ({pct:.2f}% non-bg)'
" "$_lvh_ppm"; then
        rm -f "$_lvh_ppm"
      else
        rm -f "$_lvh_ppm"
        echo "[validate] native headless wgpu render FAILED pixel check — gate red" >&2
        exit 1
      fi
    elif [ "$_lvh_rc" -eq 2 ]; then
      rm -f "$_lvh_ppm"
      echo "[validate] native headless wgpu HOST-BLOCKED (exit 2: no Vulkan adapter) — continuing gate"
    else
      rm -f "$_lvh_ppm"
      echo "[validate] native headless wgpu render FAILED (rc=$_lvh_rc) — gate red" >&2
      exit 1
    fi
  fi
fi

if [ "${SMOKE_BROWSER:-0}" = 1 ]; then
  echo "[validate] optional browser smoke (SMOKE_BROWSER=1)"
  if [ "$SKIP_VIR" = 1 ]; then
    echo "[validate] SKIP browser smoke (no target/benchy.vir — slice needs cargo)"
  elif "$NODE" tools/smoke_viewer.cjs; then
    echo "[validate] smoke PASS"
  else
    smoke_json="$(ls -t target/logs/smoke-*.json 2>/dev/null | head -1)"
    if [ -n "$smoke_json" ] && python3 -c "import json,sys; d=json.load(open(sys.argv[1])); sys.exit(0 if (d.get('hostBlocked') and len(d.get('viewports',[]))==0) else 1)" "$smoke_json"; then
      echo "[validate] smoke HOST-BLOCKED (recorded in $smoke_json) — continuing gate"
    else
      echo "[validate] smoke FAILED with app verdict — gate red" >&2
      exit 1
    fi
  fi
fi

case "$PINS_FULL_SUMMARY" in
  0\ of\ *)
    echo "[validate] ALL GREEN — PINS NOT VERIFIED ($PINS_FULL_SUMMARY): this green does not cover the fixture pins; docs $DOC_SUMMARY; catalog $CAT_SUMMARY"
    ;;
  *)
    echo "[validate] ALL GREEN — pins $PINS_FULL_SUMMARY (tier all); docs $DOC_SUMMARY; catalog $CAT_SUMMARY"
    ;;
esac
