namespace SlicerVerify

-- A travel move between two points
structure TravelMove where
  from_x : Float
  from_y : Float
  to_x : Float
  to_y : Float
  is_retract : Bool
  is_zhop : Bool
  is_wipe : Bool
  feedrate_mm_s : Float

-- Island perimeter (simplified as bounding box)
structure Island where
  min_x : Float
  max_x : Float
  min_y : Float
  max_y : Float

-- Check if a point is inside an island's bounding box
def pt_in_island (x : Float) (y : Float) (isl : Island) : Bool :=
  x >= isl.min_x && x <= isl.max_x && y >= isl.min_y && y <= isl.max_y

-- A travel move is valid if:
-- 1. It retracts/zhops when crossing between islands, OR
-- 2. Both endpoints are inside some island (combing allowed)
def travel_move_valid (mv : TravelMove) (islands : List Island) : Bool :=
  let from_inside := islands.any (fun isl => pt_in_island mv.from_x mv.from_y isl)
  let to_inside := islands.any (fun isl => pt_in_island mv.to_x mv.to_y isl)
  let combing_ok : Bool := from_inside && to_inside
  let retract_ok : Bool := mv.is_retract || mv.is_zhop
  combing_ok || retract_ok

-- A layer's travel plan is valid if all travel moves are valid
def layer_travel_valid (moves : List TravelMove) (islands : List Island) : Prop :=
  ∀ mv ∈ moves, travel_move_valid mv islands = true

-- Theorem: a travel move with retract is always valid
theorem retract_move_valid {mv : TravelMove} {islands : List Island} (h : mv.is_retract = true) :
    travel_move_valid mv islands = true := by
  have h₁ : mv.is_retract || mv.is_zhop = true := by
    simp [h]
  have h₂ : travel_move_valid mv islands = true := by
    have h₃ : mv.is_retract || mv.is_zhop = true := h₁
    -- combing_ok || retract_ok is true since retract_ok is true
    have h₄ : (mv.is_retract || mv.is_zhop) = true := h₃
    -- Simplify: if retract_ok is true, the whole expression is true
    simp [travel_move_valid, h₄]
    <;>
    (try {
      by_cases h₅ : (islands.any (fun isl => pt_in_island mv.from_x mv.from_y isl)) = true
      by_cases h₆ : (islands.any (fun isl => pt_in_island mv.to_x mv.to_y isl)) = true
      simp_all [Bool.and, Bool.or]
    })
  exact h₂

-- Theorem: no unexplained travel moves if all valid
theorem all_valid_no_unexplained {moves : List TravelMove} {islands : List Island}
    (h : layer_travel_valid moves islands) :
    (moves.filter (fun mv => travel_move_valid mv islands = true)).length = moves.length := by
  induction moves with
  | nil => rfl
  | cons m ms ih =>
    have hm : travel_move_valid m islands = true := h m (List.Mem.head ms)
    have hms : layer_travel_valid ms islands := by
      intro x hx
      exact h x (List.mem_cons_of_mem m hx)
    rw [List.filter_cons]
    have h_dec : (decide (travel_move_valid m islands = true)) = true := by simp [hm]
    rw [h_dec]
    dsimp
    rw [ih hms]

end SlicerVerify
