/-!
# SlicerVariableWidth — Medial-Axis Corridor Coverage (TesseraSlice)

Models `variable_width.rs` (GAP-L12): a tapering corridor of local width `w`
between `w_min` and `w_max` is covered by a bead whose width equals the corridor
width, clamped into `[w_min, w_max]`. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

structure Corridor where
  width : Int
  wMin : Int
  wMax : Int
  deriving Repr

def corridorValid (c : Corridor) : Prop :=
  c.wMin > 0 ∧ c.wMin ≤ c.width ∧ c.width ≤ c.wMax

/-- A bead covers the corridor exactly when its width equals the corridor width
    and both are in bounds. -/
def beadCovers (c : Corridor) (beadW : Int) : Prop :=
  beadW = c.width ∧ c.wMin ≤ beadW ∧ beadW ≤ c.wMax

theorem coverage_exact (c : Corridor) (beadW : Int) (h : beadCovers c beadW) :
    beadW = c.width := h.1

/-- Clamp a desired bead width into the corridor's legal range. -/
def clampBead (c : Corridor) (w : Int) : Int :=
  if w < c.wMin then c.wMin else if w > c.wMax then c.wMax else w

theorem clampBead_in_bounds (c : Corridor) (w : Int) (hle : c.wMin ≤ c.wMax) :
    c.wMin ≤ clampBead c w ∧ clampBead c w ≤ c.wMax := by
  unfold clampBead
  by_cases h1 : w < c.wMin
  · simp [h1]; omega
  · by_cases h2 : w > c.wMax
    · simp [h1, h2]; omega
    · simp [h1, h2]; omega

theorem clampBead_exact_when_inside (c : Corridor) (w : Int)
    (h1 : c.wMin ≤ w) (h2 : w ≤ c.wMax) : clampBead c w = w := by
  unfold clampBead
  simp [h1, h2]
  omega

/-- Modulated bead width = corridor width clamped into `[wMin, wMax]`. -/
def modulate (c : Corridor) : Int := clampBead c c.width

/-- Modulation is 1-Lipschitz in the corridor width: narrowing the corridor by
    `d ≥ 0` shrinks the bead by at most `d`, never below `wMin`. -/
theorem modulate_lipschitz (c : Corridor) (d : Int) (hd : d ≥ 0) (hle : c.wMin ≤ c.wMax) :
    -d ≤ modulate c - modulate { c with width := c.width - d } ∧
    modulate c - modulate { c with width := c.width - d } ≤ d := by
  unfold modulate clampBead
  by_cases h1 : c.width < c.wMin
  · simp [h1]; omega
  · by_cases h2 : c.width > c.wMax
    · simp [h1, h2]; omega
    · simp [h1, h2]
      by_cases h3 : c.width - d < c.wMin
      · simp [h3]; omega
      · by_cases h4 : c.width - d > c.wMax
        · simp [h3, h4]; omega
        · simp [h3, h4]; omega

/-- A valid corridor clamped at its own width covers itself. -/
theorem corridor_self_cover (c : Corridor) (h : corridorValid c) :
    beadCovers c (clampBead c c.width) := by
  unfold beadCovers clampBead
  unfold corridorValid at h
  rcases h with ⟨hpos, h1, h2⟩
  simp [h1, h2]
  omega

/-- Concrete pin: corridor width 0.60 mm (600 µm) in [0.42, 0.84] → bead 600. -/
theorem corridor_pin : beadCovers { width := 600, wMin := 420, wMax := 840 } 600 := by
  unfold beadCovers
  decide

/-! ## 2. Thin-region gate and residual gap (variable_width.rs seams) -/

/-- A local wall-distance `t` is in the thin-feature regime `[2·wMin, 2·wMax]`
    (variable_width.rs `is_thin_region`; defaults wMin = 250, wMax = 650 µm
    give the regime [500, 1300] µm). -/
def thinRegion (wMin wMax t : Int) : Bool := decide (2 * wMin ≤ t ∧ t ≤ 2 * wMax)

/-- The residual gap `t − 2·wNom` when it lies in `[wMin, wMax]`
    (variable_width.rs `residual_gap_width`; defaults wNom = 450 µm). -/
def residualGap (wNom wMin wMax t : Int) : Option Int :=
  let g := t - 2 * wNom
  if g ≥ wMin ∧ g ≤ wMax then some g else none

/-- A reported residual gap is always in the legal bead-width range. -/
theorem residualGap_some_in_bounds (wNom wMin wMax t g : Int)
    (h : residualGap wNom wMin wMax t = some g) : wMin ≤ g ∧ g ≤ wMax := by
  unfold residualGap at h
  by_cases hin : t - 2 * wNom ≥ wMin ∧ t - 2 * wNom ≤ wMax
  · rw [if_pos hin] at h
    simp at h
    omega
  · simp [hin] at h

/-- A valid corridor sits inside the thin regime at its doubled width: the
    modulation gate fires for exactly the corridors the model covers
    (variable_width.rs gates on `is_thin_region`). -/
theorem thin_region_holds_for_valid_corridor (c : Corridor)
    (h : c.wMin ≤ c.width ∧ c.width ≤ c.wMax) :
    thinRegion c.wMin c.wMax (2 * c.width) = true := by
  unfold thinRegion
  simp
  omega

/-! ## 3. Concrete bridge pins (µm, defaults wMin = 250, wMax = 650, wNom = 450) -/

theorem thin_pin_500 : thinRegion 250 650 500 = true := by decide
theorem thin_pin_499 : thinRegion 250 650 499 = false := by decide
theorem thin_pin_1300 : thinRegion 250 650 1300 = true := by decide
theorem thin_pin_1301 : thinRegion 250 650 1301 = false := by decide
theorem thin_pin_1500 : thinRegion 250 650 1500 = false := by decide

theorem gap_pin_1200 : residualGap 450 250 650 1200 = some 300 := by decide
theorem gap_pin_1000 : residualGap 450 250 650 1000 = none := by decide
theorem gap_pin_1750 : residualGap 450 250 650 1750 = none := by decide
theorem gap_pin_1400 : residualGap 450 250 650 1400 = some 500 := by decide

/-- Slots of width 1.2 / 2.0 / 2.4 mm put the bead vertex at min-distance
    600 / 1000 / 1200 µm from the walls; the modulated width is half of that
    clamped into [250, 650] → 300 / 500 / 600. -/
theorem modulate_pin_300 : modulate { width := 300, wMin := 250, wMax := 650 } = 300 := by decide
theorem modulate_pin_500 : modulate { width := 500, wMin := 250, wMax := 650 } = 500 := by decide
theorem modulate_pin_600 : modulate { width := 600, wMin := 250, wMax := 650 } = 600 := by decide

/-- Clamp envelope of a desired width into the legal range. -/
theorem clamp_pin_low : clampBead { width := 400, wMin := 250, wMax := 650 } 100 = 250 := by decide
theorem clamp_pin_high : clampBead { width := 400, wMin := 250, wMax := 650 } 800 = 650 := by decide
theorem clamp_pin_inside : clampBead { width := 400, wMin := 250, wMax := 650 } 400 = 400 := by decide

end TesseraSliceSpec
