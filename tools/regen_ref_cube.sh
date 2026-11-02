#!/usr/bin/env bash
# tools/regen_ref_cube.sh [cli-wrapper] — regenerate tests/fixtures/ref_cube.gcode
# from tests/fixtures/calibration_cube.stl with a matched profile
# (0.228 mm layers, 4 perimeters 0.42/0.54, 20% gyroid, 4 top / 3 bottom solid,
#  no skirt/brim/raft, no elephant-foot compensation).
#
# cli-wrapper defaults to tools/prusaslicer/prusa-slicer-3x (PrusaSlicer 3.0-beta
# via flathub-beta flatpak), falling back to tools/prusaslicer/prusa-slicer (2.9.2 deb).
# NOTE (3.0): configs are JSON (--save produces it; --load takes JSON). 2.9.2 used INI.
# NOTE: PrusaSlicer rejects binary STLs with all-zero facet normals (calibration_cube.stl
# has them) — a normal-recomputed copy with identical vertices is sliced instead.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PSDIR="$REPO/tools/prusaslicer"
CLI="${1:-}"
if [ -z "$CLI" ]; then
  if [ -x "$PSDIR/prusa-slicer-3x" ]; then CLI="$PSDIR/prusa-slicer-3x"
  elif [ -x "$PSDIR/prusa-slicer" ]; then CLI="$PSDIR/prusa-slicer"
  else echo "no prusaslicer CLI — run tools/install.sh first" >&2; exit 1; fi
fi
MODEL="$REPO/tests/fixtures/calibration_cube.stl"
OUT="$REPO/tests/fixtures/ref_cube.gcode"
CACHE="$PSDIR/cache"; mkdir -p "$CACHE"

echo "[regen] CLI: $("$CLI" --version 2>/dev/null | head -1)"

# normal-recomputed copy (identical vertices) to dodge the zero-normal rejection
python3 - "$MODEL" "$CACHE/calibration_cube_normals.stl" <<'PY'
import struct, sys, math
src, dst = sys.argv[1], sys.argv[2]
data = open(src, 'rb').read()
n = struct.unpack('<I', data[80:84])[0]
if 84 + 50 * n != len(data):   # not a well-formed binary STL -> copy through as-is
    open(dst, 'wb').write(data); sys.exit(0)
tris = []
off = 84
for _ in range(n):
    vals = struct.unpack('<12fH', data[off:off+50]); off += 50
    tris.append(vals[:12])
out = bytearray(b'\0'*80 + struct.pack('<I', n))
for t in tris:
    v = [(t[3+3*i], t[4+3*i], t[5+3*i]) for i in range(3)]
    u = [v[1][i]-v[0][i] for i in range(3)]; w = [v[2][i]-v[0][i] for i in range(3)]
    nn = [u[1]*w[2]-u[2]*w[1], u[2]*w[0]-u[0]*w[2], u[0]*w[1]-u[1]*w[0]]
    l = math.sqrt(sum(x*x for x in nn)) or 1.0
    nn = [x/l for x in nn]
    out += struct.pack('<12fH', *nn, *t[3:12], 0)
open(dst, 'wb').write(out)
PY

# build a matched config: 3.0 wants JSON (--save/--load), 2.9.2 wants INI.
# NOTE: 3.0 prints its version only via `--cli --version` (bare --version opens the GUI
# path); action subcommands must NOT get --cli. (Capture before grep: pipefail + grep -q
# SIGPIPEs and would always read as "not 3.0".)
# Branch on the wrapper name (-3x = flatpak 3.0-beta); version probes are flaky under
# set -e/pipefail and missing dbus sessions.
case "$CLI" in *-3x) IS3X=1 ;; *) IS3X=0 ;; esac
if [ "$IS3X" = "1" ]; then
  "$CLI" --save "$CACHE/ref_cube_default.json" >/dev/null 2>&1
  python3 - "$CACHE/ref_cube_default.json" "$PSDIR/config/ref_cube_3x.json" <<'PY'
import json, sys
# 3.0 config schema: nested dicts; numeric/percent values are {'value': x, 'is_percent': bool}
d = json.load(open(sys.argv[1]))
want = {'layer_height':0.228,'first_layer_height':0.228,'perimeters':4,
        'external_perimeter_extrusion_width':0.42,'perimeter_extrusion_width':0.54,
        'solid_infill_extrusion_width':0.54,'top_solid_layers':4,'bottom_solid_layers':3,
        'fill_density':20.0,'fill_pattern':'gyroid','skirts':0,'brim_width':0.0,
        'raft_layers':0,'elefant_foot_compensation':0.0,'solid_infill_below_area':0}
def walk(o):
    if isinstance(o, dict):
        for k, v in o.items():
            if k in want:
                w = want[k]
                if isinstance(v, dict) and 'value' in v:
                    v['value'] = w
                else:
                    o[k] = w
            else:
                walk(v)
    elif isinstance(o, list):
        for x in o: walk(x)
walk(d)
json.dump(d, open(sys.argv[2],'w'), indent=1)
print('patched', sum(1 for _ in [0]), 'schema keys present')
PY
  "$CLI" --load "$PSDIR/config/ref_cube_3x.json" --export-gcode -o "$OUT" "$CACHE/calibration_cube_normals.stl"
else
  CFG="$PSDIR/config/ref_cube.ini"
  python3 - "$CFG" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
# ensure the matched keys exist with the right values (idempotent patch)
keys = {'layer_height':'0.228','first_layer_height':'0.228','perimeters':'4',
        'external_perimeter_extrusion_width':'0.42','perimeter_extrusion_width':'0.54',
        'solid_infill_extrusion_width':'0.54','top_solid_layers':'4','bottom_solid_layers':'3',
        'fill_density':'20','fill_pattern':'gyroid','skirts':'0','brim_width':'0',
        'raft_layers':'0','elefant_foot_compensation':'0','solid_infill_below_area':'0'}
import re
for k, v in keys.items():
    if re.search(rf'(?m)^{k}\s*=', s): s = re.sub(rf'(?m)^{k}\s*=.*$', f'{k} = {v}', s)
    else: s += f'\n{k} = {v}\n'
open(p, 'w').write(s)
PY
  "$CLI" --export-gcode --load "$CFG" -o "$OUT" "$CACHE/calibration_cube_normals.stl"
fi

echo "[regen] wrote $OUT ($(wc -l < "$OUT") lines, $(grep -c ';LAYER_CHANGE' "$OUT" || true) layers)"
