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
CLI_VER="$("$CLI" --cli --version 2>/dev/null | head -1)"
case "$CLI_VER" in *3.0*)
  "$CLI" --save "$CACHE/ref_cube_default.json" >/dev/null 2>&1
  python3 - "$CACHE/ref_cube_default.json" "$PSDIR/config/ref_cube_3x.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
for k, v in [('layer_height',0.228),('first_layer_height',0.228),('perimeters',4),
             ('external_perimeter_extrusion_width',0.42),('perimeter_extrusion_width',0.54),
             ('solid_infill_extrusion_width',0.54),('top_solid_layers',4),('bottom_solid_layers',3),
             ('fill_density',20),('fill_pattern','gyroid'),('skirts',0),('brim_width',0),
             ('raft_layers',0),('elefant_foot_compensation',0),('solid_infill_below_area',0)]:
    if k in d: d[k] = v
json.dump(d, open(sys.argv[2],'w'), indent=1)
PY
  "$CLI" --load "$PSDIR/config/ref_cube_3x.json" --export-gcode -o "$OUT" "$CACHE/calibration_cube_normals.stl"
*)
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
esac

echo "[regen] wrote $OUT ($(wc -l < "$OUT") lines, $(grep -c ';LAYER_CHANGE' "$OUT" || true) layers)"
