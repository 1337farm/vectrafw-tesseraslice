/-
CLAIM-310: contour-stitching candidate selection — the zero-distance
early exit.

`stitch_segments_topological_fixed_point` (mesh_slicer.rs) extends each chain
by scanning candidate endpoints in 3×3 grid-cell neighborhoods and keeping the
FIRST strict minimum of the Euclidean distance (`dist < best_dist`, a left
fold over the candidate stream). When a candidate is found at distance
exactly 0 — the common exact-endpoint case, since both endpoints of a
stitched pair come from the same triangle-plane intersection arithmetic — no
candidate visited later can beat it: distances are non-negative, so the
strict `<` update fails at equality, and the scan can stop immediately
without changing the winner.

Model (core-only, Int squared distances in µm² — the CLAIM-300 distSq
discipline; comparing squared distances selects the same first strict
minimum as comparing distances because sqrt is strictly monotone on the
non-negatives and equality is preserved):

- `argminFold best xs` models the Rust `best_candidate` update exactly: a
  LEFT fold, earlier candidates win ties (strict `<`).
- `argminFold_append` : folding over a concatenation = folding the tail from
  the folded prefix — the scan-order composition law.
- `distSq_nonneg` : the physical lower bound (distance² ≥ 0).
- KEY THEOREM `argmin_zero_is_final` : if the prefix scan's best has
  distance 0 (and all candidates are distSq values, hence ≥ 0), appending any
  further candidates cannot change the selection — the proof obligation of
  the early exit.
- Executable pins (plain `decide`, axiom-free).
-/

namespace TesseraSliceSpec

/-- Squared distance in µm² between grid points: `(dx)² + (dy)²`. -/
def stitchDistSq (dx dy : Int) : Int := dx * dx + dy * dy

theorem distSq_nonneg (dx dy : Int) : 0 ≤ stitchDistSq dx dy := by
  unfold stitchDistSq
  have h1 : 0 ≤ dx * dx := by
    by_cases h : 0 ≤ dx
    · have := Int.mul_nonneg h h
      omega
    · have hn : 0 ≤ -dx := by omega
      have h2 := Int.mul_nonneg hn hn
      have h3 : -dx * -dx = dx * dx := Int.neg_mul_neg dx dx
      omega
  have h4 : 0 ≤ dy * dy := by
    by_cases h : 0 ≤ dy
    · have := Int.mul_nonneg h h
      omega
    · have hn : 0 ≤ -dy := by omega
      have h2 := Int.mul_nonneg hn hn
      have h3 : -dy * -dy = dy * dy := Int.neg_mul_neg dy dy
      omega
  omega

/-- The Rust `best_candidate` update, verbatim: a LEFT fold over the
candidate stream `(idx, stitchDistSq)`, replacing the best only on a STRICTLY
smaller distance — earlier candidates win ties, exactly as the
`dist < best_candidate.unwrap().2` comparison does. -/
def argminFold (best : Nat × Int) (xs : List (Nat × Int)) : Nat × Int :=
  match xs with
  | [] => best
  | x :: rest => if x.2 < best.2 then argminFold x rest else argminFold best rest

/-- Scan-order composition: folding over `xs ++ ys` from `best` is folding
over `ys` from the prefix result. -/
theorem argminFold_append : ∀ (xs ys : List (Nat × Int)) (best : Nat × Int),
    argminFold best (xs ++ ys) = argminFold (argminFold best xs) ys := by
  intro xs ys best
  induction xs generalizing best with
  | nil => simp [argminFold]
  | cons x rest ih =>
    by_cases h : x.2 < best.2
    · simp only [List.cons_append, argminFold]
      rw [if_pos h, if_pos h]
      exact ih x
    · simp only [List.cons_append, argminFold]
      rw [if_neg h, if_neg h]
      exact ih best

/-- KEY THEOREM (the early exit): if the running best has distance 0 and
every remaining candidate is a stitchDistSq value (hence non-negative), the fold
returns the best unchanged — no later candidate can strictly beat zero. -/
theorem argminFold_zero_stable : ∀ (ys : List (Nat × Int)) (best : Nat × Int),
    best.2 = 0 → (∀ x ∈ ys, x.2 ≥ 0) → argminFold best ys = best := by
  intro ys best hb hall
  induction ys with
  | nil => rfl
  | cons x rest ih =>
    have hx0 : x.2 ≥ 0 := hall x (List.mem_cons_self ..)
    have hrest : ∀ y ∈ rest, y.2 ≥ 0 := by
      intro y hy
      exact hall y (List.mem_cons_of_mem _ hy)
    have hnotlt : ¬(x.2 < best.2) := by omega
    show (if x.2 < best.2 then argminFold x rest else argminFold best rest) = best
    rw [if_neg hnotlt]
    exact ih hrest

/-- COROLLARY (the exact early-exit obligation): a prefix scan that reached
distance 0 is final — the full scan equals the truncated scan. -/
theorem argmin_zero_is_final : ∀ (xs ys : List (Nat × Int)) (best : Nat × Int) (i : Nat),
    (∀ x ∈ ys, x.2 ≥ 0) →
    argminFold best xs = (i, 0) →
    argminFold best (xs ++ ys) = (i, 0) := by
  intro xs ys best i hall hxs
  rw [argminFold_append, hxs]
  exact argminFold_zero_stable ys (i, 0) rfl hall

/-- Executable pins (plain `decide`, axiom-free). -/
theorem stitch_argmin_pins :
    argminFold (9, 9) [(7, 3), (2, 1), (5, 4)] = (2, 1)
    ∧ argminFold (9, 9) [(7, 1), (2, 0), (5, 4)] = (2, 0)
    ∧ argminFold (3, 2) [] = (3, 2)
    ∧ argminFold (9, 9) [(7, 3), (2, 3)] = (7, 3)
    ∧ stitchDistSq 3 4 = 25
    ∧ stitchDistSq 0 0 = 0
    ∧ 0 ≤ stitchDistSq (-3) 4 := by
  decide

/- CLAIM-336: squared-distance candidate selection. The Rust scan now
compares `dist_sq <= MAX_STITCH_GAP_MM * MAX_STITCH_GAP_MM` and
`dist_sq < best_sq` instead of calling `sqrt_f64` per candidate (same for
the loop-closure check against `MAX_CLOSURE_GAP_MM²`). sqrt is strictly
monotone on the non-negatives, so for non-negative values
`a ≤ b ↔ a² ≤ b²`, `a < b ↔ a² < b²`, and `a = 0 ↔ a² = 0` — every
comparison decision, hence the first-strict-minimum winner of the fold,
is unchanged. Model: squared distances in µm², where the gates are exact:
0.25 mm = 250 µm → 62500 µm², 0.5 mm = 500 µm → 250000 µm². -/

/-- Squaring reflects order on Nat: `a*a ≤ b*b ↔ a ≤ b` (sqrt monotone
on non-negatives, inverted). -/
theorem sq_le_iff {a b : Nat} : a * a ≤ b * b ↔ a ≤ b :=
  Nat.mul_self_le_mul_self_iff

/-- Squaring reflects strict order on Nat. -/
theorem sq_lt_iff {a b : Nat} : a * a < b * b ↔ a < b :=
  Nat.mul_self_lt_mul_self_iff

/-- Zero is exactly the zero of the square: `a*a = 0 ↔ a = 0` — the
`best.2 == 0.0` early-exit test, unchanged in squared form. -/
theorem sq_eq_zero_iff {a : Nat} : a * a = 0 ↔ a = 0 := by
  rw [Nat.mul_eq_zero]
  constructor
  · rintro (h | h) <;> exact h
  · intro h; exact Or.inl h

/-- Executable pins: gap gate at the exact boundary (150²+200² = 62500 =
(250 µm)², included by `≤`), one µm² over (excluded); closure gate
(300²+400² = 250000 = (500 µm)²); argmin fold over squared distances with
a boundary candidate winning and a zero candidate preempting everything;
order-reflection pins. -/
theorem stitch_sq_pins :
    stitchDistSq 150 200 = 62500
    ∧ stitchDistSq 151 200 = 62801
    ∧ stitchDistSq 300 400 = 250000
    ∧ stitchDistSq 301 400 = 250601
    ∧ argminFold (9, 62501) [(7, 62500), (2, 62501), (5, 70000)] = (7, 62500)
    ∧ argminFold (9, 62500) [(7, 62501), (2, 62500)] = (9, 62500)
    ∧ argminFold (9, 62500) [(7, 62501), (2, 62499)] = (2, 62499)
    ∧ argminFold (9, 250001) [(4, 250000), (1, 0), (3, 7)] = (1, 0)
    ∧ ((150 ≤ 250) = (stitchDistSq 150 0 ≤ stitchDistSq 250 0))
    ∧ ((7 * 7 = 0) = (7 = 0)) := by
  decide

end TesseraSliceSpec
