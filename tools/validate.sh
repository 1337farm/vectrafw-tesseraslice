#!/bin/sh
# Mandatory automated validation phase — runs on every finalized update
# (installed as .git/hooks/pre-push by tools/install.sh; also runnable by hand).
# Fully automated: static checks + viewer unit tests + headless browser smoke
# (phone portrait + tablet landscape; pass/fail from runtime error logs only,
# no screenshots/pixel analysis). Fast: no slicing unless SMOKE_WITH_SLICE=1.
set -eu
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$ROOT"
# Repo-local Node 22 (tools/node): system node on some hosts is ancient
# (v12) and cannot parse the pinned playwright (??= operator). Prepend
# unconditionally — repo-local is authoritative for all gates.
if [ -x "$ROOT/tools/node/bin/node" ]; then
  PATH="$ROOT/tools/node/bin:$PATH"
  export PATH
fi

echo "[validate] python compile checks"
python3 -m py_compile tools/serve.py tools/test_serve_slice.py tools/clean_artifacts.py scripts/bench_vs_prusa.py scripts/summarize_benchmark.py

echo "[validate] claim tooling self-tests (tools/test_claim_sh.sh)"
# Hermetic (throwaway repo, no network by default); guards the credential-less
# workflow in docs/CLAIM_PROTOCOL.md so a claim.sh regression cannot ship.
if command -v bash >/dev/null 2>&1; then
  bash tools/test_claim_sh.sh
else
  echo "  SKIP: bash not available on this host" >&2
fi

echo "[validate] viewer unit tests"
for t in viewer/tests/*.js; do
  echo "  - $t"
  node "$t" > /dev/null
done

echo "[validate] hil refs test (deleted arch_visualizer.js)"
node tools/hil/hil_refs_test.js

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
if node tools/smoke_viewer.cjs; then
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
