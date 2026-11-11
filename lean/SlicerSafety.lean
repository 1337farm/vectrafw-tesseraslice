/-!
# SlicerSafety — Deterministic Safety Gatekeeper Formalization (TesseraSlice)

Models `vectra-safety/src/gatekeeper.rs` (FW-04 fix): every scalar input is
checked `is_finite` FIRST, then range-checked against the hardware envelope
(bed 220×220×220 mm, hotend ≤ 280 °C, bed ≤ 110 °C, flow ≥ 0). NaN is modeled
as `none : Option Int`. A segment is approved iff all its scalars are finite
and in range. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Hardware envelope -/

structure Envelope where
  bedMax : Int      -- 220 mm
  hotendMaxC : Int  -- 280 °C
  bedMaxC : Int     -- 110 °C
  deriving Repr

def ad5mEnvelope : Envelope :=
  { bedMax := 220, hotendMaxC := 280, bedMaxC := 110 }

/-! ## 2. Scalar verification (finite + range) -/

/-- A scalar is accepted iff it is finite (`some`) and within `[lo, hi]`. -/
def scalarOk (lo hi : Int) (x : Option Int) : Bool :=
  match x with
  | none => false
  | some v => decide (lo ≤ v ∧ v ≤ hi)

/-- NaN (`none`) is always rejected — the FW-04 fix. -/
theorem nan_rejected (lo hi : Int) : scalarOk lo hi none = false := rfl

/-- In-range finite values are accepted. -/
theorem in_range_accepted (lo hi v : Int) (h : lo ≤ v ∧ v ≤ hi) :
    scalarOk lo hi (some v) = true := by
  unfold scalarOk
  simp [h]

/-- Out-of-range finite values are rejected. -/
theorem out_of_range_rejected (lo hi v : Int) (h : v < lo ∨ hi < v) :
    scalarOk lo hi (some v) = false := by
  unfold scalarOk
  rcases h with h | h <;> simp [h] <;> omega

/-! ## 3. Segment verification -/

structure Segment where
  x0 : Option Int
  y0 : Option Int
  z0 : Option Int
  x1 : Option Int
  y1 : Option Int
  z1 : Option Int
  hotendC : Option Int
  bedC : Option Int
  flow : Option Int
  deriving Repr

/-- Gatekeeper verdict for one segment against the envelope. -/
def verifySegment (env : Envelope) (s : Segment) : Bool :=
  scalarOk 0 env.bedMax s.x0 && scalarOk 0 env.bedMax s.y0 && scalarOk 0 env.bedMax s.z0 &&
  scalarOk 0 env.bedMax s.x1 && scalarOk 0 env.bedMax s.y1 && scalarOk 0 env.bedMax s.z1 &&
  scalarOk 0 env.hotendMaxC s.hotendC && scalarOk 0 env.bedMaxC s.bedC &&
  scalarOk 0 1000 s.flow

/-- A segment with a NaN coordinate is rejected. -/
theorem nan_vertex_rejected (env : Envelope) (s : Segment) (h : s.x1 = none) :
    verifySegment env s = false := by
  simp [verifySegment, scalarOk, h]

/-- A segment past the bed boundary is rejected. -/
theorem out_of_bounds_rejected (env : Envelope) (s : Segment) (v : Int)
    (hx : s.x0 = some v) (h : env.bedMax < v) :
    verifySegment env s = false := by
  unfold verifySegment
  rw [hx]
  have hnot : ¬ (0 ≤ v ∧ v ≤ env.bedMax) := by omega
  simp [scalarOk, hnot]

/-- Helper: a finite in-range scalar is accepted. -/
theorem scalarOk_some (lo hi v : Int) (h1 : lo ≤ v) (h2 : v ≤ hi) :
    scalarOk lo hi (some v) = true := by
  unfold scalarOk
  simp [h1, h2]

/-- A fully in-range, fully finite segment is approved. -/
theorem in_envelope_approved (env : Envelope) (s : Segment)
    (hx0 : ∃ v, s.x0 = some v ∧ 0 ≤ v ∧ v ≤ env.bedMax)
    (hx1 : ∃ v, s.x1 = some v ∧ 0 ≤ v ∧ v ≤ env.bedMax)
    (hy0 : ∃ v, s.y0 = some v ∧ 0 ≤ v ∧ v ≤ env.bedMax)
    (hy1 : ∃ v, s.y1 = some v ∧ 0 ≤ v ∧ v ≤ env.bedMax)
    (hz0 : ∃ v, s.z0 = some v ∧ 0 ≤ v ∧ v ≤ env.bedMax)
    (hz1 : ∃ v, s.z1 = some v ∧ 0 ≤ v ∧ v ≤ env.bedMax)
    (ht : ∃ v, s.hotendC = some v ∧ 0 ≤ v ∧ v ≤ env.hotendMaxC)
    (hb : ∃ v, s.bedC = some v ∧ 0 ≤ v ∧ v ≤ env.bedMaxC)
    (hf : ∃ v, s.flow = some v ∧ 0 ≤ v ∧ v ≤ 1000) :
    verifySegment env s = true := by
  rcases hx0 with ⟨a0, e0, ha0, ha1⟩
  rcases hx1 with ⟨a1, e1, ha1x, ha1y⟩
  rcases hy0 with ⟨b0, e2, hb0, hb1⟩
  rcases hy1 with ⟨b1, e3, hb1x, hb1y⟩
  rcases hz0 with ⟨c0, e4, hc0, hc1⟩
  rcases hz1 with ⟨c1, e5, hc1x, hc1y⟩
  rcases ht with ⟨t, e6, ht0, ht1⟩
  rcases hb with ⟨b, e7, hb0', hb1'⟩
  rcases hf with ⟨f, e8, hf0, hf1⟩
  simp [verifySegment, scalarOk, e0, e1, e2, e3, e4, e5, e6, e7, e8,
    ha0, ha1, ha1x, ha1y, hb0, hb1, hb1x, hb1y, hc0, hc1, hc1x, hc1y, ht0, ht1, hb0', hb1', hf0, hf1]

end TesseraSliceSpec
