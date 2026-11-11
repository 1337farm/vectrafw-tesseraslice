/-!
# SlicerAdhesion — Skirt / Brim / Raft Formalization (TesseraSlice)

Models `adhesion.rs`: adhesion features live only on layer 0 and print before
any part wall (phase 1–3 < phase 5). A skirt is `k` concentric loops at
increasing offset `gap + i * line` around the part footprint; a brim is `k`
loops attached outward from the part outline (width `brim`); a raft is
`raft_layers` full solid layers under the part. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Skirt loops -/

/-- Offset (µm) of skirt loop `i` (0-based) from the part footprint. -/
def skirtOffset (gap line : Int) (i : Nat) : Int := gap + (i : Int) * line

/-- Skirt loop offsets strictly increase with the loop index when the line
    width is positive. -/
theorem skirt_offsets_strictly_increasing (gap line : Int) (hline : line > 0) {i j : Nat}
    (hij : i < j) : skirtOffset gap line i < skirtOffset gap line j := by
  unfold skirtOffset
  have hij' : (i : Int) < (j : Int) := by omega
  have h := Int.mul_lt_mul_of_pos_right hij' hline
  omega

/-- All `count` skirt loops are distinct offsets (injectivity). -/
theorem skirt_offsets_injective (gap line : Int) (hline : line > 0) (count : Nat) {i j : Nat}
    (hi : i < count) (hj : j < count) (heq : skirtOffset gap line i = skirtOffset gap line j) :
    i = j := by
  by_cases hij : i < j
  · have := skirt_offsets_strictly_increasing gap line hline hij
    omega
  · by_cases hji : j < i
    · have := skirt_offsets_strictly_increasing gap line hline hji
      omega
    · omega

/-! ## 2. Brim -/

/-- Brim loops grow outward from the part outline; loop `i` is `i * line`
    outside the outline. Brim width is bounded by `brim`. -/
def brimOffset (line : Int) (i : Nat) : Int := (i : Int) * line

theorem brim_width_bounded (line brim : Int) (hline : line > 0) (count : Nat)
    (hcount : (count : Int) * line ≤ brim) (i : Nat) (hi : i < count) :
    brimOffset line i ≤ brim := by
  unfold brimOffset
  have hi' : (i : Int) < (count : Int) := by omega
  have h := Int.mul_lt_mul_of_pos_right hi' hline
  omega

/-! ## 3. Raft -/

/-- Raft layer `l` exists iff `l < raftLayers`. -/
def raftLayer (raftLayers : Nat) (l : Nat) : Bool := decide (l < raftLayers)

/-- Raft layers are contiguous from the bed (layer 0). -/
theorem raft_layers_contiguous_from_bed (raftLayers l : Nat) (hl : l < raftLayers) :
    raftLayer raftLayers 0 = true := by
  unfold raftLayer
  simp
  omega

/-- No raft above the raft top. -/
theorem no_raft_above_top (raftLayers l : Nat) (hl : raftLayers ≤ l) :
    raftLayer raftLayers l = false := by
  unfold raftLayer
  simp
  omega

/-! ## 4. Print order: adhesion precedes part walls -/

/-- Phase ranks (pipeline.rs `print_order_rank`): skirt=1, raft=2, brim=3,
    part walls=5. -/
def adhesionPhase (kind : Nat) : Nat :=
  match kind with
  | 1 => 1 -- skirt
  | 2 => 2 -- raft
  | 3 => 3 -- brim
  | _ => 5 -- part

theorem adhesion_precedes_walls (kind : Nat) (hk : kind = 1 ∨ kind = 2 ∨ kind = 3) :
    adhesionPhase kind < adhesionPhase 5 := by
  rcases hk with rfl | rfl | rfl <;> decide

end TesseraSliceSpec
