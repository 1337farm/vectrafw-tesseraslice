/-!
# SlicerWallWinding — Ring Orientation, Nesting Parity & Offset Clamp (TesseraSlice)

Models the contour-orientation and offset-distance core of
`adhesion.rs` / `pipeline.rs` / `polygon_clipper.rs`: a closed ring is
classified outer vs hole by the sign of its shoelace signed area
(`signed_area_mm2 > 0` outer, `<= 0` hole/degenerate and skipped), hole vs
solid islands are discriminated by nesting-depth parity, and inward offset
distances are clamped to `[lo, hi]`. Pure Lean 4 core (Int, omega/decide).
-/

namespace TesseraSliceSpec

/-! ## 1. Integer shoelace: cross product and closed-ring doubled area -/

/-- Twice the signed area contribution of the directed edge `a → b`
    (the 2D cross product of the two vertex position vectors). -/
def crossP (a b : Int × Int) : Int := a.1 * b.2 - a.2 * b.1

/-- The cross product is antisymmetric: `crossP a b + crossP b a = 0`. -/
theorem crossP_swap_zero (a b : Int × Int) : crossP a b + crossP b a = 0 := by
  simp only [crossP]
  rw [Int.mul_comm a.1 b.2, Int.mul_comm a.2 b.1]
  generalize hp : b.2 * a.1 = p
  generalize hq : b.1 * a.2 = q
  omega

/-- A degenerate directed edge (identical endpoints) contributes zero. -/
theorem crossP_self_zero (v : Int × Int) : crossP v v = 0 := by
  simp only [crossP]
  rw [Int.mul_comm v.1 v.2]
  generalize hp : v.2 * v.1 = p
  omega

/-- Shoelace walk over a closed ring: accumulate `crossP` over consecutive
    vertices and close the loop with the wrap-around edge back to `first`. -/
def loopArea (first prev : Int × Int) : List (Int × Int) → Int
  | [] => crossP prev first
  | cur :: rest => crossP prev cur + loopArea first cur rest

/-- Twice the signed area of a closed polygon ring (shoelace formula).
    Positive = counter-clockwise outer contour, negative = clockwise hole. -/
def signedArea2 (ring : List (Int × Int)) : Int :=
  match ring with
  | [] => 0
  | v0 :: vs => loopArea v0 v0 vs

theorem signedArea2_nil : signedArea2 [] = 0 := rfl

/-- A single-vertex "ring" is degenerate: zero area. -/
theorem signedArea2_singleton_zero (v : Int × Int) : signedArea2 [v] = 0 := by
  simp only [signedArea2, loopArea]
  exact crossP_self_zero v

/-- A two-vertex "ring" (degenerate sliver) is degenerate: zero area —
    the two directed edges cancel exactly. -/
theorem signedArea2_pair_zero (a b : Int × Int) : signedArea2 [a, b] = 0 := by
  simp only [signedArea2, loopArea]
  exact crossP_swap_zero a b

/-! ## 2. Orientation pins: CCW rectangle vs CW rectangle -/

/-- CCW unit square (side 4): doubled area `+32` (area 16). -/
theorem ccw_rectangle_area2_pin :
    signedArea2 [(0, 0), (4, 0), (4, 4), (0, 4)] = 32 := by
  decide

/-- The same square traversed CW: doubled area `-32` (exact negation). -/
theorem cw_rectangle_area2_pin :
    signedArea2 [(0, 0), (0, 4), (4, 4), (4, 0)] = -32 := by
  decide

/-- Right triangle with legs 2: doubled area `+4` (area 2). -/
theorem ccw_triangle_area2_pin :
    signedArea2 [(0, 0), (2, 0), (0, 2)] = 4 := by
  decide

/-! ## 3. Orientation classification (mirrors `adhesion.rs` signed-area guard) -/

/-- Outer contour test: strictly positive signed area (CCW winding). -/
def isOuterContour (ring : List (Int × Int)) : Bool :=
  decide (signedArea2 ring > 0)

/-- Hole contour test: strictly negative signed area (CW winding).
    Degenerate (`= 0`) contours classify as neither and are skipped. -/
def isHoleContour (ring : List (Int × Int)) : Bool :=
  decide (signedArea2 ring < 0)

/-- A CCW rectangle classifies as outer and only outer. -/
theorem ccw_rectangle_classifies :
    isOuterContour [(0, 0), (4, 0), (4, 4), (0, 4)] = true ∧
      isHoleContour [(0, 0), (4, 0), (4, 4), (0, 4)] = false := by
  unfold isOuterContour isHoleContour
  decide

/-- A CW rectangle classifies as hole and only hole. -/
theorem cw_rectangle_classifies :
    isHoleContour [(0, 0), (0, 4), (4, 4), (4, 0)] = true ∧
      isOuterContour [(0, 0), (0, 4), (4, 4), (4, 0)] = false := by
  unfold isOuterContour isHoleContour
  decide

/-- Soundness: a contour classified outer is never classified hole
    (the strict `> 0` / `< 0` guards are disjoint). -/
theorem outer_not_hole (ring : List (Int × Int)) (h : isOuterContour ring = true) :
    isHoleContour ring = false := by
  simp only [isOuterContour, decide_eq_true_eq] at h
  simp only [isHoleContour, decide_eq_false_iff_not]
  omega

/-- Zero-area contours (degenerate slivers) classify as neither outer nor
    hole — mirroring the `signed_area_mm2 <= 0.0` skip guard. -/
theorem zero_area_classifies_neither (ring : List (Int × Int))
    (h : signedArea2 ring = 0) :
    isOuterContour ring = false ∧ isHoleContour ring = false := by
  unfold isOuterContour isHoleContour
  rw [h]
  exact ⟨rfl, rfl⟩

/-- Corollary: two-vertex degenerate rings are always skipped. -/
theorem degenerate_pair_classifies_neither (a b : Int × Int) :
    isOuterContour [a, b] = false ∧ isHoleContour [a, b] = false :=
  zero_area_classifies_neither [a, b] (signedArea2_pair_zero a b)

/-! ## 4. Nesting-depth parity (hole vs solid island discrimination) -/

/-- Odd nesting depth = hole contour; even depth = solid island. -/
def isHoleDepth (depth : Int) : Bool := depth % 2 == 1

/-- Descending one nesting level always flips the hole/solid classification. -/
theorem nesting_depth_flips (depth : Int) :
    isHoleDepth depth = !isHoleDepth (depth + 1) := by
  unfold isHoleDepth
  have h : depth % 2 = 0 ∨ depth % 2 = 1 := by omega
  rcases h with h | h
  · have h2 : (depth + 1) % 2 = 1 := by omega
    simp [h, h2]
  · have h2 : (depth + 1) % 2 = 0 := by omega
    simp [h, h2]

/-- Pins: depth 1 (letter exterior) = hole, depth 2 (counter island) =
    solid, depth 0 (top level) = solid. -/
theorem nesting_depth_pins :
    isHoleDepth 1 = true ∧ isHoleDepth 2 = false ∧ isHoleDepth 0 = false := by
  unfold isHoleDepth
  decide

/-! ## 5. Inward offset distance clamp -/

/-- Inward offset distances are clamped to `[lo, hi]` (offset pass keeps
    the bead spacing inside the calibrated envelope). -/
def clampOffset (d lo hi : Int) : Int :=
  if d < lo then lo else if d > hi then hi else d

/-- The clamp result always lies within `[lo, hi]` (requires `lo ≤ hi`). -/
theorem clampOffset_bounds (d lo hi : Int) (hlo : lo ≤ hi) :
    lo ≤ clampOffset d lo hi ∧ clampOffset d lo hi ≤ hi := by
  unfold clampOffset
  by_cases h1 : d < lo
  · simp [h1]; omega
  · by_cases h2 : d > hi
    · simp [h1, h2]; omega
    · simp [h1, h2]; omega

/-- An in-bounds distance passes through the clamp unchanged. -/
theorem clampOffset_identity (d lo hi : Int) (h1 : lo ≤ d) (h2 : d ≤ hi) :
    clampOffset d lo hi = d := by
  unfold clampOffset
  have h3 : ¬ (d < lo) := by omega
  have h4 : ¬ (d > hi) := by omega
  simp [h3, h4]

/-- Pins: below-range clamps up, above-range clamps down, in-range
    passes through (`lo = 1`, `hi = 4` envelope). -/
theorem clampOffset_pin :
    clampOffset 7 1 4 = 4 ∧ clampOffset (-2) 1 4 = 1 ∧ clampOffset 3 1 4 = 3 := by
  unfold clampOffset
  decide

/-! ## 6. Vertex-reversal sign flip (grounds `ensureWinding`) -/

/-- Last vertex reached by the walk `prev → l`: the final element of `l`,
    or `prev` itself when the walk is empty. -/
def lastOf (prev : Int × Int) : List (Int × Int) → Int × Int
  | [] => prev
  | cur :: rest => lastOf cur rest

/-- First vertex of a ring, falling back to `dflt` for the empty list.
    With `dflt` set to the closing vertex this recovers the ring head. -/
def headFallback (dflt : Int × Int) : List (Int × Int) → Int × Int
  | [] => dflt
  | h :: _ => h

/-- Sum of `crossP` over the consecutive directed edges of the walk
    `prev → l` (no wrap-around edge). -/
def chainSum (prev : Int × Int) : List (Int × Int) → Int
  | [] => 0
  | cur :: rest => crossP prev cur + chainSum cur rest

theorem lastOf_append (prev : Int × Int) (l r : List (Int × Int)) :
    lastOf prev (l ++ r) = lastOf (lastOf prev l) r := by
  induction l generalizing prev with
  | nil => rfl
  | cons cur rest ih =>
    simp only [List.cons_append, lastOf]
    exact ih cur

theorem headFallback_append_single (dflt : Int × Int) (l : List (Int × Int))
    (x : Int × Int) :
    headFallback dflt (l ++ [x]) = headFallback x l := by
  cases l with
  | nil => rfl
  | cons h t => simp only [List.cons_append, headFallback]

theorem headFallback_reverse (l : List (Int × Int)) :
    ∀ dflt : Int × Int, headFallback dflt l.reverse = lastOf dflt l := by
  induction l with
  | nil => intro dflt; rfl
  | cons h t ih =>
    intro dflt
    rw [List.reverse_cons, headFallback_append_single, ih h]
    simp only [lastOf]

theorem chainSum_append (prev : Int × Int) (l r : List (Int × Int)) :
    chainSum prev (l ++ r) = chainSum prev l + chainSum (lastOf prev l) r := by
  induction l generalizing prev with
  | nil => simp [lastOf, chainSum]
  | cons cur rest ih =>
    simp only [List.cons_append, chainSum, lastOf]
    rw [ih cur]
    omega

theorem loopArea_eq_chainSum (first : Int × Int) (vs : List (Int × Int)) :
    ∀ prev : Int × Int,
      loopArea first prev vs =
        chainSum prev vs + crossP (lastOf prev vs) first := by
  induction vs with
  | nil => intro prev; simp [loopArea, chainSum, lastOf]
  | cons cur rest ih =>
    intro prev
    simp only [loopArea, chainSum, lastOf]
    rw [ih cur]
    omega

/-- Appending one closing vertex `x` to a walk extends its shoelace sum by
    the outgoing edge `last → x` and the wrap-back edge `x → first`, minus
    the direct closing edge `last → first` it replaces. -/
theorem loopArea_append_single (first prev : Int × Int) (l : List (Int × Int))
    (x : Int × Int) :
    loopArea first prev (l ++ [x]) =
      loopArea first prev l + crossP (lastOf prev l) x
        + crossP x first - crossP (lastOf prev l) first := by
  induction l generalizing prev with
  | nil => simp [loopArea, lastOf]; omega
  | cons cur rest ih =>
    simp only [List.cons_append, loopArea, lastOf]
    rw [ih cur]
    omega

/-- Appending one closing vertex `x` to a ring extends the shoelace sum by
    the two wrap-around edges (out along `lastOf x l → x`, back along
    `x → head`), minus the previously-closing edge they replace. -/
theorem signedArea2_append_single (l : List (Int × Int)) (x : Int × Int) :
    signedArea2 (l ++ [x]) =
      signedArea2 l + crossP (lastOf x l) x
        + crossP x (headFallback x l) - crossP (lastOf x l) (headFallback x l) := by
  cases l with
  | nil =>
    simp only [List.nil_append, signedArea2, loopArea, lastOf, headFallback,
      crossP_self_zero]
    omega
  | cons v0 vs => exact loopArea_append_single v0 v0 vs x

/-- Snoc form of the reversal invariant: closing the reversed walk
    `l.reverse` back to `v` negates the area of the ring `v :: l`. -/
theorem signedArea2_reverse_snoc (l : List (Int × Int)) :
    ∀ v : Int × Int, signedArea2 (l.reverse ++ [v]) = -signedArea2 (v :: l) := by
  induction l with
  | nil => intro v; simp [signedArea2, loopArea, crossP_self_zero]
  | cons h t ih =>
    intro v
    have hlast : lastOf v (t.reverse ++ [h]) = h := by
      rw [lastOf_append]
      simp [lastOf]
    have hhead : headFallback v (t.reverse ++ [h]) = lastOf h t := by
      rw [headFallback_append_single, headFallback_reverse]
    have hz1 := crossP_swap_zero h v
    have hz2 := crossP_swap_zero v (lastOf h t)
    have hz3 := crossP_swap_zero h (lastOf h t)
    have hdecomp : signedArea2 (v :: h :: t)
        = crossP v h + chainSum h t + crossP (lastOf h t) v := by
      simp only [signedArea2, loopArea]
      rw [loopArea_eq_chainSum v t h]
      omega
    have hsig : signedArea2 (h :: t) = chainSum h t + crossP (lastOf h t) h := by
      simp only [signedArea2]
      exact loopArea_eq_chainSum h t h
    rw [List.reverse_cons, signedArea2_append_single, hlast, hhead, ih h]
    rw [hdecomp, hsig]
    omega

/-- Reversing a ring's vertex order flips the sign of its shoelace area —
    the invariant `ensureWinding` relies on when forcing outer contours CCW
    and holes CW. -/
theorem signedArea2_reverse_flips (ring : List (Int × Int)) :
    signedArea2 ring.reverse = -signedArea2 ring := by
  cases ring with
  | nil => rfl
  | cons v0 vs => rw [List.reverse_cons, signedArea2_reverse_snoc]

/-- Converse soundness: a contour classified hole is never classified
    outer (the strict `< 0` / `> 0` guards are disjoint). -/
theorem hole_not_outer (ring : List (Int × Int)) (h : isHoleContour ring = true) :
    isOuterContour ring = false := by
  simp only [isHoleContour, decide_eq_true_eq] at h
  simp only [isOuterContour, decide_eq_false_iff_not]
  omega

end TesseraSliceSpec
