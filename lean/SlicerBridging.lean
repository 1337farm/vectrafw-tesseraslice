import TesseraSliceSpec

namespace TesseraSliceSpec

/-!
# SlicerBridging — executable contract for the bridge-scan chord lattice

Ground truth: `crates/tessera-slicer/src/bridging.rs`
(`collect_bridge_spans_indexed`). The scan samples each candidate bridge chord
on a lattice to detect solid-to-air transitions via even-odd parity against the
previous layer's contours (Y-band edge index).

CLAIM-304 (design-doc `AUTOPILOT_PLAN_2026-11-12.md` Q5 fallback): the chord
sample step is DOUBLED from `spacing_mm / 2` to `spacing_mm` (keeping the
0.10 mm floor, also doubled). Consequences pinned here:

* `chordSampleStep`: effective step = `max(spacing/2, 0.1 mm) · 2` ≥ 0.2 mm.
* `chordNumSamples`: the lattice has `max(2, ⌊len/step⌋)` samples (Rust
  `(chord_len / sample_step).max(2.0) as usize` truncates toward zero = floor
  for positive values).
* `chordDsBound`: the realized lattice pitch `ds = len / numSamples` is at
  most `len / 2` (the `max 2` floor guarantees the lattice never degenerates).
* `transitionDetectedWithinOneCell`: a true solid-to-air transition strictly
  between two lattice points is detected at the LATER point, so the detected
  position overshoots the truth by strictly less than one cell `ds` per side.
* `spanDetectedEdgesWithinOneCell` + `spanLengthErrorBounded` (CLAIM-307): the
  composed span-level consequence, stated precisely: BOTH detected span edges
  land within one cell to the RIGHT of the true void boundaries, so the
  emitted span is a rightward SHIFT of the true void — its length errs by
  ≤ `ds` upward and < `ds` downward (NOT a pure ≤ 2·ds overestimate; the
  earlier prose bound was loose). The trailing (high-s) edge always extends
  into solid — the conservative, anchor-deeper direction; the leading edge
  may start up to one cell later, inside the void. The sag penalty (δ ∝ L⁴)
  is bounded by the length error (design-doc quality argument).

All units are milli-mm (Int) so every statement kernel-decides; the Rust side
mirrors the formulas in f64 and is pinned by `lean_contract_bridge`.
-/

/-- Effective chord sample step in milli-mm: the design-doc fallback doubles
    the original `spacing/2` (0.10 mm floor) to `spacing` (0.20 mm floor). -/
def chordSampleStep (spacingMilli : Int) : Int :=
  (max (spacingMilli / 2) 100) * 2

/-- Number of parity samples along a chord of `lenMilli` milli-mm:
    Rust `(chord_len / sample_step).max(2.0) as usize` — truncation = floor
    on positives, with the 2-sample floor. -/
def chordNumSamples (lenMilli spacingMilli : Int) : Int :=
  max 2 (lenMilli / chordSampleStep spacingMilli)

/-- Realized lattice pitch: Rust `ds = chord_len / (num_samples as f64)` —
    the Int model floors the quotient (the f64 value differs by < 1 milli,
    which only shifts samples within a cell; the count pins are exact). -/
def chordDs (lenMilli spacingMilli : Int) : Int :=
  lenMilli / chordNumSamples lenMilli spacingMilli

/-- The step floor: ≥ 0.2 mm for any spacing. -/
theorem chord_step_ge_200 (s : Int) : chordSampleStep s ≥ 200 := by
  have h := Int.le_max_right (s / 2) 100
  simp only [chordSampleStep]
  omega

/-- The lattice never degenerates: at least 2 samples. -/
theorem chord_num_samples_ge_2 (len s : Int) : chordNumSamples len s ≥ 2 := by
  simp only [chordNumSamples]
  exact Int.le_max_left 2 (len / chordSampleStep s)

/-- The realized pitch is at most half the chord (len ≥ 0): `2·ds ≤ len`,
    i.e. `ds ≤ len/2` — the `max 2` floor in `chordNumSamples` bounds `ds`. -/
theorem chord_ds_mul_bound (len s : Int) (hlen : 0 ≤ len) :
    2 * chordDs len s ≤ len := by
  have hn : 2 ≤ chordNumSamples len s := chord_num_samples_ge_2 len s
  have hnpos : 0 ≤ chordNumSamples len s := by omega
  have hz : chordNumSamples len s ≠ 0 := by omega
  have h1 : len / chordNumSamples len s * chordNumSamples len s ≤ len :=
    Int.ediv_mul_le len hz
  have h2 : 0 ≤ len / chordNumSamples len s := Int.ediv_nonneg hlen hnpos
  have h3 : 2 * (len / chordNumSamples len s)
      ≤ chordNumSamples len s * (len / chordNumSamples len s) :=
    Int.mul_le_mul_of_nonneg_right hn h2
  rw [Int.mul_comm (chordNumSamples len s) (len / chordNumSamples len s)] at h3
  show 2 * (len / chordNumSamples len s) ≤ len
  omega

/-- A transition strictly inside a lattice cell is detected at the cell's
    far endpoint: overshoot strictly less than one pitch `ds` per side. -/
theorem transitionDetectedWithinOneCell (sk t ds : Int) (hgt : sk < t)
    (_hle : t ≤ sk + ds) : sk + ds - t < ds := by
  omega

/-- Composed span-level bound (CLAIM-307): with the true void `(bl, br)`
    sampled on the lattice (left transition in the cell `(sl, sl+ds]`, right
    transition in the cell `[sr-ds, sr)`), BOTH detected span edges
    (`sl+ds` and `sr`) land within one cell to the RIGHT of the true
    boundaries: the leading edge is late by `[0, ds)`, the trailing edge by
    `(0, ds]`. -/
theorem spanDetectedEdgesWithinOneCell (sl sr bl br ds : Int)
    (hsl : sl < bl) (hbl : bl ≤ sl + ds)
    (hbr : sr - ds ≤ br) (hsr : br < sr) :
    0 ≤ sl + ds - bl ∧ sl + ds - bl < ds ∧ 0 < sr - br ∧ sr - br ≤ ds := by
  omega

/-- Composed span-level length bound (CLAIM-307): the detected span length
    `sr - sl - ds` errs against the true void length `br - bl` by at most one
    cell — ≤ `ds` upward and < `ds` downward. The emitted span is a
    rightward shift of the true void, not a pure overestimate. -/
theorem spanLengthErrorBounded (sl sr bl br ds : Int)
    (hsl : sl < bl) (hbl : bl ≤ sl + ds)
    (hbr : sr - ds ≤ br) (hsr : br < sr) :
    (sr - sl - ds) - (br - bl) ≤ ds ∧ (br - bl) - (sr - sl - ds) < ds := by
  omega

/-- Executable pins (milli-mm): step formula, count formula incl. the
    2-sample floor, and the realized pitch. -/
theorem chord_lattice_pins :
    chordSampleStep 420 = 420
    ∧ chordSampleStep 100 = 200
    ∧ chordNumSamples 10000 420 = 23
    ∧ chordNumSamples 840 420 = 2
    ∧ chordNumSamples 100 420 = 2
    ∧ chordDs 10000 420 = 434 := by
  decide

end TesseraSliceSpec
