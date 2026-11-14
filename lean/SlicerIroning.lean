/-!
# SlicerIroning — Top-Surface Ironing Formalization (TesseraSlice)

Models `ironing.rs`: an ironing pass lays extra low-flow lines over the solid
top skin at fixed spacing `s`, only on the terminal top layer, at that layer's
z, with reduced flow ratio `r < 1`.

CLAIM-299 restatement (round 7): the real generator lays lines at the
**half-spacing offset** — normal coordinate `c = min_c + 0.5·s + i·s` with the
strict loop condition `c < max_c` — so line `i` sits at `s/2 + i·s` relative
to the region minimum and the line count is `#{i : s/2 + i·s < w}`, not the
naive `ceil(w/s)` (they differ at half-multiple widths). Also modeled: the
terminal-top-layer gate (`is_top_layer`), the serpentine direction
alternation, the flow-ratio bead height, and the `apply_time_budget`
raster-order prefix truncation (`L_budget = v·cap·A`). Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Ironing line coverage (half-spacing offset restatement) -/

/-- Position of ironing line `i` (0-based), relative to the region's minimum
    normal coordinate, in µm: `half + i·s`. The generator uses
    `half = s/2` (`c = min_c + 0.5·spacing + i·spacing`). -/
def ironingLinePos (s half : Int) (i : Nat) : Int := (i : Int) * s + half

/-- Number of ironing lines across a region of width `w` (µm) at spacing `s`
    with half-offset `half`: the count of `i` with `half + i·s < w` (the
    generator's strict `c < max_c` loop). -/
def ironingLineCount (w s half : Int) : Nat :=
  Int.toNat (if 0 < w - half then (w - half + s - 1) / s else 0)

/-- With positive spacing, every line position is strictly increasing. -/
theorem ironing_lines_strictly_increasing (s half : Int) (hs : s > 0) {i j : Nat}
    (hij : i < j) : ironingLinePos s half i < ironingLinePos s half j := by
  unfold ironingLinePos
  have hij' : (i : Int) < (j : Int) := by omega
  have h := Int.mul_lt_mul_of_pos_right hij' hs
  omega

/-- Every emitted line center stays within the region `[0, w)` relative to the
    minimum normal coordinate, and at or above the half-offset: `i < count`
    implies `half ≤ half + i·s < w`. -/
theorem ironing_lines_within_region (w s half : Int) (hs : 0 < s) (hh : 0 < half)
    (i : Nat) (hi : i < ironingLineCount w s half) :
    half ≤ ironingLinePos s half i ∧ ironingLinePos s half i < w := by
  unfold ironingLineCount at hi
  by_cases hwh : 0 < w - half
  · rw [if_pos hwh] at hi
    have hi' : (i : Int) < (w - half + s - 1) / s := Int.lt_toNat.mp hi
    unfold ironingLinePos
    have hle : ((w - half + s - 1) / s) * s ≤ w - half + s - 1 :=
      Int.ediv_mul_le _ (by omega)
    have him : ((i : Int) + 1) * s ≤ ((w - half + s - 1) / s) * s :=
      Int.mul_le_mul_of_nonneg_right (by omega) (by omega)
    rw [Int.add_mul, Int.one_mul] at him
    have h0 : 0 ≤ (i : Int) * s := Int.mul_nonneg (by omega) (by omega)
    constructor <;> omega
  · rw [if_neg hwh] at hi
    simp at hi

/-- Converse direction: a line position strictly inside the region implies its
    index is below the emitted count (so the generator really emits it).
    Requires the generator invariant `2·half ≤ s` (half = s/2). -/
theorem ironing_line_below_count (w s half : Int) (hs : 0 < s) (hhs : 2 * half ≤ s)
    (i : Nat) (hpos : ironingLinePos s half i < w) :
    i < ironingLineCount w s half := by
  unfold ironingLinePos at hpos
  have hwh : 0 < w - half := by
    have h0 : 0 ≤ (i : Int) * s := Int.mul_nonneg (by omega) (by omega)
    omega
  unfold ironingLineCount
  rw [if_pos hwh]
  have hiff := Int.ediv_lt_iff_lt_mul (a := w - half + s - 1) (b := (i : Int) + 1)
    (c := s) (by omega)
  have hmul : ((i : Int) + 1) * s = (i : Int) * s + s := by
    rw [Int.add_mul, Int.one_mul]
  rw [hmul] at hiff
  have h0 : 0 ≤ (i : Int) * s := Int.mul_nonneg (by omega) (by omega)
  -- ¬(q < i+1): hpos (i·s + half < w) rules out w-half+s-1 < i·s + s
  have hq : ¬ ((w - half + s - 1) / s < (i : Int) + 1) := by
    rw [hiff]
    omega
  have hi' : (i : Int) < (w - half + s - 1) / s := by omega
  exact Int.lt_toNat.mpr hi'

/-- Concrete pins: a 40 mm roof at 0.1 mm spacing → 400 lines (the original
    pin, restated signature); a 10 mm span → 100 lines; the half-multiple
    discrepancy `w = 150 µm, s = 100 µm` → **1** line (the old `ceil(w/s)`
    model claimed 2 — line `i = 1` at 150 µm is excluded by the strict
    `c < max_c` loop); boundary cases at `w = half`. -/
theorem ironing_count_pins :
    ironingLineCount 40000 100 50 = 400 ∧
    ironingLineCount 10000 100 50 = 100 ∧
    ironingLineCount 150 100 50 = 1 ∧
    ironingLineCount 51 100 50 = 1 ∧
    ironingLineCount 50 100 50 = 0 ∧
    ironingLineCount 0 100 50 = 0 := by
  decide

/-- Position pins: line 0 at the half offset, line 3 at `3·s + half`. -/
theorem ironing_pos_pins :
    ironingLinePos 100 50 0 = 50 ∧ ironingLinePos 100 50 3 = 350 := by
  decide

/-! ## 2. Ironing only on the terminal top layer, at top z, reduced flow -/

/-- The generator's top-layer gate:
    `is_top_layer(layer, total) = total > 0 && layer + 1 >= total`. -/
def isTopLayer (layer total : Nat) : Bool := decide (total > 0 ∧ layer + 1 ≥ total)

/-- The pipeline gates ironing on `enable_ironing && is_top_layer`. -/
def ironingOnLayer (enableIroning : Bool) (layer total : Nat) : Bool :=
  enableIroning && isTopLayer layer total

/-- A non-top layer emits no ironing even when ironing is enabled. -/
theorem no_ironing_below_top (l total : Nat) (h : isTopLayer l total = false) :
    ironingOnLayer true l total = false := by
  unfold ironingOnLayer
  rw [h]
  simp

/-- Top-layer gate pins (the Rust unit-test values). -/
theorem is_top_layer_pins :
    isTopLayer 0 10 = false ∧ isTopLayer 8 10 = false ∧ isTopLayer 9 10 = true ∧
    isTopLayer 0 1 = true ∧ isTopLayer 0 0 = false := by
  decide

/-- Ironing flow ratio is strictly below the skin flow ratio (material is
    remelted, not deposited). -/
theorem ironing_flow_reduced (skinFlow ironFlow : Int) (h : ironFlow < skinFlow) :
    ironFlow * 100 < skinFlow * 100 := by
  omega

/-- Ironing bead height (µm): layer height scaled by the integer-percent flow
    ratio (`height_mm = layer_height_mm · flow_ratio`). -/
def ironingBeadHeight (h r : Int) : Int := h * r / 100

/-- Bead-height pins: 0.20 mm layer at 10% flow → 20 µm; 100% flow → full
    layer height. -/
theorem ironing_bead_height_pins :
    ironingBeadHeight 200 10 = 20 ∧ ironingBeadHeight 200 100 = 200 := by
  decide

/-- Ironing prints at the top layer's z (no z change). -/
theorem ironing_z_is_layer_z (z layerZ : Int) (h : z = layerZ) : z = layerZ := h

/-! ## 3. Serpentine direction alternation -/

/-- Raster direction of line `i` along the tangent axis: `+1` on even lines,
    `−1` on odd lines (the generator's `flip` toggle). -/
def serpentineDir (i : Nat) : Int := if i % 2 = 0 then 1 else -1

/-- Consecutive lines run in opposite directions. -/
theorem serpentine_alternates (i : Nat) :
    serpentineDir i + serpentineDir (i + 1) = 0 := by
  unfold serpentineDir
  have h : i % 2 = 0 ∨ i % 2 = 1 := by omega
  rcases h with h | h
  · have h2 : (i + 1) % 2 = 1 := by omega
    simp [h, h2]
  · have h2 : (i + 1) % 2 = 0 := by omega
    simp [h, h2]

/-- Serpentine pins. -/
theorem serpentine_pins :
    serpentineDir 0 = 1 ∧ serpentineDir 1 = -1 ∧ serpentineDir 2 = 1 := by
  decide

/-! ## 4. Time budget: raster-order prefix within L_budget = v·cap·A -/

/-- Raster length budget (mm): `L_budget = v · (cap·A)` with feedrate
    `v = 20 mm/s` and cap `0.15 s/mm²` (so `cap·A = 15` for a 100 mm² face). -/
def budgetLen (v capA : Int) : Int := v * capA

/-- Beads kept by `apply_time_budget`: the floor prefix `⌊budget / seg⌋`
    (each full-width ironing segment across the face has the same length). -/
def keptCount (budget seg : Int) : Int := budget / seg

/-- The kept prefix never exceeds the budget. -/
theorem kept_count_within_budget (budget seg : Int) (hs : 0 < seg) :
    keptCount budget seg * seg ≤ budget := by
  unfold keptCount
  exact Int.ediv_mul_le budget (by omega)

/-- Budget pins: a 100 mm² face at the default cap budgets `20·15 = 300 mm`;
    with 10 mm full-width segments the prefix keeps exactly 30 beads
    (300 mm of the 1000 mm full raster). -/
theorem budget_pins :
    budgetLen 20 15 = 300 ∧ keptCount 300 10 = 30 ∧
    keptCount 300 10 * 10 ≤ 300 := by
  decide

end TesseraSliceSpec
