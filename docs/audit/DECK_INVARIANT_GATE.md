# Deck Solid Invariant Gate — spec (no code changed)

- **Status**: spec only. Read-only session: no slicing code modified, no heavy
  benchy slice run. One new file (this one); nothing else touched.
- **Ledger**: `docs/development/CLAIMS_LEDGER.md:465ff` (CLAIM-030 OW invariant),
  `:582-589` (BROKEN-004 deck has no solid layers + stray solid-infill specks),
  CLAIM-033 (`VECTRA_FULL_LAYER_BEADS=1`), CLAIM-036 (`audit_segments_vs_mesh`),
  CLAIM-066 (`layer_proof_audit` tool).
- **Sources**: `docs/audit/BROKEN-004_TRIAGE.md`, `docs/audit/BROKEN-004_FIX_PLAN.md`,
  `crates/vectra-cli/examples/audit_print.rs`,
  `crates/vectra-cli/examples/dump_layer.rs`,
  `crates/vectra-cli/examples/audit_layer.rs`,
  `crates/vectra-cli/examples/layer_proof_audit.rs`,
  role-code mapping `crates/tessera-slicer/src/mesh_slicer.rs:854-888`
  (duplicated `:1283-1317`), doc table
  `crates/tessera-export/src/vir_container.rs:36-40`.
- **Deck layer reference**: `docs/audit/FINAL_AUDIT_SUMMARY.md:79` —
  deck repro targets benchy layers **41–45** of `tests/fixtures/3d_benchy.stl`.

## 1. Invariant definition

For every layer the classifier marks **solid** — model-global
`is_top_layer` / `is_bottom_layer` (`pipeline.rs:1656-1658`) **or** geometric
roof/floor via `SolidRegionClassifier::kind_at`
(`solid_layers.rs:357-395`, `TopSurface` / `SolidTop` / `SolidBottom`) —
the infill-region bead population must satisfy:

1. **Role 3 ≈ 100 %.** `Skin::*/Infill::Solid/Ironing::* → reserved_pad 3`
   (`mesh_slicer.rs:864-868`; doc table `vir_container.rs:39`) must dominate
   the infill-region beads (walls excluded from the denominator — see §2).
2. **Role 4 ≈ 0.** `Infill::*` (sparse: `Sparse/Grid/Gyroid/…`) →
   `reserved_pad 4` (`mesh_slicer.rs:869-870`; `vir_container.rs:40`) must be
   ~absent on solid layers.
3. **No isolated specks, either direction.**
   - **E1**: isolated role-3 speck(s) inside a sparse field (skin-scanline
     false positive at a region edge; `combine_skin_and_sparse_infill`
     union survives — TRIAGE §2 tree branch E1).
   - **E2**: role-4 line crossing a solid field (mask failure —
     `mask_solid_regions` failed to clip a sparse bead — TRIAGE branch E2).
   Both fail the gate with a per-layer report, even if the aggregate
   fractions look fine.
4. **Deck scope.** Benchy deck layers **41–45** must satisfy 1–3. These layers
   are mid-model (`is_top_layer == false` there — the model-global gate never
   fires), so they exercise the geometric `enable_solid_skin_detection` branch
   (`pipeline.rs:1692-1743`), not the unconditional full-solid path. The deck
   is the BROKEN-004 verdict set; model-global top/bottom layers are the
   CLAIM-030 regression guard.

Non-goals: this gate does **not** re-check the CLAIM-030 outer-wall invariant
(role 1 ≥ 90 % of depth-even perimeter, `audit_print.rs:185-203`) — that gate
already exists and stays as-is. This gate is its infill-region complement.

## 2. Measurement method (existing tools only, no new code)

Role codes in `audit_print` output are `pkt.reserved_pad`
(`audit_print.rs:170`): `3 = skin/solid`, `4 = sparse infill` per the mapping
above. All three tools self-set `VECTRA_FULL_LAYER_BEADS=1`
(`audit_layer.rs:21`, `dump_layer.rs:8`, `layer_proof_audit.rs:112`), so middle
deck layers are present; quote the env var explicitly anyway per CLAIM-033
convention. No tool is modified — the gate reads their existing output.

### 2a. `audit_print` — per-layer role strings (screening)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl
```

- Each stdout line is
  `layer z area dep_area coverage ext_mm travel_mm roles(code:len_mm) ow`
  (`audit_print.rs:204-215`); `roles` maps code → arc length in mm
  (arc via 8× `eval_position` samples, `:133-148`).
- **Current logic (important): there is NO role-3 vs role-4 check in
  `audit_print` today.** The only assertion is the outer-wall one:
  on solid top/bottom layers role-1 length ≥ 90 % of summed depth-even
  perimeter, else `OW=FAIL` + `exit(1)` (`audit_print.rs:185-203,230-236`).
  Role grep confirms: the file touches `reserved_pad` only at lines
  129/170/173 (aggregate + width stats), with no `3`/`4` predicate.
  The deck invariant below is therefore a **new** gate to add, modelled on
  the OW gate's `exit(1)` pattern — not an existing check to quote.
- Screening read: on deck layers 41–45, the `roles` column must show code-3
  length dominant and code-4 ≈ 0. Lengths (not counts) are the fraction
  inputs here; bead-count fractions come from `dump_layer` (§2b).

### 2b. `dump_layer` — per-role bead counts (verdict fractions)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
for L in 41 42 43 44 45; do
  VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example dump_layer -- tests/fixtures/3d_benchy.stl $L > /tmp/opencode/deck_layer_${L}.tsv 2> /tmp/opencode/deck_layer_${L}.profile.log
done
```

- stderr prints a per-layer `role_tag → count` histogram plus the profile line
  (`solid_top=… solid_bottom=…`, `dump_layer.rs:18-27,36-41`) — the profile
  line pins TRIAGE decision-tree gates A/B (detection on, `N_top ≥ 4`).
- stdout TSV columns are `index role_tag is_closed_loop n_vertices points…`
  (`dump_layer.rs:52-59`); column 2 is the **string** role tag
  (`Skin::SolidTop` / `Skin::TopSurface` / `Infill::Sparse` / `Infill::Gyroid` /
  `Perimeter::*` / …), not the numeric code. Map strings → codes with
  `mesh_slicer.rs:854-888` (`Skin::*`/`Infill::Solid` → 3, `Infill::*` → 4).
- Verdict fractions per layer (walls excluded from the denominator):
  - `n3` = beads with role-tag prefix `Skin::` / `Infill::Solid` / `Ironing::`
  - `n4` = beads with prefix `Infill::` minus the `Infill::Solid*` subset
  - `denom = n3 + n4` (outer/inner walls `Perimeter::*`, bridges, support,
    adhesion excluded — the invariant is about the *infill region*)
  - `role4_frac = n4 / denom` (guard `denom == 0` → vacuous pass, log it;
    an empty infill region on a solid layer is itself suspicious but is a
    separate `miss` signal, see §2c).
  - Length-weighted cross-check: compare against the `audit_print` `3:`/`4:`
    lengths for the same layer; count-fraction and length-fraction must agree
    in direction (a disagreement flags a width anomaly, not a gate pass).
- Speck direction (E1 vs E2, TRIAGE §2): the role of the *isolated* beads
  decides — role-3 speck in a role-4 field = E1 (skin-side false positive);
  role-4 line crossing a role-3 field = E2 (mask failure). `dump_layer` TSV +
  `audit_layer` void map (§2c of `audit_layer`) jointly attribute it; see §3
  for the count rule.

### 2c. `audit_layer` + `layer_proof_audit` — geometric cross-checks (no voids, no gaps)

`audit_layer` (2D parity, per role):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
for L in 41 42 43 44 45; do
  VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_layer -- tests/fixtures/3d_benchy.stl $L | tail -n 25
done
```

- Reports per-`role_tag` `in_void` (even-depth parity) and `outside_hull`
  (inside no depth-0 contour) midpoint counts (`audit_layer.rs:124-189`),
  with a 0.05 mm boundary guard (`:141-147`) and all-depth-0-contour hull
  test (CLAIM-034, `:101-122`). On solid deck layers both maps must be clean
  for model roles; any `in_void` on 41–45 corroborates a speck/line verdict
  from §2b rather than replacing it.

`layer_proof_audit` (Q4+Q7 coverage certificate, per layer):

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cargo run --release -p vectra-cli --example layer_proof_audit -- tests/fixtures/3d_benchy.stl /tmp/opencode/deck_proof.json
```

- Per-layer 0.10 mm probe grid (capped 400×400), solid = even-odd parity at
  bead-mid plane, covered = inside any `±w_eff/2` bead envelope
  (`half = (w_a+w_b)/4` per segment via 2 mm spatial hash), double = in ≥ 2
  envelopes; reduces to `miss_frac / phantom_frac / double_frac` via
  `grid_audit`, emitted as `LayerProof` JSON (`layer_proof_audit.rs:1-24,
  265-328`). (TRIAGE §3's "no `layer_proof_audit` tool exists" note is stale:
  the tool has since landed as CLAIM-066 — use it, not the
  `audit_segments_vs_mesh` substitution, for the coverage half of this gate.
  `audit_segments_vs_mesh` remains the 3D protrusion detector for BROKEN-005
  and is out of scope here.)
- Deck read: `miss_frac` ≈ 0 (solid region fully covered — a sparse deck
  reads as high miss), `double_frac` low (overlapped solid patches read as
  high double). These corroborate the role fractions; they do not replace
  the `role4_frac` verdict because a wrong-pattern-but-covered deck can still
  pass coverage while failing the role invariant.

## 3. Thresholds (proposal)

| Metric | Threshold | Rationale |
|---|---|---|
| `role4_frac = n4 / (n3+n4)` per deck layer (41–45) | **< 0.02** | Allows ≤ 2 % sparse beads (clipped fragments at region edges); a genuinely sparse deck reads ~1.0, a speckled solid deck reads 0.05–0.30 — both fail with margin. Length-weighted fraction from `audit_print` must agree in direction. |
| Isolated-speck count per deck layer | **0** | Any E1 speck (role-3 island fully surrounded by role-4 field or void) or E2 crossing (role-4 bead crossing a role-3 field) fails. Isolation = no same-role bead envelope within one bead width; count from `dump_layer` TSV geometry, corroborated by `audit_layer` `in_void` and `layer_proof_audit` `phantom_frac` on the same layer. Zero tolerance: specks are the user-visible defect (BROKEN-004 second half). |
| `miss_frac` per deck layer (`layer_proof_audit`) | **< 0.02** (advisory until calibrated) | Catches sparse-instead-of-solid decks geometrically. Advisory because the grid (0.10 mm, capped) has not yet been calibrated against the benchy deck; promote to hard fail only after the first measured deck run files numbers. |
| `double_frac` per deck layer | report-only | Overlap signal for the E1/E2 merge path; no threshold proposed until measured. |

Open calibration items (for the implementing session, not this spec): confirm
`denom == 0` never occurs on 41–45; confirm count-fraction vs length-fraction
agreement on the cube control; file the first measured deck table before
tightening `miss_frac` from advisory to hard.

## 4. Gate placement (warn vs exit 1, fast vs nightly)

Follow the CLAIM-030 OW-gate pattern (`OW=FAIL` → stderr + `exit(1)`,
`audit_print.rs:230-236`) but stage it, because BROKEN-004 is still CLAIMED
(broken) — a hard benchy-deck `exit(1)` today would red the gate by design.

- **Fast gate (< 10 s, blocks; `exit(1)` on FAIL).** Unit contract +
  cube control, no benchy slice:
  1. `cargo test test_pipeline_solid_skin_detection_cross_layer -p tessera-slicer`
     (Option-B fallback unchanged: L0 `Skin::SolidBottom`, L5 sparse,
     L9 solid — FIX_PLAN §2b/§4 step 1).
  2. `audit_print` on `calibration_cube.stl` (existing OW `exit(1)` gate;
     cube has no mid-model deck, so it guards the fix against breaking normal
     solid top/bottom).
  3. (New, cheap) `dump_layer` role-fraction check on 2–3 cube solid layers
     (`role4_frac < 0.02`, speck count 0) — seconds, same profile path.
- **Nightly / on-demand gate (benchy deck 41–45, release profile).**
  Full `audit_print` + `dump_layer` × 5 + `audit_layer` × 5 +
  `layer_proof_audit` benchy run; verdict = §3 table per layer with the
  per-layer report. Placement:
  - **Until the BROKEN-004 fix lands and is verified: WARN-only**
    (print `DECK-SOLID: FAIL layer <L> role4_frac=… specks=…` to stderr,
    exit 0). Rationale: the defect is confirmed present; failing the nightly
    gate now adds no information and blocks unrelated work.
  - **After the fix session files measured deck numbers meeting §3:
    promote to `exit(1)`**, same as the OW gate. The promotion criterion is
    a ledger addendum with the deck table (role fractions + speck counts +
    `miss/double` per layer 41–45), not a code review alone.
- **Where the check lives (proposal, not implemented).** Cheapest consistent
  home is `audit_print`: it already iterates all layers with full role data
  and owns an `exit(1)` invariant precedent — add a `DS=` column + summary
  line next to `OW=`, reusing the §2b denominator (walls excluded). Keep
  `dump_layer`/`audit_layer`/`layer_proof_audit` as the diagnostic trio that
  produces the numbers; do not duplicate thresholds in four places.

## 5. Handoff to the implementing session

1. Run FIX_PLAN §4 steps 1–2 first (unit + cube, fast) to pin the baseline.
2. Run the §2a–2c deck commands (release, one session) and file the first
   measured table: per layer 41–45 `n3 / n4 / role4_frac / speck count (+E1/E2
   side) / in_void / outside_hull / miss / phantom / double` + stderr profile
   lines (`solid_top`, detection on).
3. Implement the `audit_print` `DS=` check with the §3 thresholds; keep it
   WARN-only until the table passes, then flip to `exit(1)` with a ledger
   addendum (append-only — never edit existing CLAIM entries).
4. Do not touch `default_above` fallback semantics, the `lib.rs:803-836`
   two-pass stack fill, or the full-contour skin-wall source
   (`pipeline.rs:1334-1366,1756-1772`) as part of this gate — FIX_PLAN §2b–2c
   constraints apply; any wall-source change re-opens 308becc and must
   re-pass the CLAIM-030 OW gate.
