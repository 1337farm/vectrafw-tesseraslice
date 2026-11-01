# Q4 Cube Miss/Double Triage — miss 0.313 / double 0.198 / phantom 0

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Scope: READ-ONLY triage. No code modified. No benchy run. No commands executed — commands below are quoted only.

## 0. Inputs pinned

- Method (exact, from `docs/audit/Q4_CUBE_PROOF.md:9-13`):
  ```bash
  cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_layerproof.json
  ```
- Observed (`docs/audit/Q4_CUBE_PROOF.md:20-22,31-36,42`):
  - `layers=43 skipped_empty=0 census_mode=0`
  - `mean miss=0.3130 phantom=0.0000 double=0.1984 max_miss=0.5130 at layer 3`
  - JSON head (`Q4_CUBE_PROOF.md:27`): L0 `miss=0.0782 double=0.3417`, L1 `0.1404/0.3377`, L2 `0.1015/0.3273`, L3 `0.5130/0.1636`; max double `0.4008 @ layer 41`.
  - Verdict: **FAIL** — PASS requires miss/phantom/double all 0 on cube.
- Audit under triage:
  - `crates/vectra-cli/examples/layer_proof_audit.rs` — grid `0.10 mm`, cap `400×400`, `half=(w_a+w_b)/4`, `2 mm` hash, `grid_audit`.
  - `crates/tessera-export/src/layer_cert.rs` — `bead_envelope_covers`, `grid_audit`.
  - Reference doc: `docs/audit/Q4_CUBE_PROOF.md`.

## 1. How the numbers are built (so causes pin to code, not vibes)

- Solid mask: even-odd parity over re-sliced contours at layer-mid (`layer_proof_audit.rs:293-306`, `depth % 2 == 1` at `:306`).
- Covered mask: `SegGrid::cover_count` saturating at 2 (`layer_proof_audit.rs:93-107`), calling `bead_envelope_covers` (`:99`, `:307-311`).
- Reduction (`layer_proof_audit.rs:318` → `layer_cert.rs:64-111`):
  - `miss = (solid && !covered) / solid` (`layer_cert.rs:88-92,107`),
  - `phantom = (!solid && covered) / n` (`layer_cert.rs:96-98,108`),
  - `double = (solid && double_covered) / solid` (`layer_cert.rs:93-95,109`).
- Key interpretive fact: `phantom` normalises over **all** samples `n`, while `miss`/`double` normalise over **solid** samples only (`layer_cert.rs:101-109`). `phantom=0.0000` exactly over 43 layers therefore means **zero** void samples were envelope-covered — a strong constraint.

## 2. Three candidate causes

### C1 — Grid sampling vs 0.42 mm walls + 0.10 mm step aliasing

Pins:

- `crates/vectra-cli/examples/layer_proof_audit.rs:37` — `const GRID_STEP_MM: f64 = 0.10;`
- `crates/vectra-cli/examples/layer_proof_audit.rs:39` — `const MAX_SAMPLES_PER_AXIS: usize = 400;`
- `crates/vectra-cli/examples/layer_proof_audit.rs:41` — `const SKIN_WIDTH_MM: f64 = 0.42;` (census skin width; nominal wall scale)
- `crates/vectra-cli/examples/layer_proof_audit.rs:235-245` — `step` init + `400×400` cap fallback that coarsens `step` beyond 0.10 mm on large sections
- `crates/vectra-cli/examples/layer_proof_audit.rs:289-292` — sample centres at `min + (i+0.5)*step` (half-pixel offset, no jitter/supersample)
- `crates/vectra-cli/examples/layer_proof_audit.rs:286-316` — full probe loop; parity skip via `contour_bboxes` at `:295-301`
- `crates/tessera-export/src/layer_cert.rs:64-111` — `grid_audit` fractions as defined above

Mechanism:

- A 0.42 mm wall holds only ~4.2 probe cells at 0.10 mm. One half-cell phase shift at either wall edge flips ~12% of the wall's solid samples between miss and covered.
- Two edges × half-pixel offset + capsule-vs-rectangle edge curvature (see C2) easily aliases to 10–30% miss without any wall actually missing.
- The `400`-cap path (`:239-245`) is not hit on the 20 mm cube at 0.10 mm (~200 samples/axis), so cube L3 is pure 0.10 mm behaviour — cap is a confounder only for benchy-scale sections.
- Grid aliasing alone **amplifies** edge disagreement but does not **create** double coverage (double needs two envelopes over one solid sample; step size cannot invent a second envelope). So C1 predicts miss↔step sensitivity with double roughly flat.

Why it fits / misfits:

- Fits steady high miss on straight walls (sampling phase error is layer-independent).
- Misfits as sole cause: pure edge aliasing should spill about as often outward (`phantom>0` at wall-adjacent void samples) as inward (`miss>0`), yet `phantom=0.0000` on all 43 layers. That asymmetry points to envelopes systematically **narrow**, not to symmetric sampling jitter (feeds C2).

### C2 — Envelope half-width definition: quarter-sum `(w_a+w_b)/4` vs half-max

Pins:

- `crates/vectra-cli/examples/layer_proof_audit.rs:13-16` — doc: `half_width = avg bead width / 2 per segment (width sampled at the segment midpoint average only)`
- `crates/vectra-cli/examples/layer_proof_audit.rs:263-264` — comment: `half_width = avg bead width / 2, the width sampled at the segment midpoint average only`
- `crates/vectra-cli/examples/layer_proof_audit.rs:275-281` — segment build; `:280` is the definition: `hw: 0.25 * (a.width_mm + b.width_mm)`
- `crates/vectra-cli/examples/layer_proof_audit.rs:72-73` — hash pad `s.hw` (`pad = s.hw.max(0.0) + 1e-9`), so `hw` also sets lookup reach
- `crates/vectra-cli/examples/layer_proof_audit.rs:99` — `bead_envelope_covers(px, py, s.ax, s.ay, s.bx, s.by, s.hw)` predicate call
- `crates/tessera-export/src/layer_cert.rs:113-163` — predicate; `:129` `tol = half_width + 1e-9`; `:135-160` clamped projection `t∈[0,1]`; `:161-162` `dist <= tol` capsule test
- `crates/tessera-export/src/layer_cert.rs:140-143` — degenerate `a==b` → point probe (corner discs are points, not round caps beyond `hw`)

Mechanism:

- `0.25*(w_a+w_b)` ≡ `avg/2` exactly on the segment, but it is a **capsule of constant radius** per segment. It ignores (a) intra-segment width taper beyond endpoint average, (b) corner bulge/overlap where polylines joint, (c) intentional perimeter↔infill overlap vs air-gap design intent, (d) rectangular extrusion cross-section vs round capsule (capsule under-covers rectangle corners by design).
- Under-cover at every inter-bead seam → systematic `solid && !covered` → high **miss**.
- Simultaneously, where the slicer *does* overlap beads (perimeter-perimeter joints, infill tie-in), the same capsule test counts the overlap zone twice → high **double** on the *same layers*. One narrow-capsule model thus produces **both** symptoms at once.
- `phantom=0` follows naturally: narrow capsules hug centrelines and never reach `!solid` void samples, even at wall outer faces (outer-face deficit reads as miss, not phantom).
- Discriminator: `half-max = max(w_a,w_b)/2` widens tapered segments by `|w_a−w_b|/4` relative to quarter-sum; a nominal-width capsule (`0.42/2=0.21`) widens/narrows everything uniformly. Quarter-sum→half-max should trade **miss↓ for double↑** along a predictable curve if C2 is causal.

Why it best fits (see §3):

- Only C2 generates miss+double **together** with phantom pinned at 0 from a single modelling choice. C1 predicts phantom>0 at edges; C3 predicts Z-varying miss, not a 0.31 mean on a straight cube.

### C3 — Parity plane: layer-mid re-slice vs bead-mid (bead-generating slice)

Pins:

- `crates/vectra-cli/examples/layer_proof_audit.rs:8-9` — doc: `re-slices the mesh at the layer mid-plane (z_top − h/2) through one monotonic ActiveSweepPlaneHorizon`
- `crates/vectra-cli/examples/layer_proof_audit.rs:148-155` — `h_mm` from intent profile (`z_top − h/2 exactly as the slicer layered it`)
- `crates/vectra-cli/examples/layer_proof_audit.rs:157-164` — monotonic horizon, layers sorted ascending, never reset
- `crates/vectra-cli/examples/layer_proof_audit.rs:175-179` — `z_mid = z_top − 0.5*h_mm; horizon.advance_and_slice(&triangles, z_mid); stitch_segments_topological_fixed_point`
- `crates/vectra-cli/examples/layer_proof_audit.rs:183-201` — probe bbox from re-sliced contours (falls back to bead extents `:202-219` on empty contour = phantom-only audit over void)
- `crates/vectra-cli/examples/layer_proof_audit.rs:293-306` — even-odd `point_in_polygon_vertices` parity at that `z_mid`
- `crates/vectra-cli/examples/layer_proof_audit.rs:220-233` — vacuous `(0,0,0)` when neither contours nor beads exist

Mechanism:

- Solid truth comes from an **independent re-slice at `z_mid`**, while bead centrelines were generated by the pipeline's own slicing/clipping for the slab `[z_top−h, z_top]`. If walls slope, chamfer, elephant-foot, or the horizon state differs between the two slicings, the parity silhouette and the bead layout disagree by a sub-bead offset: wall-adjacent solid samples read as miss on one side and double on the other.
- On a perfect vertical-wall cube the two planes coincide, so C3 predicts **~0 miss/double** everywhere except first-layer flare / top chamfer layers. The observed L3 spike (`miss=0.5130`, `Q4_CUBE_PROOF.md:27`) could be a C3 flare candidate (L0–L3 are also where `h` differs: `h=0.228` for L0–L3 per JSON head vs `0.2...` after — see `Q4_CUBE_PROOF.md:27-28`), but the **mean** 0.313 across all 43 straight-wall layers cannot be a mid-vs-top plane offset on vertical walls.

Why it misfits as primary for the cube:

- C3 is layer-selective (high where `d(contour)/dz ≠ 0`, ~0 on straight runs). Observed miss is high on **every** layer including mid-cube straight runs, and double peaks at L41 (`0.4008`), the opposite end from the miss peak — a global accounting bias (C2+C1), not a local plane mismatch.
- C3 remains the prime suspect for **benchy** (overhangs, hull curvature), not for the calibration cube. Keep it as the third measurement so cube-vs-benchy can be separated later.

## 3. Which best explains miss 31% + double 20% + phantom 0

**Best explanation: C2 (envelope half-width / capsule model) as primary, amplified by C1 (grid aliasing); C3 rejected as primary for the cube.**

- `phantom=0` rules out void bugs: no stray beads outside solid, no parity inversion, no bbox/hash spill into void (`layer_cert.rs:96-98` would have counted it; `SegGrid` at `layer_proof_audit.rs:66-89` is documented identical-to-brute-force, candidate-set only).
- Missing walls would give miss≫0 with double≈0. Inverted parity would give phantom≫0. Observed **miss+double together (0.313 + 0.198)** with phantom exactly 0 means beads are **present but mis-accounted**: gaps between adjacent narrow capsules read as miss, intentional overlaps read as double, outer-face shortfall reads as miss rather than phantom because capsules never protrude into void.
- C1 alone cannot create double from nothing and should produce symmetric edge spill (phantom>0); the observed asymmetry (miss≫0, phantom=0) is the signature of systematically narrow envelopes (C2), with the 0.10 mm half-pixel grid (C1) quantising the shortfall into the 0.3-magnitude band.
- C3 alone predicts Z-localised error on a vertical cube; the error is global (mean 0.313, every layer >0.07 including L0). L3's 0.513 spike may carry a C3/first-mm component, but it rides on a ~0.2–0.3 floor that C3 cannot supply on straight walls.

Ranking: **C2 > C1 ≫ C3** for the cube. Benchy triage should re-weight C3 upward.

## 4. Three decisive next measurements (QUOTED ONLY — NOT RUN)

No command below was executed. No benchy run. Each quotes the tweak + audit + check that would decide its cause.

### M1 — Vary grid step 0.05 / 0.10 / 0.20 on cube L3 only (decides C1)

Hypothesis: if C1 dominates, L3 `miss` moves strongly with `step`; if C2 dominates, L3 `miss` is ~step-invariant and `double` stays flat.

Quoted tweak (temporary, revert after):

```bash
# in crates/vectra-cli/examples/layer_proof_audit.rs:37, try each in turn (NOT RUN):
# const GRID_STEP_MM: f64 = 0.05;   # fine
# const GRID_STEP_MM: f64 = 0.10;   # baseline (current)
# const GRID_STEP_MM: f64 = 0.20;   # coarse
cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_step_010.json
python3 -c "import json;d=json.load(open('/tmp/cube_step_010.json'));print([x for x in d if x['layer']==3])"
# repeat out=/tmp/cube_step_005.json and /tmp/cube_step_020.json, then:
python3 -c "import json;[print(f,__import__('statistics').mean(x['miss'] for x in json.load(open(f'/tmp/cube_step_{f}.json')))) for f in ['005','010','020']]"
```

Decision rule: miss ∝ step (e.g. Δmiss ≳ 0.10 across 0.05→0.20) ⇒ C1 amplifier confirmed; miss flat within ±0.03 ⇒ C1 is second-order, C2 stands. Expect double flat under C1.

### M2 — Vary half-width definition quarter-sum → half-max → nominal (decides C2)

Hypothesis: if C2 dominates, widening `hw` trades miss↓ for double↑ along a steep curve with phantom lifting off 0 only at the wide end.

Quoted tweaks (one at a time, at `crates/vectra-cli/examples/layer_proof_audit.rs:280`, NOT RUN):

```bash
# baseline (current, quarter-sum == avg/2):
#   hw: 0.25 * (a.width_mm + b.width_mm),
# variant A (half-max, widens tapered segs by |wa-wb|/4):
#   hw: 0.5 * a.width_mm.max(b.width_mm),
# variant B (nominal 0.42mm capsule, uniform):
#   hw: 0.21,
cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_hw_max.json
python3 -c "import json;d=json.load(open('/tmp/cube_hw_max.json'));n=len(d);print(sum(x['miss'] for x in d)/n, sum(x['double'] for x in d)/n, sum(x['phantom'] for x in d)/n)"
# repeat for /tmp/cube_hw_nom.json; tabulate miss/double/phantom means vs baseline 0.3130/0.1984/0.0000
```

Decision rule: miss drops ≥0.10 with double rising ≥0.05 and phantom still ≈0 ⇒ C2 causal (envelope too narrow). No trade (miss flat) ⇒ C2 rejected, look to slicer bead placement, not audit predicate (`layer_cert.rs:120-163` exonerated).

### M3 — Compare layer-mid vs bead-mid silhouette (decides C3)

Hypothesis: if C3 dominates, solid-sample count and miss move with probe `z`; if C2/C1 dominate, they are `z`-invariant on straight cube walls.

Quoted probes (NOT RUN — two complementary checks):

```bash
# check A: re-slice sensitivity — temporarily probe z_top and z_top-h alongside z_mid
# (edit crates/vectra-cli/examples/layer_proof_audit.rs:176 only, NOT RUN):
#   let z_mid = z_top - 0.5 * h_mm;   # baseline
#   let z_mid = z_top - 0.05 * h_mm;   # near-top variant
#   let z_mid = z_top - 0.95 * h_mm;   # near-bottom variant
cargo run -p vectra-cli --example layer_proof_audit -- tests/fixtures/calibration_cube.stl /tmp/cube_zmid.json
python3 -c "import json;d=json.load(open('/tmp/cube_zmid.json'));print([(x['layer'],x['miss'],x['double']) for x in d if x['layer'] in (3,21,41)])"

# check B: independent silhouette via existing 2D audit on straight-run layers (no code change):
cargo run -p vectra-cli --example audit_layer -- tests/fixtures/calibration_cube.stl 21
cargo run -p vectra-cli --example audit_layer -- tests/fixtures/calibration_cube.stl 3
# compare audit_layer contour bbox/area vs layer_proof_audit solid-sample count implied by miss/phantom denominators
```

Decision rule: L21 (straight wall) miss swings with probe `z` ⇒ C3 plane mismatch confirmed; L21 miss flat across `z_mid ± h/2` while L3 alone moves ⇒ C3 explains only the L3 spike, global floor stays C2+C1; both flat ⇒ C3 rejected for cube (retain for benchy overhangs).

## 5. What NOT to conclude yet

- Do not retune `GRID_STEP_MM`, `hw`, or `z_mid` permanently on cube data alone — M1–M3 are diagnostic, not fixes. Any predicate change must also hold `phantom=0` on cube **and** pass benchy `audit_print` / `audit_segments_vs_mesh` (out of scope here, not run).
- Do not blame void handling, hash lookup (`SEG_CELL_MM=2.0`, `layer_proof_audit.rs:43,66-89`), or `grid_audit` denominators (`layer_cert.rs:101-109`): all three predict phantom or NaN artefacts that are absent.

*End of triage — awaiting M1/M2/M3 measurements (quoted above, not run).*
