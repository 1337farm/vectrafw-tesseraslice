# Q4 Cube Layer Proof — calibration_cube.stl

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Profile: dev (fast, no `--release`). No code modified. No benchy run.

## Method (exact command)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_layerproof.json
```

## Results

- Exit code: `0`
- Tool stdout (full, 2 lines):
  ```
  layers=43 skipped_empty=0 census_mode=0 out=/tmp/cube_layerproof.json
  mean miss=0.3130 phantom=0.0000 double=0.1984 max_miss=0.5130 at layer 3
  ```
- Tool stderr tail: only expected `dead_code` warning (`clip_infill_against_inner_walls` never used) + `Compiling vectra-cli` / `Finished dev profile` / `Running target/debug/examples/layer_proof_audit ...`. No errors.
- Output file: `-rw-r--r-- 1 dan dan 5.0K Nov  1 13:03 /tmp/cube_layerproof.json`
- JSON head (`head -c 500`):
  ```
  [{"layer":0,"z_top":0.228000,"h":0.228000,"miss":0.078200,"phantom":0.000000,"double":0.341700,"repairs":0,"mode":0},{"layer":1,"z_top":0.456000,"h":0.228000,"miss":0.140400,"phantom":0.000000,"double":0.337700,"repairs":0,"mode":0},{"layer":2,"z_top":0.684000,"h":0.228000,"miss":0.101500,"phantom":0.000000,"double":0.327300,"repairs":0,"mode":0},{"layer":3,"z_top":0.912000,"h":0.228000,"miss":0.513000,"phantom":0.000000,"double":0.163600,"repairs":0,"mode":0},{"layer":4,"z_top":1.140000,"h":0.2
  ```
- JSON check: `python3 -c "import json;d=json.load(open('/tmp/cube_layerproof.json'));print(len(d), d[0] if d else None)"` → `43 {'layer': 0, 'z_top': 0.228, 'h': 0.228, 'miss': 0.0782, 'phantom': 0.0, 'double': 0.3417, 'repairs': 0, 'mode': 0}`

| Metric | Tool summary mean | JSON mean | JSON max (layer) |
|--------|-------------------|-----------|------------------|
| layers / count | 43 | 43 | — |
| miss | 0.3130 | 0.3130 | 0.5130 (layer 3) |
| phantom | 0.0000 | 0.0000 | 0.0000 (layer 0) |
| double | 0.1984 | 0.1984 | 0.4008 (layer 41) |

JSON means recomputed from `/tmp/cube_layerproof.json` match the tool summary exactly. Layers range 0–42.

## Verdict

**FAIL** — PASS requires miss/phantom/double all 0 on cube. Observed: mean miss=0.3130 (max 0.5130 @ layer 3), mean phantom=0.0000 (max 0.0000), mean double=0.1984 (max 0.4008 @ layer 41), across 43 layers, exit 0.

No benchy run per task scope.
