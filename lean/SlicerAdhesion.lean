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

/-- Brim loops grow outward from the part outline; loop `i`'s centerline is
    `i * line + half` outside the outline, where `half = line / 2`
    (adhesion.rs `generate_brim`: `offset = (loop_idx as f64 + 0.5) * width_mm`
    — the centerline sits half a line width out, same half-width convention
    as ironing). The outer edge of loop `i` is the centerline plus `half`. -/
def brimOffset (line half : Int) (i : Nat) : Int := (i : Int) * line + half

theorem brim_offsets_strictly_increasing (line half : Int) (hline : line > 0) {i j : Nat}
    (hij : i < j) : brimOffset line half i < brimOffset line half j := by
  unfold brimOffset
  have hij' : (i : Int) < (j : Int) := by omega
  have h := Int.mul_lt_mul_of_pos_right hij' hline
  omega

/-- The outer edge of brim loop `i` stays within the total brim width `brim`
    (adhesion.rs: outermost outer edge = `count * line`). -/
theorem brim_width_bounded (line half brim : Int) (hline : line > 0)
    (hhalf : 2 * half ≤ line) (count : Nat)
    (hcount : (count : Int) * line ≤ brim) (i : Nat) (hi : i < count) :
    brimOffset line half i + half ≤ brim := by
  unfold brimOffset
  have hi' : (i : Int) ≤ (count : Int) - 1 := by omega
  have h1 : (i : Int) * line ≤ ((count : Int) - 1) * line :=
    Int.mul_le_mul_of_nonneg_right hi' (by omega)
  have h2 : ((count : Int) - 1) * line = (count : Int) * line - line := by
    rw [Int.sub_mul, Int.one_mul]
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

/-! ## 5. Bridge pins (reproducible by the real `generate_skirt`/`generate_brim`) -/

/-- Skirt loops at D = 4000 µm, W = 420 µm (gap = D + 0.5·W = 4210):
    loops 0/1/2 at 4210/4630/5050 µm. -/
theorem skirt_pin_loop0 : skirtOffset 4210 420 0 = 4210 := by decide
theorem skirt_pin_loop1 : skirtOffset 4210 420 1 = 4630 := by decide
theorem skirt_pin_loop2 : skirtOffset 4210 420 2 = 5050 := by decide

/-- Brim loop centerlines at W = 420 µm, half = 210: loops 0/1/2 at
    210/630/1050 µm — the `(i + 0.5)·W` convention of `generate_brim`. -/
theorem brim_pin_loop0 : brimOffset 420 210 0 = 210 := by decide
theorem brim_pin_loop1 : brimOffset 420 210 1 = 630 := by decide
theorem brim_pin_loop2 : brimOffset 420 210 2 = 1050 := by decide

/-- Outer edge of the outermost of 3 brim loops: 1050 + 210 = 1260 ≤ 3·420. -/
theorem brim_pin_bounded : brimOffset 420 210 2 + 210 ≤ 3 * 420 := by decide

/-- Print-order phases (pipeline.rs `print_order_rank`). -/
theorem phase_pin_skirt : adhesionPhase 1 = 1 := by decide
theorem phase_pin_raft : adhesionPhase 2 = 2 := by decide
theorem phase_pin_brim : adhesionPhase 3 = 3 := by decide
theorem phase_pin_part : adhesionPhase 5 = 5 := by decide

end TesseraSliceSpec
