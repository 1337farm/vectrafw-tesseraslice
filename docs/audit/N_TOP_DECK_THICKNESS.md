# N_top vs Deck Thickness — triage (read-only, no benchy run)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Method: code + audit-doc reads only. No code modified, no benchy sliced/re-run.
All numbers below are quoted from the cited files, not re-measured.

## 1. Gate ranges (source of truth)

`crates/tessera-slicer/src/solid_layers.rs`, `SolidRegionClassifier::kind_at`:

- Gate 1 — direct exposed top surface (`:392-394`): `is_top_surface =
  solid_layers_top > 0 && !above.is_empty() && !above[0].contains_solid(pt)`.
  `above[0]` is layer **i+1** (k=0). Air at i+1 → `TopSurface`.
- Gate 2 — multi-layer roof lookahead (`:396-404`): `(1..self.solid_layers_top).any(|k|
  k < self.above.len() && !self.above[k].contains_solid(pt))`.
  With `N_top=4`: **k ∈ {1,2,3}** → layers **i+2, i+3, i+4**. Air found → `SolidTop`.
- Combined roof reach with N_top=4: air at i+1..i+4 classifies layer i solid.
  **Max lookahead = i+4.** A 5th layer down (air at i+5, k=5) is out of reach
  (`5 ∉ 1..4`, and gate 1 only covers k=0).
- Gate 3 — floor lookbehind (`:406-413`): `needs_bottom = is_bottom_zone ||
  (0..solid_layers_bottom).any(k => below[k] empty || !contains_solid)`.
  `is_bottom_zone = layer_index < solid_layers_bottom` (`:375`).
  `contains_solid` (`:310-323`) is contour-depth parity: inside hull outer
  contour with no void contour = depth 1 (odd) = "solid", even where the
  interior is physically sparse infill or open volume.

`crates/tessera-slicer/src/intent_solver.rs:467`:
`solid_layers_top = (4 + (w.quality * 2.0) as u8).max(4)` — floor of 4.
The benchy audit profile ran with `solid_top=4 solid_bottom=3`
(`BENCHY_DECK_ROLES.md:15`, `BENCHY_DECK_AFTER_FIX.md:66`), so N_top=4,
N_bottom=3 in all quoted numbers.

## 2. Deck span and per-layer reachability

Deck span (from `docs/audit/BENCHY_DECK_ROLES.md:19-27`): layers **41–45
= 5 layers**, z 9.576–10.488, layer_h 0.228. L45 is the deck top
(perimeter collapses 1:208→67 on L45 — cabin walls take over), so the
first air layer above the deck interior is **46** (cabin/cockpit void;
`contains_solid` parity subtracts the void, `:304-308`). Below the deck
(L40 and down) is hull geometry: non-empty planes whose outer contour
covers deck xy at odd depth → `contains_solid(pt) == true` → reads
"solid" to gate 3 despite the volume being sparse/air interior.

Per-layer table (nearest-air-above = 46 for deck-interior points;
k needed = 46 − (i+1)):

| layer | nearest air above | k needed | gate 1 (k=0)? | gate 2 (k∈1..3)? | floor? (N_bot=3, bottom zone = idx<3) | reachable? |
|------:|------------------:|---------:|:-------------:|:-----------------:|:-------------------------------------:|:----------:|
| 41 | 46 | 4 | n (air at 42, solid deck) | n (4 ∉ 1..4) | n — idx 41 ≫ 3; below L40/39/38 hull contours cover pt (odd depth) → `needs_bottom` false | **NO — sparse (structural)** |
| 42 | 46 | 3 | n | **y** (k=3) → SolidTop | — (roof suffices) | yes |
| 43 | 46 | 2 | n | **y** (k=2) → SolidTop | — | yes |
| 44 | 46 | 1 | n | **y** (k=1) → SolidTop | — | yes |
| 45 | 46 | 0 | **y** → TopSurface | — | — | yes |

So with N_top=4 the roof covers exactly the 4 layers below air (42–45);
**layer 41 needs air at i+5 = 46 (k=4), one past max lookahead i+4.**
Floor logic cannot rescue it: `is_bottom_zone` is false (41 ≥ 3) and the
below-stack reads contour-solid (hull shell present, no void contour), so
`needs_bottom` is false. L41 is structurally unable to be solid under the
current gates — no reachable air in either direction.

## 3. Observed numbers vs reachability (quotes, no re-slice)

- Baseline (`BENCHY_DECK_ROLES.md:29-35`): deck role4_frac 0.8073 aggregate;
  L41 n3=0 (DS=n/a), L42–44 role4 0.81–0.92, L45 0.7061.
- After fix (`BENCHY_DECK_AFTER_FIX.md:45-51`): L41 0.7061, L42 0.5156,
  L43 0.4714, L44 0.6172, L45 0.6624; deck DS ok 0/5; global DS FAIL 96→125.
- Mismatch: L42–45 are **within** roof reach (k=0..3) yet still print
  ~47–66% infill (role 4) with skin (role 3) only 74–93 mm vs infill
  66–155 mm. Only L41's failure is explained by N_top reach. The L42–45
  failure is a **second, independent defect**: the air-at-46 signal is not
  reaching the bead-role path for those layers (candidates: `above[]`
  under-populated/misaligned at the deck→cabin transition, empties
  filtered shifting k — cf. the `:389-390` warning — or the scanline pass
  diverging from `kind_at`). Raising N_top alone cannot fix layers that
  already lie inside its window.

## 4. Verdict

**N_top=4 is necessary-but-insufficient for the 5-thick benchy deck.**
It structurally excludes exactly the bottom deck layer (L41 needs k=4 >
max k=3; floor logic blind because hull contours read depth-solid), so
N_top ≥ 5 is *required* for full-deck solidity — but the after-fix data
(L42–45 reachable yet still 0.47–0.66 role4) prove a second defect
downstream of the gate ranges, so bumping N_top without finding the
signal loss will leave 4 of 5 deck layers failing.

## 5. Options (no recommendation executed — triage only)

1. **Raise N_top to 5** (or `max(5)` floor in the `:467` formula): fixes L41
   reachability (k=4 ∈ 1..5). Cheap, principled (5 solid top layers over a
   5-thick deck). Insufficient alone per §3 — must be paired with §3's
   signal-loss fix, else L42–45 stay sparse.
2. **Floor-assist for deck-over-void**: make gate 3 see through contour-solid
   hull below (e.g. treat below-stack that is itself sparse-infill interior,
   not solid shell, as air for `needs_bottom`). Rescues L41 from below
   without touching N_top; harder to scope (needs a "physically solid"
   predicate distinct from contour parity).
3. **Accept bottom-deck sparse + solid top 4**: declare L41 bridge/infill
   over hull interior as intended ("supportless, fast prototype"), solid
   cap = L42–45. Zero code, but cements a sag-prone deck underside and —
   per §3 — still requires fixing L42–45 first, since today even the cap
   layers print majority-infill.

## Files read (exact)

- `crates/tessera-slicer/src/solid_layers.rs:275-323` (`LayerCoverage`,
  `contains_solid` parity), `:349-424` (`kind_at` gates 1–3, `is_bottom_zone`)
- `crates/tessera-slicer/src/intent_solver.rs:467` (`solid_layers_top` formula)
- `docs/audit/BENCHY_DECK_ROLES.md` (deck span 41–45 = 5 layers, baseline numbers)
- `docs/audit/BENCHY_DECK_AFTER_FIX.md` (after-fix role4 0.47–0.71, DS 0/5, global FAIL 96→125)
