/-!
# SlicerFuzzySkin — Fuzzy Skin Subdivision Formalization (TesseraSlice)

Models `fuzzy_skin.rs` (SLC-08 hardening): a bead of length `len` is subdivided
into `subDiv = clamp(round(len / pointDist), 1, 64)` points so the fuzzy
perimeter jitters within tolerance. `pointDist ≤ 1e-3` is rejected upstream, so
here `pointDist > 0` is a hypothesis and the count is capped at 64 (hang guard).
Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-- Subdivision count: `round(len / dist)` clamped into `[1, 64]` (SLC-08 cap). -/
def subDivCount (len dist : Int) : Nat :=
  Int.toNat (max 1 (min 64 ((len + dist / 2) / dist)))

/-- The count is always within `[1, 64]` (the SLC-08 hang guard). -/
theorem subDivCount_bounds (len dist : Int) :
    1 ≤ subDivCount len dist ∧ subDivCount len dist ≤ 64 := by
  unfold subDivCount
  have h1 : (1 : Int) ≤ max 1 (min 64 ((len + dist / 2) / dist)) := by omega
  have h2 : max 1 (min 64 ((len + dist / 2) / dist)) ≤ 64 := by omega
  have hnn : 0 ≤ max 1 (min 64 ((len + dist / 2) / dist)) := by omega
  have hcast := Int.toNat_of_nonneg hnn
  omega

/-- Subdivision points along a bead: point `k` at parameter `k / n`. -/
def subPoint (x0 x1 : Int) (k n : Nat) : Int :=
  x0 + ((x1 - x0) * (k : Int)) / (n : Int)

/-- Subdivision points are monotone in `k` for `x0 ≤ x1`. -/
theorem subPoint_mono (x0 x1 : Int) (h : x0 ≤ x1) (n : Nat) (hn : n > 0) {k j : Nat}
    (hkj : k ≤ j) (hk : k ≤ n) (hj : j ≤ n) :
    subPoint x0 x1 k n ≤ subPoint x0 x1 j n := by
  unfold subPoint
  have hn' : (n : Int) > 0 := by omega
  have hkj' : (k : Int) ≤ (j : Int) := by omega
  have hx : 0 ≤ x1 - x0 := by omega
  have hmul : (x1 - x0) * (k : Int) ≤ (x1 - x0) * (j : Int) :=
    Int.mul_le_mul_of_nonneg_left hkj' hx
  have hdiv : (x1 - x0) * (k : Int) / (n : Int) ≤ (x1 - x0) * (j : Int) / (n : Int) :=
    Int.ediv_le_ediv hn' hmul
  omega

/-- Endpoints are exact: k=0 → x0, k=n → x1 (when divisible). -/
theorem subPoint_endpoints (x0 x1 : Int) (n : Nat) (hn : n > 0) :
    subPoint x0 x1 0 n = x0 ∧ subPoint x0 x1 n n = x0 + (x1 - x0) := by
  unfold subPoint
  constructor
  · simp
  · have hn' : (n : Int) ≠ 0 := by omega
    rw [show ((n : Nat) : Int) = (n : Int) from rfl]
    rw [Int.mul_comm, Int.mul_ediv_cancel_left _ hn']

/-- Concrete pin: 2 mm bead (2000 µm) at 0.5 mm (500 µm) spacing → 4 subdivisions. -/
theorem fuzzy_pin : subDivCount 2000 500 = 4 := by
  decide

/-- Pin: a 100 mm bead at 0.1 mm spacing would be 1000 but is capped at 64. -/
theorem fuzzy_cap_pin : subDivCount 100000 100 = 64 := by
  decide

end TesseraSliceSpec
