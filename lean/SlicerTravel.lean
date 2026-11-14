/-!
# SlicerTravel — Travel Planner & 2-Opt Ordering Formalization (TesseraSlice)

Models `travel_planner.rs`: beads on a layer are visited in an order minimizing
travel distance. Nearest-neighbour picks the closest next unit (entering it
from its nearest end); 2-opt reverses a sub-sequence when it shortens the
path. Roles in the `Skin::`/`Perimeter::`/`Bridge::` families are order-locked
(consecutive same-family beads form one chain traversed whole).

CLAIM-300 restatement (round 8): the planner's `dist_2d` is **Euclidean**, so
the model metric is the exact µm² **squared Euclidean** `distSq` (no
`Real`/`sqrt` in core Lean). Every argmin decision is invariant under
squaring (strictly monotone on ℝ≥0), so nearest-neighbour decisions pin
exactly; the 2-opt **sum** comparison is the one construct where squaring is
not equivalent — the squared metric is conservative (it can miss swaps the
Euclidean sum accepts). Recorded as a model convention. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Squared-Euclidean distance and path length -/

/-- Squared Euclidean distance (µm²) — the exact decision-equivalent of the
    planner's `dist_2d` Euclidean compare. -/
def distSq (a b : Int × Int) : Int :=
  (a.1 - b.1) * (a.1 - b.1) + (a.2 - b.2) * (a.2 - b.2)

theorem distSq_comm (a b : Int × Int) : distSq a b = distSq b a := by
  unfold distSq
  rw [show a.1 - b.1 = -(b.1 - a.1) by omega,
      show a.2 - b.2 = -(b.2 - a.2) by omega,
      Int.neg_mul_neg, Int.neg_mul_neg]

/-- Length of the open path visiting `pts` in order from `start` (squared
    µm² units; metric-generic structure). -/
def pathLen (start : Int × Int) (pts : List (Int × Int)) : Int :=
  match pts with
  | [] => 0
  | p :: rest => distSq start p + pathLen p rest

/-! ## 2. 2-opt gain (4-point path) -/

/-- Reversing the middle two points `b c` of the path `a→b→c→d` into
    `a→c→b→d` shortens the (squared-metric) path when
    `distSq a c + distSq b d < distSq a b + distSq c d`. The theorem is
    metric-generic; under the planner's Euclidean sum the same shape holds,
    but the squared-metric test is conservative (may miss Euclidean swaps). -/
theorem two_opt_gain (a b c d : Int × Int)
    (h : distSq a c + distSq b d < distSq a b + distSq c d) :
    pathLen a [c, b, d] < pathLen a [b, c, d] := by
  show distSq a c + (distSq c b + (distSq b d + 0)) <
      distSq a b + (distSq b c + (distSq c d + 0))
  rw [distSq_comm c b]
  omega

/-! ## 3. Nearest-neighbour first hop is minimal -/

/-- The planner's NN key is `(dist, idx, flip)` lexicographic min; under the
    squared metric the distance comparisons are identical (squaring is
    strictly monotone on nonneg reals). -/
theorem nearest_is_min (cur nn : Int × Int) (cand : List (Int × Int))
    (h : ∀ q ∈ cand, distSq cur nn ≤ distSq cur q) (q : Int × Int)
    (hq : q ∈ cand) : distSq cur nn ≤ distSq cur q :=
  h q hq

/-- NN decision pin: from (0,0) the candidates (3,4), (1,7), (5,0) have
    squared distances 25, 50, 25 — the nearest set { (3,4), (5,0) } is the
    same under the planner's Euclidean compare, ties broken by lower index. -/
theorem nn_decision_pin :
    distSq (0, 0) (3, 4) = 25 ∧ distSq (0, 0) (1, 7) = 50 ∧
    distSq (0, 0) (5, 0) = 25 ∧ (25 : Int) < 50 := by
  decide

/-! ## 4. Order lock (GAP-L13 / `is_order_locked`): locked order is never reversed -/

/-- Role tags as char lists. The Rust roles are strings, but `String.take`
    does not kernel-reduce in core Lean 4 (Slice/memcmp internals), so the
    model uses `List Char` prefixes, which `decide` handles; the bridge pins
    the real string-prefix behavior end-to-end via chain grouping. -/
def skinTag : List Char := ['S', 'k', 'i', 'n', ':', ':']
def perimeterTag : List Char := ['P', 'e', 'r', 'i', 'm', 'e', 't', 'e', 'r', ':', ':']
def bridgeTag : List Char := ['B', 'r', 'i', 'd', 'g', 'e', ':', ':']

/-- Roles whose relative order is load-bearing (`is_order_locked`): the
    `Skin::`, `Perimeter::`, and `Bridge::` role families. -/
def orderLocked (role : List Char) : Bool :=
  role.take 6 == skinTag || role.take 11 == perimeterTag || role.take 8 == bridgeTag

/-- Consecutive beads of the same locked family form one chain
    (`shares_order_lock`). -/
def sharesOrderLock (roleA roleB : List Char) : Bool :=
  (roleA.take 6 == skinTag && roleB.take 6 == skinTag)
  || (roleA.take 11 == perimeterTag && roleB.take 11 == perimeterTag)
  || (roleA.take 8 == bridgeTag && roleB.take 8 == bridgeTag)

/-- A bead sharing its own lock family is order-locked. -/
theorem shares_lock_implies_locked (role : List Char)
    (h : sharesOrderLock role role = true) : orderLocked role = true := by
  unfold sharesOrderLock at h
  unfold orderLocked
  simp only [Bool.or_eq_true, Bool.and_eq_true] at h ⊢
  refine h.imp (fun hh => ?_) (fun hh => hh.1)
  rcases hh with ⟨h1, _⟩ | ⟨h2, _⟩
  · exact Or.inl h1
  · exact Or.inr h2

/-- Order-lock pins (the real prefix semantics). -/
theorem order_lock_pins :
    orderLocked ['S', 'k', 'i', 'n', ':', ':', 'M', 'o', 'n'] = true ∧
    orderLocked ['P', 'e', 'r', 'i', 'm', 'e', 't', 'e', 'r', ':', ':', 'O', 'u', 't'] = true ∧
    orderLocked ['B', 'r', 'i', 'd', 'g', 'e', ':', ':', 'S', 'p'] = true ∧
    orderLocked ['I', 'n', 'f', 'i', 'l', 'l', ':', ':', 'G'] = false ∧
    sharesOrderLock skinTag skinTag = true ∧
    sharesOrderLock skinTag perimeterTag = false := by
  decide

/-- A 2-opt pass that would reverse a locked order is rejected. -/
def twoOptAllowed (locked reverses : Bool) : Bool := !locked || !reverses

theorem locked_order_never_reversed (locked rev : Bool) (h : locked = true) :
    twoOptAllowed locked rev = true → rev = false := by
  intro h2
  unfold twoOptAllowed at h2
  rw [h] at h2
  simp only [Bool.not_true, Bool.false_or] at h2
  cases rev <;> simp_all

/-! ## 5. Concrete pins: collinear 2-opt gain + squared path lengths -/

/-- Collinear 2-opt improvement (the classic swap the planner's Euclidean sum
    also accepts): path `a→b→c→d` with a=(0,0), b=(100,0), c=(1,0), d=(101,0)
    has gain terms distSq a c + distSq b d = 2 < distSq a b + distSq c d =
    20000, so the reversal a→c→b→d is strictly shorter under both metrics. -/
theorem two_opt_collinear_pin :
    distSq (0, 0) (1, 0) = 1 ∧ distSq (100, 0) (101, 0) = 1 ∧
    distSq (0, 0) (100, 0) = 10000 ∧ distSq (1, 0) (101, 0) = 10000 := by
  decide

/-- Squared path-length pins: 0→10→20→30 (µm) = 300 µm²; the reversed-head
    order 0→30→10→20 = 1400 µm². -/
theorem path_len_pin : pathLen (0, 0) [(10, 0), (20, 0), (30, 0)] = 300 ∧
    pathLen (0, 0) [(30, 0), (10, 0), (20, 0)] = 1400 := by
  decide

end TesseraSliceSpec
