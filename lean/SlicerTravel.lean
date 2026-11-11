/-!
# SlicerTravel — Travel Planner & 2-Opt Ordering Formalization (TesseraSlice)

Models `travel_planner.rs`: beads on a layer are visited in an order minimizing
travel distance. Nearest-neighbour picks the closest next bead; 2-opt reverses a
sub-sequence when it shortens the path. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Distance and path length -/

/-- Absolute value on Int (core has `natAbs`; this is the signed version). -/
def absI (x : Int) : Int := if x < 0 then -x else x

theorem absI_neg (x : Int) : absI (-x) = absI x := by
  unfold absI
  omega

/-- Manhattan distance (µm). -/
def dist (a b : Int × Int) : Int := absI (a.1 - b.1) + absI (a.2 - b.2)

theorem dist_comm (a b : Int × Int) : dist a b = dist b a := by
  unfold dist
  rw [show a.1 - b.1 = -(b.1 - a.1) by omega, show a.2 - b.2 = -(b.2 - a.2) by omega]
  simp [absI_neg]

/-- Length of the open path visiting `pts` in order from `start`. -/
def pathLen (start : Int × Int) (pts : List (Int × Int)) : Int :=
  match pts with
  | [] => 0
  | p :: rest => dist start p + pathLen p rest

/-! ## 2. 2-opt gain (4-point path) -/

/-- Reversing the middle two points `b c` of the path `a→b→c→d` into `a→c→b→d`
    changes the length by `(dist a c + dist b d) - (dist a b + dist c d)`;
    if that is negative, the reversed path is strictly shorter. -/
theorem two_opt_gain (a b c d : Int × Int)
    (h : dist a c + dist b d < dist a b + dist c d) :
    pathLen a [c, b, d] < pathLen a [b, c, d] := by
  simp [pathLen]
  rw [dist_comm c b]
  omega

/-! ## 3. Nearest-neighbour first hop is minimal -/

theorem nearest_is_min (cur nn : Int × Int) (cand : List (Int × Int))
    (h : ∀ q ∈ cand, dist cur nn ≤ dist cur q) (q : Int × Int)
    (hq : q ∈ cand) : dist cur nn ≤ dist cur q :=
  h q hq

/-! ## 4. Order lock (GAP-L13): locked order is never reversed by 2-opt -/

/-- A 2-opt pass that would reverse a locked order is rejected. -/
def twoOptAllowed (locked reverses : Bool) : Bool := !locked || !reverses

theorem locked_order_never_reversed (locked rev : Bool) (h : locked = true) :
    twoOptAllowed locked rev = true → rev = false := by
  intro h2
  unfold twoOptAllowed at h2
  rw [h] at h2
  simp only [Bool.not_true, Bool.false_or, Bool.not_eq_true] at h2
  cases rev <;> simp_all

/-! ## 5. Concrete pin: path 0→10→20→30 = 30; 2-opt 0→30→10→20 = 60 -/
theorem path_len_pin : pathLen (0, 0) [(10, 0), (20, 0), (30, 0)] = 30 ∧
    pathLen (0, 0) [(30, 0), (10, 0), (20, 0)] = 60 := by
  decide

end TesseraSliceSpec
