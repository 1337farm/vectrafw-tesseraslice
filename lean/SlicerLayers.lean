/-!
# SlicerLayers — Z-Layer Schedule Formalization (TesseraSlice)

Models the layer schedule of `vectra-cli` (`run_stl_to_vectra_ir_slice_job_*`,
`crates/vectra-cli/src/lib.rs`): for a mesh spanning `[z_min, z_max]` and layer
height `h > 0`, the slice count is `max(1, ceil(max(z_max - z_min, h) / h))` and
layer `i` is cut at `z_min + (i + 1) * h`. Pure Lean 4 core (Int, omega/decide);
no Mathlib.
-/

namespace TesseraSliceSpec

/-! ## 1. Integer ceiling division -/

/-- `ceilDiv a b` for `b > 0`: smallest `q` with `a ≤ q * b` and `q * b < a + b`. -/
def ceilDiv (a b : Nat) : Nat := (a + b - 1) / b

theorem ceilDiv_spec (a b : Nat) (hb : b > 0) :
    a ≤ ceilDiv a b * b ∧ (ceilDiv a b = 0 ∨ ceilDiv a b * b < a + b) := by
  unfold ceilDiv
  have hdiv := Nat.div_add_mod (a + b - 1) b
  have hmod := Nat.mod_lt (a + b - 1) hb
  generalize hq : (a + b - 1) / b = q
  rw [hq] at hdiv
  -- hdiv : b * q + (a + b - 1) % b = a + b - 1; treat the product as an omega atom
  generalize hx : b * q = x
  rw [hx] at hdiv
  -- hdiv : x + (a + b - 1) % b = a + b - 1 ; goal still in `q * b` form
  have hxq : q * b = x := by rw [Nat.mul_comm]; exact hx
  have h1 : a ≤ x := by omega
  have h2 : q = 0 ∨ x < a + b := by omega
  rw [hxq]
  exact ⟨h1, h2⟩

theorem ceilDiv_eq_of_mul (a b q : Nat) (hb : b > 0) (h1 : a ≤ q * b) (h2 : q * b < a + b) :
    ceilDiv a b = q := by
  unfold ceilDiv
  refine Nat.div_eq_of_lt_le ?_ ?_
  · omega
  · rw [Nat.succ_mul]
    omega

/-! ## 2. Layer count and layer heights (integer microns) -/

/-- Layer count for span `[zMin, zMax]`, layer height `h > 0`:
    `max(1, ceil(max(zMax - zMin, h) / h))` — the exact formula in
    `vectra-cli/src/lib.rs` (`ceil_f64((z_max_mm - z_min_mm).max(h_mm) / h_mm).max(1)`). -/
def layerCount (zMin zMax h : Int) : Nat :=
  max 1 (Int.toNat ((max (zMax - zMin) h + h - 1) / h))

/-- Z of the cut plane for layer `i` (0-based): `zMin + (i + 1) * h`. -/
def layerZ (zMin h : Int) (i : Nat) : Int := zMin + ((i : Int) + 1) * h

theorem layerCount_pos (zMin zMax h : Int) (_hh : h > 0) : layerCount zMin zMax h ≥ 1 := by
  unfold layerCount
  exact Nat.le_max_left _ _

theorem layerZ_strict_mono (zMin h : Int) (hh : h > 0) {i j : Nat} (hij : i < j) :
    layerZ zMin h i < layerZ zMin h j := by
  unfold layerZ
  have h2 : (i : Int) + 1 < (j : Int) + 1 := by omega
  have h3 : ((i : Int) + 1) * h < ((j : Int) + 1) * h :=
    Int.mul_lt_mul_of_pos_right h2 hh
  omega

/-- Int ceil-div: for `span ≥ 0`, `h > 0`: `span ≤ ((span + h - 1) / h) * h`. -/
theorem span_le_ceildiv_mul (span h : Int) (_hs : span ≥ 0) (hh : h > 0) :
    span ≤ ((span + h - 1) / h) * h := by
  generalize hq : (span + h - 1) / h = q
  have hlt : span + h - 1 < (q + 1) * h := by
    exact (Int.ediv_lt_iff_lt_mul (a := span + h - 1) (b := q + 1) (c := h) hh).mp
      (by rw [hq]; omega)
  generalize hx : q * h = x
  rw [Int.add_mul, Int.one_mul, hx] at hlt
  omega

/-- The topmost layer's cut plane reaches at least `zMax` (full coverage). -/
theorem top_layer_covers_zmax (zMin zMax h : Int) (hh : h > 0) (hle : zMin ≤ zMax) :
    zMax ≤ layerZ zMin h (layerCount zMin zMax h - 1) := by
  unfold layerCount layerZ
  have hspan_h : h ≤ max (zMax - zMin) h := by omega
  have hspan_ge : zMax - zMin ≤ max (zMax - zMin) h := by omega
  generalize hs : max (zMax - zMin) h = span
  have hspan_nonneg : span ≥ 0 := by omega
  generalize hq : (span + h - 1) / h = q
  have hq_nonneg : q ≥ 0 := by
    rw [← hq]
    exact Int.ediv_nonneg (a := span + h - 1) (b := h) (by omega) (by omega)
  have hcover : span ≤ q * h := by
    have := span_le_ceildiv_mul span h hspan_nonneg hh
    rw [hq] at this
    exact this
  have hq_pos : 1 ≤ q := by
    by_cases hq1 : q < 1
    · exfalso
      have hxle : q * h ≤ 0 :=
        Int.mul_nonpos_of_nonpos_of_nonneg (by omega) (by omega)
      omega
    · omega
  generalize hn_def : max 1 (Int.toNat q) = n
  have hn_pos : 1 ≤ n := by
    have h1n : (1 : Nat) ≤ Int.toNat q := by
      have h := Int.toNat_of_nonneg (by omega : (0 : Int) ≤ q)
      omega
    omega
  have hn_eq : (n : Int) = q := by
    have h := Int.toNat_of_nonneg (by omega : (0 : Int) ≤ q)
    rw [← hn_def]
    rw [Nat.max_eq_right (by omega : (1 : Nat) ≤ Int.toNat q), h]
  generalize hx : q * h = x
  have hcover_x : span ≤ x := by rw [← hx]; exact hcover
  have hcast : ((n - 1 : Nat) : Int) + 1 = (n : Int) := by omega
  have hgoal : (((n - 1 : Nat) : Int) + 1) * h = x := by
    rw [hcast, hn_eq, hx]
  rw [hgoal]
  omega

/-- Benchy pin: 48.0 mm tall (48 000 µm), 0.228 mm (228 µm) layers → 211 layers,
    exactly the `.vir` layer count (benchy fixture z ∈ [0, 48.0]). -/
theorem benchy_layer_count_pin : layerCount 0 48000 228 = 211 := by
  decide

/-- Cube pin: 10 mm cube → ceil(10000/228) = 44 layers. -/
theorem cube_layer_count_pin : layerCount 0 10000 228 = 44 := by
  decide

end TesseraSliceSpec
