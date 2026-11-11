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

end TesseraSliceSpec
