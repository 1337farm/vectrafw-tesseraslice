/-!
# SlicerRowPadding — PPM Row-Alignment Formalization (headless_gcode_renderer)

Models the row-padding calculation in `src/main.rs`:
`padded = ceil(unpadded / align) * align` where `align = COPY_BYTES_PER_ROW_ALIGNMENT`
(256) and `unpadded = WIDTH * 4` (bytes per row). The wgpu validation rule
requires `padded % align == 0` and `padded >= unpadded`. Pure Lean 4 (Nat).

Proof method (v4.35.0 core only, no Mathlib): every ceiling-division identity is
turned into a multiplicative equality and closed with
`Nat.div_eq_of_eq_mul_left (H1 : 0 < n) (H2 : m = k * n) : m / n = k`; the
equality itself is discharged by `omega` over the linear atoms
`align * (unpadded / align)` and `unpadded % align`, connected by
`Nat.div_add_mod` (split identity) and an explicit `Nat.mul_comm` bridge between
the two product orientations.
-/

namespace TesseraSliceSpec

/-! ## 1. Ceiling division and aligned padding -/

/-- Ceiling division for positive divisor. -/
def ceilDiv (a b : Nat) : Nat := (a + b - 1) / b

/-- Aligned padding: round `unpadded` up to the next multiple of `align`. -/
def alignedPad (unpadded align : Nat) : Nat := ceilDiv unpadded align * align

/-- The padded size is always a multiple of the alignment (wgpu rule 1). -/
theorem alignedPad_multiple (unpadded align : Nat) (_ha : align > 0) :
    alignedPad unpadded align % align = 0 := by
  unfold alignedPad ceilDiv
  rw [Nat.mul_comm]
  apply Nat.mul_mod_right

/-- The padded size is always >= the unpadded size (wgpu rule 2). -/
theorem alignedPad_ge (unpadded align : Nat) (ha : align > 0) :
    alignedPad unpadded align ≥ unpadded := by
  unfold alignedPad ceilDiv
  -- goal: (unpadded + align - 1) / align * align ≥ unpadded
  by_cases hdiv : unpadded % align = 0
  · -- unpadded is a multiple of align: the ceiling division is exact, so padded = unpadded.
    have hsplit : unpadded = align * (unpadded / align) + unpadded % align :=
      (Nat.div_add_mod unpadded align).symm
    have hprod : unpadded = align * (unpadded / align) := by
      rw [hdiv] at hsplit
      rw [Nat.add_zero] at hsplit
      exact hsplit
    have hcomm : unpadded / align * align = align * (unpadded / align) := Nat.mul_comm _ _
    -- (unpadded + align - 1) / align = unpadded / align by two-sided bounds:
    -- (u/a)*align ≤ u + align - 1 < (u/a + 1)*align.
    have h1 : unpadded / align * align ≤ unpadded + align - 1 := by omega
    have h2 : unpadded + align - 1 < (unpadded / align + 1) * align := by
      rw [Nat.mul_comm (unpadded / align + 1) align, Nat.left_distrib, Nat.mul_one]
      omega
    rw [Nat.div_eq_of_lt_le h1 h2]
    -- goal: unpadded / align * align ≥ unpadded
    omega
  · -- unpadded is not a multiple: ceilDiv = unpadded / align + 1, and
    -- (q + 1) * align = unpadded + align - 1 ≥ unpadded.
    have hmod : 0 < unpadded % align := by omega
    have hmod2 : unpadded % align < align := Nat.mod_lt unpadded ha
    have hsplit : unpadded = align * (unpadded / align) + unpadded % align :=
      (Nat.div_add_mod unpadded align).symm
    -- Ceiling identity by two-sided bounds (k := unpadded / align + 1, n := align):
    -- (q+1)*align ≤ u + align - 1  (r ≥ 1)  and  u + align - 1 < (q+2)*align  (r < align).
    have hceil : (unpadded + align - 1) / align = unpadded / align + 1 := by
      have h1 : (unpadded / align + 1) * align ≤ unpadded + align - 1 := by
        rw [Nat.mul_comm (unpadded / align + 1) align, Nat.left_distrib, Nat.mul_one]
        omega
      have h2 : unpadded + align - 1 < (unpadded / align + 2) * align := by
        rw [Nat.mul_comm (unpadded / align + 2) align, Nat.left_distrib]
        omega
      exact Nat.div_eq_of_lt_le h1 h2
    rw [hceil]
    -- goal: (unpadded / align + 1) * align ≥ unpadded
    rw [Nat.mul_comm (unpadded / align + 1) align, Nat.left_distrib, Nat.mul_one]
    omega

/-- For already-aligned input, padding is a no-op. -/
theorem alignedPad_idempotent (unpadded align : Nat) (ha : align > 0)
    (h : unpadded % align = 0) :
    alignedPad unpadded align = unpadded := by
  unfold alignedPad ceilDiv
  -- goal: (unpadded + align - 1) / align * align = unpadded
  have hsplit : unpadded = align * (unpadded / align) + unpadded % align :=
    (Nat.div_add_mod unpadded align).symm
  have hprod : unpadded = align * (unpadded / align) := by
    rw [h] at hsplit
    rw [Nat.add_zero] at hsplit
    exact hsplit
  have hcomm : unpadded / align * align = align * (unpadded / align) := Nat.mul_comm _ _
  -- (unpadded + align - 1) / align = unpadded / align by two-sided bounds.
  have h1 : unpadded / align * align ≤ unpadded + align - 1 := by omega
  have h2 : unpadded + align - 1 < (unpadded / align + 1) * align := by
    rw [Nat.mul_comm (unpadded / align + 1) align, Nat.left_distrib, Nat.mul_one]
    omega
  rw [Nat.div_eq_of_lt_le h1 h2]
  -- goal: unpadded / align * align = unpadded
  omega

/-- Zero bytes stay zero bytes: `alignedPad 0 a = 0` for every `a`
(including the degenerate `a = 0`, where Nat division by 0 is 0). -/
theorem alignedPad_zero (align : Nat) : alignedPad 0 align = 0 := by
  unfold alignedPad ceilDiv
  by_cases h : align = 0
  · subst h
    rfl
  · have hpos : 0 < align := Nat.pos_of_ne_zero h
    have hlt : 0 + align - 1 < align := by omega
    rw [Nat.div_eq_of_lt hlt]
    -- goal: 0 * align = 0
    omega

/-- Unit alignment is the identity: `alignedPad u 1 = u`. -/
theorem alignedPad_align_one (unpadded : Nat) : alignedPad unpadded 1 = unpadded := by
  unfold alignedPad ceilDiv
  rw [Nat.add_sub_cancel_right, Nat.div_one, Nat.mul_one]

/-- Degenerate alignment 0 (excluded by the `align > 0` guard; wgpu uses the
constant 256): the formula still evaluates to 0 because Nat division by 0
is 0. Pinned so the guard's necessity is explicit, not accidental. -/
theorem alignedPad_zero_align (unpadded : Nat) : alignedPad unpadded 0 = 0 := by
  unfold alignedPad ceilDiv
  rw [Nat.add_zero, Nat.div_zero, Nat.zero_mul]

/-- The wgpu `COPY_BYTES_PER_ROW_ALIGNMENT` validation rule, as one conjunction:
the padded row stride is aligned and never truncates the row. -/
theorem wgpu_row_alignment_valid (unpadded align : Nat) (ha : align > 0) :
    alignedPad unpadded align % align = 0 ∧ alignedPad unpadded align ≥ unpadded :=
  ⟨alignedPad_multiple unpadded align ha, alignedPad_ge unpadded align ha⟩

/-! ## 2. Concrete pins against `src/main.rs` (align = 256) -/

/-- Concrete: 5120 bytes at 256 alignment -> 5120 (already aligned). -/
theorem alignedPad_5120 : alignedPad 5120 256 = 5120 := by
  unfold alignedPad ceilDiv; omega

/-- Concrete: 5121 bytes at 256 alignment -> 5376 (next multiple). -/
theorem alignedPad_5121 : alignedPad 5121 256 = 5376 := by
  unfold alignedPad ceilDiv; omega

/-- Concrete in the renderer's `WIDTH * 4` form: a 1280 px-wide RGBA frame
rows out to exactly 5120 bytes, already aligned. -/
theorem alignedPad_width_1280 : alignedPad (1280 * 4) 256 = 1280 * 4 := by
  unfold alignedPad ceilDiv; omega

/-- The bug we fixed: ceilDiv alone gives the block count (20), not bytes (5120). -/
theorem ceilDiv_gives_blocks_not_bytes : ceilDiv 5120 256 = 20 := by
  unfold ceilDiv; omega

end TesseraSliceSpec
