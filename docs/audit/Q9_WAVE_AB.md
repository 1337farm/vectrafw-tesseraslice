# Q9 Wave-vs-Raster Bridge A/B — Travel Comparison (Fast Fixtures Only)

Date (UTC): 2026-11-01 (`2026-11-01T17:41:51Z` run window)
Repo: `/home/fff/vectrafw-tesseraslice`
Slicing behavior: NOT modified (read-only audit-example runs + one new docs file).

## Method (exact commands)

All runs used:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
```

Timeout budget 600 s; both runs completed in well under it (dev profile, warm cache).

Command 1 — overhang fixture:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run -p vectra-cli --example wave_bridge_audit -- tests/fixtures/generated/overhang_test.stl
```

Command 2 — bridge fixture:

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run -p vectra-cli --example wave_bridge_audit -- tests/fixtures/generated/bridge_test.stl
```

Tool: `crates/vectra-cli/examples/wave_bridge_audit.rs` (unmodified). It reports,
per bridge layer, `spans`, `bridge_length_mm`, `raster_travel_mm`,
`wave_travel_mm`, `delta_mm (wave - raster)`, plus run totals
`bridge_layers / total_bridge_spans / total_bridge_length_mm /
raster_travel_mm / wave_travel_mm / delta_mm`.

## Results table

| Fixture | Bridge layers | Spans | Bridge length (mm) | Raster travel (mm) | Wave travel (mm) | Delta wave−raster (mm) |
|---|---|---|---|---|---|---|
| `tests/fixtures/generated/overhang_test.stl` | 1 | 9 | 60.335 | 6.186 | 34.257 | +28.071 |
| `tests/fixtures/generated/bridge_test.stl` | 0 | 0 | 0.000 | 0.000 | 0.000 | 0.000 |

Raw output (abridged, warnings omitted):

`overhang_test.stl`:

```text
=== wave_bridge_audit ===
stl: tests/fixtures/generated/overhang_test.stl
intent: "fast prototype, structural"
layers: 49 layer_beads: 48
layer 39 z=9.120: spans=9 bridge_length_mm=60.335 raster_travel_mm=6.186 wave_travel_mm=34.257 delta_mm=28.071
bridge_layers=1
total_bridge_spans=9
total_bridge_length_mm=60.335
raster_travel_mm=6.186
wave_travel_mm=34.257
delta_mm=28.071 (wave - raster)
```

`bridge_test.stl`:

```text
=== wave_bridge_audit ===
stl: tests/fixtures/generated/bridge_test.stl
intent: "fast prototype, structural"
layers: 71 layer_beads: 52
bridge_layers=0
total_bridge_spans=0
total_bridge_length_mm=0.000
raster_travel_mm=0.000
wave_travel_mm=0.000
delta_mm=0.000 (wave - raster)
no bridges found
```

## Interpretation

- Travel only: on the one fixture that produced bridges (`overhang_test.stl`,
  layer 39 @ z=9.120, 9 spans / 60.335 mm of bridging), **raster wins on travel**:
  6.186 mm vs wave 34.257 mm (delta +28.071 mm in raster's favor). No fixture
  in this A/B shows a wave travel win.
- `bridge_test.stl` is a **tie by absence**: 0 bridge layers / 0 spans detected,
  so travel comparison is 0.000 vs 0.000 — no signal either way. It does not
  confirm or refute a wave advantage; it only shows this geometry produced no
  bridge spans under current detection.
- Scope limit: this audit measures **travel distance only**. **Sag is NOT
  measured here.** No deflection, droop, cooling, or vibration data was taken.
- Q10 still needs a thermal/sag rig: to decide wave-vs-raster on part quality,
  a follow-up must print (or simulate with thermal + gravity sag) identical
  spans under both strategies and measure actual sag/failure, not just travel.
