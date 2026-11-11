/-!
# SlicerAdaptive — Adaptive Layer Height Formalization (TesseraSlice)

Models `adaptive_layers.rs`: each layer's height `h_i` is clamped into
`[minH, maxH]` (with `minH > 0`, `maxH ≥ minH`) according to local slope; the
z-schedule is `z_i = z_{i-1} + h_i`, starting at `zMin`. Invariants: heights
stay in range, z is strictly increasing, and the top layer covers `zMax`.
Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Height clamping -/

/-- Clamp `h` into `[minH, maxH]`. -/
def clampHeight (minH maxH h : Int) : Int :=
  if h < minH then minH else if h > maxH then maxH else h

theorem clampHeight_in_bounds (minH maxH h : Int) (hle : minH ≤ maxH) :
    minH ≤ clampHeight minH maxH h ∧ clampHeight minH maxH h ≤ maxH := by
  unfold clampHeight
  by_cases h1 : h < minH
  · simp [h1]; omega
  · by_cases h2 : h > maxH
    · simp [h1, h2]; omega
    · simp [h1, h2]; omega

theorem clampHeight_pos (minH maxH h : Int) (hmin : minH > 0) (hle : minH ≤ maxH) :
    clampHeight minH maxH h > 0 := by
  have := clampHeight_in_bounds minH maxH h hle
  omega

/-! ## 2. Z-schedule with per-layer heights -/

/-- Z of layer `i` (0-based), given base `zMin` and per-layer heights `hs`:
    `z_{i+1} = z_i + h_i`. -/
def zAt (zMin : Int) (hs : Nat → Int) : Nat → Int
  | 0 => zMin
  | i + 1 => zAt zMin hs i + hs i

@[simp] theorem zAt_zero (zMin : Int) (hs : Nat → Int) : zAt zMin hs 0 = zMin := rfl

@[simp] theorem zAt_succ (zMin : Int) (hs : Nat → Int) (i : Nat) :
    zAt zMin hs (i + 1) = zAt zMin hs i + hs i := rfl

/-- Z strictly increases when every height is positive. -/
theorem zAt_strict_mono (zMin : Int) (hs : Nat → Int) (hpos : ∀ k, hs k > 0) {i j : Nat}
    (hij : i < j) : zAt zMin hs i < zAt zMin hs j := by
  induction j with
  | zero => omega
  | succ j ih =>
    rw [zAt_succ]
    by_cases hij' : i < j
    · have h := ih hij'
      have hp := hpos j
      omega
    · have heq : i = j := by omega
      subst heq
      have hp := hpos i
      omega

/-- Sum of the first `n` heights covers at least `n * minH`. -/
theorem zAt_covers_min (zMin minH : Int) (hs : Nat → Int) (hmin : ∀ k, minH ≤ hs k)
    (n : Nat) : zMin + (n : Int) * minH ≤ zAt zMin hs n := by
  induction n with
  | zero => simp
  | succ n ih =>
    rw [zAt_succ]
    have h := hmin n
    have hn : ((n + 1 : Nat) : Int) = (n : Int) + 1 := by omega
    rw [hn, Int.add_mul, Int.one_mul]
    omega

/-- Adaptive layer-count bound: if layer `n` is the first covering `zMax`
    (so `zAt (n-1) < zMax`) and heights stay in `[minH, maxH]`, then
    `n * minH ≤ span + maxH` — adaptive never needs more layers than
    `ceil((span + maxH) / minH)`. -/
theorem adaptive_layer_count_bound (zMin zMax minH maxH : Int) (hs : Nat → Int)
    (hmin : ∀ k, minH ≤ hs k) (hmax : ∀ k, hs k ≤ maxH) (hh : minH > 0)
    (n : Nat) (hn : n ≥ 1) (hcover : zMax ≤ zAt zMin hs n) (hprev : zAt zMin hs (n - 1) < zMax) :
    (n : Int) * minH ≤ zMax - zMin + maxH := by
  have hcov := zAt_covers_min zMin minH hs hmin n
  -- zAt n = zAt (n-1) + hs (n-1)
  have hlast : zAt zMin hs n = zAt zMin hs (n - 1) + hs (n - 1) := by
    rcases n with _ | m
    · omega
    · simp [zAt_succ]
  have hprev' : zAt zMin hs (n - 1) ≤ zMax - 1 := by omega
  have hm := hmax (n - 1)
  omega

end TesseraSliceSpec
