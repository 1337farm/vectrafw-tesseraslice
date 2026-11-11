/-!
# SlicerSpline — Quintic IR Packet & Bead Cross-Section Formalization (TesseraSlice)

Models `VectraIrQuinticSplinePacket` (`crates/vectra-core/src/vectra_ir.rs`):
a bead is a quintic power-basis polynomial per axis, `p(u) = Σ cᵢ uⁱ` for
`u ∈ [0, 1]`; `p(0) = c₀` and **`p(1) = Σ cᵢ`** (NOT `c₅`). Bead width is
`area / layer_height` clamped to `[0.05, 2.5]` mm (flatten.rs). Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Quintic evaluation (Horner, integer-scaled) -/

/-- Quintic power-basis coefficients `c₀..c₅` (indexed `c 0 .. c 5`). -/
structure Quintic where
  c : Int → Int

/-- Horner evaluation `p(u)` at integer-scaled `u` (u = denominator scale). -/
def quinticEval (q : Quintic) (u : Int) : Int :=
  ((((q.c 5 * u + q.c 4) * u + q.c 3) * u + q.c 2) * u + q.c 1) * u + q.c 0

/-- `p(0) = c₀`. -/
theorem quinticEval_zero (q : Quintic) : quinticEval q 0 = q.c 0 := by
  unfold quinticEval; omega

/-- `p(1) = Σ cᵢ` — the endpoint is the SUM of all six coefficients. -/
theorem quinticEval_one (q : Quintic) :
    quinticEval q 1 = q.c 0 + q.c 1 + q.c 2 + q.c 3 + q.c 4 + q.c 5 := by
  unfold quinticEval; omega

/-- Congruence: equal coefficients give equal evaluations (any `u`). -/
theorem quinticEval_congr (a b : Quintic) (h : ∀ i, a.c i = b.c i) (u : Int) :
    quinticEval a u = quinticEval b u := by
  unfold quinticEval
  simp only [h]

/-- The constant polynomial `c₀` evaluates to `c₀` everywhere. -/
def quinticConst (c0 : Int) : Quintic := { c := fun i => if i = 0 then c0 else 0 }

theorem quinticEval_const (c0 u : Int) : quinticEval (quinticConst c0) u = c0 := by
  unfold quinticEval quinticConst
  simp

/-! ## 2. Bead cross-section: width = area / layer height, clamped -/

/-- Bead width from cross-sectional area `a` (µm²-scaled) and layer height `h`:
    `w = a / h`, clamped into `[lo, hi]` (flatten.rs clamps to `[0.05, 2.5]` mm). -/
def beadWidth (area height lo hi : Int) : Int :=
  let w := if height > 0 then area / height else 0
  if w < lo then lo else if w > hi then hi else w

/-- Clamp always lands inside `[lo, hi]` when `lo ≤ hi`. -/
theorem beadWidth_in_bounds (area height lo hi : Int) (hlo : lo ≤ hi) :
    lo ≤ beadWidth area height lo hi ∧ beadWidth area height lo hi ≤ hi := by
  unfold beadWidth
  by_cases hh : height > 0
  · by_cases wlt : area / height < lo
    · simp [hh, wlt]; omega
    · by_cases wgt : area / height > hi
      · simp [hh, wlt, wgt]; omega
      · simp [hh, wlt, wgt]; omega
  · simp [hh]; omega

/-- When `lo ≤ area / height ≤ hi` and `height > 0`, the clamp is exact. -/
theorem beadWidth_exact (area height lo hi : Int) (hh : height > 0)
    (h1 : lo ≤ area / height) (h2 : area / height ≤ hi) :
    beadWidth area height lo hi = area / height := by
  unfold beadWidth
  simp [hh, h1, h2]
  omega

/-- Area from width × height is the exact inverse when no clamping occurs. -/
theorem beadWidth_area_inverse (w height lo hi : Int) (hh : height > 0)
    (h1 : lo ≤ w) (h2 : w ≤ hi) :
    beadWidth (w * height) height lo hi = w := by
  rw [beadWidth_exact (w * height) height lo hi hh ?_ ?_]
  · rw [Int.mul_comm, Int.mul_ediv_cancel_left w (by omega)]
  · rw [Int.mul_comm, Int.mul_ediv_cancel_left w (by omega)]; exact h1
  · rw [Int.mul_comm, Int.mul_ediv_cancel_left w (by omega)]; exact h2

/-! ## 3. Role split: travel vs extrusion (area > 0 ⇔ extrusion) -/

/-- A packet with zero cross-section is a travel move, never extrusion. -/
def isExtrusion (area0 : Int) : Bool := area0 > 0

theorem travel_has_zero_area (area0 : Int) (h : ¬ isExtrusion area0) : area0 ≤ 0 := by
  unfold isExtrusion at h
  simp at h
  omega

theorem extrusion_implies_positive_area (area0 : Int) (h : isExtrusion area0) : area0 > 0 := by
  unfold isExtrusion at h
  simpa using h

end TesseraSliceSpec
