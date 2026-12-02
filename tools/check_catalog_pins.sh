#!/bin/sh
# Catalog gate: every STL tools/serve.py can serve is a model tools/fixtures.md5
# pins.
#
# The doc gate and the pin verifier both start from the manifest, so neither can
# notice a model the app offers that the manifest has never heard of. The
# catalog is a second list of fixtures, and a second list is how the app came to
# serve bytes with no pin at all (CLAIM-981). This compares the two lists.
#
# Identity is content, not path: a row covers a served file when the row's
# `stl-md5` equals that file's md5. One model stored at two paths is therefore
# one pin (benchmark_models/overhang_torture.stl and generated/overhang_test.stl
# are byte-identical), while two different models with similar names are two.
#
# serve.py is parsed with ast and never imported: importing it binds a port and
# serves the repository.
#
# usage: sh tools/check_catalog_pins.sh [ROOT]   (ROOT defaults to this repo)
set -u
REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
ROOT="${1:-$REPO}"
FIXTURES_MANIFEST="${FIXTURES_MANIFEST:-$REPO/tools/fixtures.md5}"
export FIXTURES_MANIFEST
. "$REPO/tools/fixtures_lib.sh"

if ! fixtures_validate; then
  echo "FAIL: tools/fixtures.md5 is not valid — see docs/README.md 'Benchy slice identity'" >&2
  exit 1
fi

cd "$ROOT" || exit 2
start_ms=$(fixtures_now_ms)
SERVE="$ROOT/tools/serve.py"
if [ ! -f "$SERVE" ]; then
  echo "FAIL: $SERVE is missing — the served catalog cannot be checked" >&2
  exit 1
fi
if ! command -v python3 >/dev/null 2>&1; then
  # Not a pass: with no python3 nothing was compared, and saying so is the whole
  # point of the summary line.
  echo "[fixture-catalog] SKIP: python3 not found — serve.py's catalog was not read, so no served model was verified"
  exit 0
fi
# Print the catalog directory (from BENCHMARK_MODELS_DIR) and the STLs served:
# every catalog "file" plus DEFAULT_STL, which /api/slice?default= slices.
FILES=$(python3 - "$SERVE" <<'PY'
import ast, sys

def join_of(node):
    """os.path.join(REPO, "a", "b") -> "a/b" (the literal parts only)."""
    if isinstance(node, ast.Call):
        parts = [a.value for a in node.args
                 if isinstance(a, ast.Constant) and isinstance(a.value, str)]
        return "/".join(parts)
    return None

tree = ast.parse(open(sys.argv[1], encoding="utf-8").read())
directory, models, default = None, None, None
for node in ast.walk(tree):
    if not isinstance(node, ast.Assign):
        continue
    names = [t.id for t in node.targets if isinstance(t, ast.Name)]
    if "BENCHMARK_MODELS_DIR" in names:
        directory = join_of(node.value)
    elif "DEFAULT_STL" in names:
        default = join_of(node.value)
    elif "BENCHMARK_MODELS" in names and isinstance(node.value, ast.Dict):
        models = node.value

if models is None:
    sys.exit("BENCHMARK_MODELS not found as a dict literal")
directory = directory or "tests/fixtures/benchmark_models"
if default:
    print(default)
for value in models.values:
    for key, val in zip(getattr(value, "keys", []), getattr(value, "values", [])):
        if getattr(key, "value", None) == "file":
            print(directory + "/" + val.value)
PY
) || { echo "FAIL: could not read the served catalog from tools/serve.py" >&2; exit 1; }

PINNED=$(fixtures_rows | awk '$3 != "superseded" && $6 != "-" { print $6 }' | LC_ALL=C sort -u)
elapsed_at_start=$start_ms
served=0
pinned_n=0
missing=0
bad=0
while IFS= read -r rel; do
  [ -n "$rel" ] || continue
  served=$((served + 1))
  if [ ! -f "$rel" ]; then
    missing=$((missing + 1))
    bad=$((bad + 1))
    echo "FAIL $rel is served by tools/serve.py but does not exist — the app offers a file that is not there" >&2
    continue
  fi
  md5=$(md5sum < "$rel" | cut -d' ' -f1)
  if printf '%s\n' "$PINNED" | grep -qx "$md5"; then
    pinned_n=$((pinned_n + 1))
  else
    bad=$((bad + 1))
    echo "FAIL $rel (md5 $md5) is served by tools/serve.py but no row in tools/fixtures.md5 pins those bytes" >&2
    echo "       fix: add a 'recorded' row for it (status recorded, this stl, this md5), then" >&2
    echo "            sh tools/fixtures.sh pin <fixture>   # fills the .vir pin and the stl-md5" >&2
  fi
done <<EOF
$FILES
EOF

end_ms=$(fixtures_now_ms)
elapsed=""
if [ -n "$elapsed_at_start" ] && [ -n "$end_ms" ]; then
  elapsed=$((end_ms - elapsed_at_start))
fi
summary() {
  printf '[fixture-catalog] %s: verified %s of %s served model(s) pinned, %s missing, %s unpinned' \
    "$1" "$pinned_n" "$served" "$missing" "$((bad - missing))"
  if [ -n "$elapsed" ]; then
    printf ', %s ms' "$elapsed"
  fi
  printf '\n'
}

if [ "$bad" -gt 0 ]; then
  summary FAIL
  echo "[fixture-catalog] FAIL: $bad served model(s) are not pinned — the app can change them without a pin moving" >&2
  exit 1
fi
summary OK
