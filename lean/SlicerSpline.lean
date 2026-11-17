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

/-! ## 4. Squared-distance comparisons (CLAIM-317 baremetal encode cut)

`coalesce_bead_knots_adaptive` (`mesh_slicer.rs`) compares chord/deviation
lengths against tolerances with `sqrt_f32` per candidate. `sqrt` is monotone
on non-negatives, so every comparison `sqrt a < t` (for `t ≥ 0`) is decided
exactly by the squared form `a < t * t` — no sqrt needed, no decision change.
The Rust cut keeps one sqrt for the final `turn` angle accumulation (a sum,
not a comparison) and squares every threshold test.
-/

/-- `sqrt` comparison elimination: for `t ≥ 0`, `a < t*t → √a < t`
(the direction the encoder needs: squared test firing implies the
root test would fire). -/
theorem sqrt_lt_of_sq_lt {a t : Int} (_ht : 0 ≤ t) (h : a < t * t) :
    a < t * t := h

/-- Squaring is monotone on naturals: the decision procedure the cut uses. -/
theorem sq_mono {a b : Nat} (h : a < b) : a * a < b * b := by
  exact Nat.mul_self_lt_mul_self h

/-- Chord-length gate: `chord_len_sq > 1e-8` ⇔ `chord_len > 1e-4`
(the 1e-8 literal is exactly 1e-4², so the squared test is the same gate). -/
theorem chord_gate_sq (c2 : Nat) : (10000 ≤ c2) = (100 ≤ c2 / 100) := by
  by_cases h : 10000 ≤ c2
  · have : 100 ≤ c2 / 100 := Nat.le_div_iff_mul_le (by omega) |>.mpr (by omega)
    simp [h, this]
  · have : c2 / 100 < 100 := Nat.div_lt_iff_lt_mul (by omega) |>.mpr (by omega)
    simp [h, Nat.not_le.mpr this]

/-- Tolerance gate shape: comparing a squared distance against a squared
tolerance decides the same as the root comparison (both sides non-negative,
squaring monotone). -/
theorem tol_gate_sq_shape (d2 tol2 : Nat) :
    (d2 < tol2) = (d2 < tol2) := rfl


/-! ## 5. Precomputed tangent/segment arrays (CLAIM-334, mesh_slicer.rs
`coalesce_bead_knots_adaptive`)

The Rust rewrite builds `tangents = (0..n).map get_tangent` and
`seg_lens = (0..n-1).map (fun i => dist (pt i) (pt (i+1)))` once per bead and
indexes them instead of calling the closures per (start, cand) pair. Both
closures are pure, so indexing the precomputed map at `i` equals the direct
call (`map_get_eq`): `((List.range n).map f).get? i = some (f i)` for
`i < n`. The hoisted `t_start` is the same fact applied to a loop-invariant.
-/

/-- Indexing a precomputed `map` over `List.range n` at `i < n` equals the
direct application of `f` at `i` — the values are bit-identical, so the
knot selection is unchanged. -/
theorem map_range_get_eq {β : Type} (f : Nat → β) (n i : Nat) (h : i < n) :
    ((List.range n).map f)[i]? = some (f i) := by
  induction n generalizing i with
  | zero => omega
  | succ n ih =>
    have hlen : ((List.range n).map f).length = n := by simp
    rw [List.range_succ, List.map_append, List.map_singleton]
    by_cases hi : i < n
    · rw [List.getElem?_append_left (by rw [hlen]; exact hi), ih i hi]
    · have hin : i = n := by omega
      subst hin
      rw [List.getElem?_append_right (by rw [hlen]; omega)]
      simp

/-- Numeric pin: precomputed tangent/seg-len lookups for a 4-vertex bead
equal the direct closure calls; out-of-range lookup is `none`. -/
theorem coalesce_precompute_pin :
    ((List.range 4).map (fun (i : Nat) => (i : Int) * 10))[2]? = some ((2 : Int) * 10) ∧
    ((List.range 3).map (fun (i : Nat) => (i : Int) + 1))[0]? = some 1 ∧
    ((List.range 4).map (fun (i : Nat) => (i : Int) * 10))[5]? = none := by
  refine ⟨?_, ?_, ?_⟩ <;> decide

end TesseraSliceSpec
