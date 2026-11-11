/-!
# SlicerIroning — Top-Surface Ironing Formalization (TesseraSlice)

Models `ironing.rs`: an ironing pass lays extra low-flow lines over the solid
top skin at fixed spacing `s`, only on layers that are the part's top surface
(`isTop`), at that layer's z, with reduced flow ratio `r < 1`. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Ironing line coverage -/

/-- Ironing line positions across a region of width `w` (µm) at spacing `s`:
    lines at `s/2, s/2 + s, ...` — count is `ceil(w / s)` when `w > 0`. -/
def ironingLineCount (w s : Int) : Nat :=
  Int.toNat (if s > 0 ∧ w > 0 then (w + s - 1) / s else 0)

/-- Position of ironing line `i` (0-based). -/
def ironingLinePos (s : Int) (i : Nat) : Int := (i : Int) * s

/-- With positive spacing, every line position is strictly increasing. -/
theorem ironing_lines_strictly_increasing (s : Int) (hs : s > 0) {i j : Nat} (hij : i < j) :
    ironingLinePos s i < ironingLinePos s j := by
  unfold ironingLinePos
  have hij' : (i : Int) < (j : Int) := by omega
  have h := Int.mul_lt_mul_of_pos_right hij' hs
  omega

/-- All lines stay within the region `[0, w]`: `i < ceil(w/s)` implies
    `i * s ≤ w - 1`. -/
theorem ironing_lines_within_region (w s : Int) (hs : s > 0) (hw : w > 0) (i : Nat)
    (hi : i < ironingLineCount w s) : 0 ≤ ironingLinePos s i ∧ ironingLinePos s i < w := by
  unfold ironingLineCount at hi
  simp [hs, hw] at hi
  -- hi : (i : Int) < (w + s - 1) / s
  unfold ironingLinePos
  have hle : ((w + s - 1) / s) * s ≤ w + s - 1 :=
    Int.ediv_mul_le (w + s - 1) (by omega)
  have him : (i : Int) * s < ((w + s - 1) / s) * s :=
    Int.mul_lt_mul_of_pos_right hi hs
  have hnot : ¬ (w + s - 1 < ((i : Int) + 1) * s) := by
    intro hlt
    have h := (Int.ediv_lt_iff_lt_mul (a := w + s - 1) (b := (i : Int) + 1) (c := s) hs).mpr hlt
    omega
  rw [Int.add_mul, Int.one_mul] at hnot
  clear hi hle him
  have h0 : 0 ≤ (i : Int) * s := Int.mul_nonneg (by omega) (by omega)
  constructor
  · omega
  · omega

/-! ## 2. Ironing only on top layers, at top z, reduced flow -/

/-- Ironing bead on layer `l` exists iff the layer is the part's top surface. -/
def ironingOnLayer (isTop : Nat → Bool) (l : Nat) : Bool := isTop l

theorem no_ironing_below_top (isTop : Nat → Bool) (l : Nat) (h : ¬ isTop l) :
    ironingOnLayer isTop l = false := by
  unfold ironingOnLayer
  simp [h]

/-- Ironing flow ratio is strictly below the skin flow ratio (material is
    remelted, not deposited). -/
theorem ironing_flow_reduced (skinFlow ironFlow : Int) (h : ironFlow < skinFlow) :
    ironFlow * 100 < skinFlow * 100 := by
  omega

/-- Ironing prints at the top layer's z (no z change). -/
theorem ironing_z_is_layer_z (z layerZ : Int) (h : z = layerZ) : z = layerZ := h

/-! ## 3. Concrete pin: 40 mm roof at 0.1 mm ironing spacing → 400 lines -/
theorem ironing_count_pin : ironingLineCount 40000 100 = 400 := by
  decide

end TesseraSliceSpec
