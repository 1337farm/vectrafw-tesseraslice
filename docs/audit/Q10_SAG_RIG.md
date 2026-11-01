# Q10 Sag / Dimension Rig — Why Travel Alone Cannot Accept Wave / Tent / Arch

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Slicing behavior: NOT modified (reads only + this docs file). No benchy slices run.

## Source pins (reads only)

- `crates/tessera-slicer/src/bridging.rs:41-52` — `BridgeConfig::new_default()`:
  `min_span_length_mm: 1.0`, `anchor_length_mm: 1.5`, `speed_multiplier: 0.50`,
  `part_fan_pwm: 255`, `flow_ratio: 0.85`, `multi_pass: true`,
  `first_pass_stride: 2`, `second_pass: true`.
- `crates/tessera-slicer/src/bridging.rs:269` — bridge bead width is thinned:
  `bridge_width = width_mm * flow_ratio` (so a 0.40 mm nominal line bridges at
  0.34 mm). Anchors extend `±anchor_length_mm` (1.5 mm) into solid on each end
  (`create_bridge_bead`), role tag `"Bridge::Line"`.
- `crates/tessera-slicer/src/bridge_futures.rs` — proof-gated, default-off,
  unwired futures under test:
  - F2 `order_outside_in(count) -> WaveOrder` (`[0, count-1, 1, count-2, …]`).
  - F3 `TentSpec { jot_dia_mm, lift_um, apex_t }`,
    `valid()` = jot 0.1–0.6 mm, lift 0–400 µm, apex 0–1.
  - F4 `ArchSpec { rise_mm, span_mm }`,
    `valid()` = rise ≥ 0, span > 0, `rise/span ≤ 0.10`;
    `apex_z(z0) = z0 + rise`; `arch_point(t, z0, rise) = z0 + 4·rise·t·(1-t)`,
    t clamped to [0,1].
- `docs/audit/Q9_WAVE_AB.md` (travel-only A/B, `wave_bridge_audit` example,
  unmodified):
  - `overhang_test.stl`: 1 bridge layer (layer 39 @ z=9.120), 9 spans,
    60.335 mm bridging; raster travel 6.186 mm vs wave 34.257 mm,
    delta +28.071 mm in raster's favor.
  - `bridge_test.stl`: 0 bridge layers / 0 spans / 0.000 mm — tie by absence,
    no signal either way.

## Why travel alone cannot accept wave / tent / arch

1. **Travel is a cost proxy, not a quality signal.** Q9 shows raster wins on
   travel on the only fixture with spans (+28 mm wave penalty) — but says
   nothing about whether either strand stays up after cooling. A shorter toolpath
   that droops into the void is worse than a longer one that holds tolerance.
2. **Sag scales steeply with span and support.** Current bridge code already
   assumes `δ ∝ L⁴` (module doc, `bridging.rs:1-7`) and fights it with shortest-
   span axis selection + anchors + 50% speed + full fan + 0.85 flow + 2-pass
   cooling strides. Wave (reordered deposition), tent (center jot lift), and
   arch (parabolic camber) all claim to change the *cooled shape*, not the XY
   travel. Travel cannot confirm or refute that claim.
3. **Acceptance needs three independent axes:**
   - **Sag** — did the strand hold its Z after cool (gravity + cooling +
     vibration), not where the nozzle went?
   - **Dimensional conformance** — did the held strand land inside the outer-wall
     tolerance band (no phantom over-void fill, no dimensional blowout)?
   - **Time** — did the quality gain cost more than ~15% print time? A 2% sag
     win at 2× time is a reject.
4. **Therefore: no wave/tent/arch wiring until a sag+dim+time rig passes.**
   This file is that rig design (Q10). It reuses existing audit surfaces only;
   no new code is proposed here.

## Rig sketch (no code changes, no heavy benchy slices)

Goal: compare **same span × three geometries** — straight (control) vs V-tent
vs shallow arch — and score each on sag + dimension + time.

### A. Test pieces (pick one tier; do not run benchy)

- **Tier 1 — existing fast fixtures (preferred, cheapest):**
  `tests/fixtures/generated/overhang_test.stl` (known: 9 spans / 60.335 mm on
  one layer) and `tests/fixtures/generated/bridge_test.stl` (currently 0 spans
  under current detection — documents the no-signal case; re-check after any
  future detection change).
- **Tier 2 — synthetic gaps (if fixtures under-discriminate):**
  two-pillar gap plates at **5 / 10 / 20 mm** span, same pillar footprint as the
  `bridging.rs` unit test (rect pillars + continuous roof), sliced at the same
  0.40 mm width / 0.20 mm height used in `test_bridge_lines_emission_and_anchors`.
  5 mm = should-pass control; 10 mm = Q9-scale; 20 mm = stress (L⁴ ⇒ ~16× the
  10 mm sag driver).

### B. Three arms per span (geometry only, all else pinned)

| Arm | Path | Z profile | Pinned bridge params |
|---|---|---|---|
| S (straight, control) | current `BridgingPass` output, `"Bridge::Line"` | flat `z_mm` | flow 0.85, anchor 1.5 mm, 50% speed, fan 255, stride-2 two-pass |
| T (V-tent) | same XY anchors, center jot per `TentSpec` (e.g. dia 0.3 mm, lift 200 µm, apex_t 0.5) | V peak at apex | same params; tent jot is the ONLY delta |
| A (arch) | same XY anchors, `arch_point(t, z0, rise)` parabola, `ArchSpec` with `rise/span ≤ 0.10` (e.g. span 10 mm → rise ≤ 1.0 mm; span 20 mm → rise ≤ 2.0 mm) | smooth camber, endpoints at `z0` | same params; camber is the ONLY delta |

Rules: same span, same anchors, same cooling/speed/flow; one variable at a time.
F3/F4 validity gates (`TentSpec::valid`, `ArchSpec::valid`) are entry criteria —
invalid spec ⇒ rig run is void.

### C. Measurement (existing audit surfaces only — read their `--help`/headers)

1. **Sag after cool (primary):**
   - Slice each arm, let cool (physical print) or cool-step (sim), then re-audit
     the bridge layer.
   - `layer_proof_audit` (`crates/vectra-cli/examples/layer_proof_audit.rs`):
     per-layer `miss_frac / phantom_frac / double_frac` grid certificates
     (covered ≥ 1, double-covered ≥ 2; phantom-only audit over void). Bridge
     strands that sag out of their layer envelope show up as **phantom** (material
     where solid was planned but cover moved) and loss of **double** on the
     intended layer. Report `phantom_frac` + `double_frac` on the bridge layer
     per arm; sag_mm itself comes from cooled-shape metrology (caliper / scan /
     thermal+gravity sim — outside this repo), with the proof fractions as the
     in-repo corroboration.
2. **Dimensional conformance (gate):**
   - `dimension_audit` (`crates/vectra-cli/examples/dimension_audit.rs`):
     per outer-wall vertex signed distance `s` vs mesh silhouette; target
     `0.0 = centerline w/2 inside` (i.e. score `s + w/2` on bridge beads, where
     `w` = the thinned `bridge_width = 0.85·w_nominal`). Report mean/std/p50/p95
     over bridge-bead vertices per arm. Drift out of tol ⇒ fail regardless of sag.
3. **Time (cost cap):**
   - `PrintEstimator` (`crates/tessera-export/src/estimator.rs`,
     Flashforge AD5M PLA defaults) per arm: total `time_s` and bridge-layer
     `time_s`. Travel deltas from `wave_bridge_audit` (Q9 method) feed the
     estimator; the accept criterion is on estimated time, not raw travel.

### D. Procedure (checklist)

1. Slice span L ∈ {5, 10, 20 mm} (or fixture bridge layer) × arms {S, T, A} with
   all bridge params pinned (flow 0.85 / anchor 1.5 / 50% / 255 / stride-2).
2. Record per-arm `wave_bridge_audit`-style travel (spans, bridge length, raster
   vs wave travel) for traceability to Q9.
3. Cool, then measure `sag_mm` (max downward deviation of strand centerline from
   intended `z_mm` / `arch_point` profile) + `layer_proof_audit` phantom/double
   on the bridge layer + `dimension_audit` s+w/2 stats on bridge beads +
   `PrintEstimator` time.
4. Fill one row per (span, arm) in the table below. Minimum N: 3 repeats per cell
   before any accept claim (variability kills single-run sag claims).

## Metrics table template (copy-paste per run)

| span_mm | arm (S/T/A) | rise_mm (0 for S; lift→mm for T; rise for A) | sag_mm (mean ± std, n=3) | phantom_frac | double_frac | dim_mean (s+w/2, mm) | dim_p95 (mm) | time_s (total / bridge-layer) | travel_mm (raster/wave) | notes |
|---|---|---|---|---|---|---|---|---|---|---|
| 5 | S | 0 |  |  |  |  |  |  /  |  /  | control |
| 5 | T |  |  |  |  |  |  |  /  |  /  | jot dia/lift/apex: |
| 5 | A |  |  |  |  |  |  |  /  |  /  | rise/span = |
| 10 | S | 0 |  |  |  |  |  |  /  |  /  | Q9-scale |
| 10 | T |  |  |  |  |  |  |  /  |  /  | jot dia/lift/apex: |
| 10 | A |  |  |  |  |  |  |  /  |  /  | rise/span = |
| 20 | S | 0 |  |  |  |  |  |  /  |  /  | stress |
| 20 | T |  |  |  |  |  |  |  /  |  /  | jot dia/lift/apex: |
| 20 | A |  |  |  |  |  |  |  /  |  /  | rise/span = |

Derived columns for the verdict: `sag_delta_% = 100·(sag_S − sag_arm)/sag_S`
per span; `dim_within_tol? (Y/N)`; `time_delta_% = 100·(time_arm − time_S)/time_S`.

## Accept thresholds proposal (arch; tent analogous)

**Accept arch (or tent) for a span class ONLY IF all three hold (n ≥ 3 each):**

1. **Sag win > 20%:** `sag_delta_% > 20` vs straight control at the same span
   (mean over repeats; no overlap of ±1 std bands). Rationale: below ~20% the
   win is within cool/scan noise and not worth the complexity. Must replicate at
   10 mm before 20 mm counts.
2. **Dimension within tol:** `dimension_audit` bridge-bead `dim_mean (s+w/2)`
   and `dim_p95` inside the project outer-wall tol band (same band that gates
   normal walls; target 0.0 = centerline w/2 inside — proposal: mean within
   ±0.05 mm, p95 within ±0.10 mm; tighten if the project's wall tol is tighter).
   ANY arm that trades sag for dimensional blowout or phantom-fill over the void
   FAILS even with a sag win.
3. **Time cost < +15%:** `PrintEstimator` total `time_s` delta < +15% vs straight
   at the same span (bridge-layer time reported for diagnosis). A bigger win may
   justify a waiver only with a second >40% sag win + dim clean — document as an
   exception, not the rule.

Defaults: **REJECT** on (a) any single-repeat N, (b) `bridge_test.stl`-style
zero-span runs (no signal ⇒ no accept), (c) invalid `TentSpec`/`ArchSpec`
(rise/span > 10% voids the arch cell), (d) travel-only evidence (Q9 already shows
why that is insufficient: raster wins travel 6.186 vs 34.257 mm and still proves
nothing about sag).

## What Q10 does NOT do (scope fence)

- No changes to `bridging.rs`, `bridge_futures.rs`, pipeline wiring, examples, or
  fixtures. No benchy slices. This file is the entire change.
- No acceptance of wave ordering on travel: wave's +28 mm Q9 penalty can only be
  overcome by a measured sag win under this rig, not by argument.
- Next step after a rig pass (not this file): wire the winning arm behind a
  proof gate + default-off flag with the gate evidence cited per
  `docs/development/CLAIMS_LEDGER.md` append-only rules.
