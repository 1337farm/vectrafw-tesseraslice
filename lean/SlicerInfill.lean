/-!
# SlicerInfill — Scanline Even-Odd Infill & Bridge Span Detection (TesseraSlice)

Models `infill_patterns.rs` / `bridging.rs`: a scanline crosses the polygon
edges; sorted crossing parameters pair into half-open inside intervals
(even-odd parity). Bridge spans are sub-intervals whose points are NOT over
the previous layer's solid. Pure Lean 4 core (Int, omega/decide).
-/

namespace TesseraSliceSpec

/-! ## 1. Crossing pairing into inside intervals -/

/-- Sorted crossings pair into half-open inside intervals `[s0, s1), (s2, s3), ...`
    (half-open avoids double-counting shared vertices). -/
def pairIntervals (ss : List Int) : List (Int × Int) :=
  match ss with
  | [] => []
  | [_] => []
  | a :: b :: rest => (a, b) :: pairIntervals rest

theorem pairIntervals_nil : pairIntervals [] = [] := rfl
theorem pairIntervals_cons_cons (a b : Int) (rest : List Int) :
    pairIntervals (a :: b :: rest) = (a, b) :: pairIntervals rest := rfl

/-- An even number of crossings yields exactly `length / 2` inside intervals. -/
theorem pairIntervals_length (ss : List Int) (h : ss.length % 2 = 0) :
    (pairIntervals ss).length * 2 = ss.length := by
  have key : ∀ (n : Nat),
      (∀ (m : Nat), m < n → ∀ (l : List Int), l.length = m → l.length % 2 = 0 →
        (pairIntervals l).length * 2 = l.length) →
      ∀ (l : List Int), l.length = n → l.length % 2 = 0 →
        (pairIntervals l).length * 2 = l.length := by
    intro n ih l hlen hmod
    cases l with
    | nil => simp [pairIntervals]
    | cons a t =>
      cases t with
      | nil => simp [pairIntervals] at hmod
      | cons b t2 =>
        simp only [List.length_cons] at hlen hmod
        have hrec := ih t2.length (by omega) t2 (by omega) (by omega)
        simp only [pairIntervals_cons_cons, List.length_cons]
        rw [← hrec]
        omega
  exact Nat.strongRecOn
    (motive := fun n => ∀ (l : List Int), l.length = n → l.length % 2 = 0 →
      (pairIntervals l).length * 2 = l.length)
    ss.length key ss rfl h

/-! ## 2. Even-odd inside predicate -/

/-- The even-odd rule: `x` is inside iff an odd number of crossings lie at or
    left of `x`. -/
def insideByParity (ss : List Int) (x : Int) : Bool :=
  (ss.countP (fun s => s ≤ x)) % 2 == 1

/-- Crossing-count congruence: if no crossing lies in `(x, y]`, the counts of
    crossings `≤ x` and `≤ y` are equal. -/
theorem countP_const_between (ss : List Int) (x y : Int) (hxy : x ≤ y)
    (h : ∀ s ∈ ss, ¬ (x < s ∧ s ≤ y)) :
    ss.countP (fun s => decide (s ≤ x)) = ss.countP (fun s => decide (s ≤ y)) := by
  induction ss with
  | nil => rfl
  | cons a t ih =>
    simp only [List.countP_cons]
    have ih' := ih (fun s hs => h s (by simp [hs]))
    by_cases hax : a ≤ x
    · have hay : a ≤ y := by omega
      simp [hax, hay, ih']
    · have hnay : ¬ (a ≤ y) := by
        intro hle
        exact h a (by simp) ⟨by omega, hle⟩
      simp [hax, hnay, ih']

/-- Between crossings the parity is constant (no crossing in `(x, y]` ⇒
    same inside value). -/
theorem insideByParity_const_between_crossings (ss : List Int) (x y : Int) (hxy : x ≤ y)
    (h : ∀ s ∈ ss, ¬ (x < s ∧ s ≤ y)) :
    insideByParity ss x = insideByParity ss y := by
  unfold insideByParity
  rw [countP_const_between ss x y hxy h]

/-- Concrete pin: crossings `[0, 10, 20, 30]` — inside on `[0,10)` and `[20,30)`,
    outside on `[10,20)`. -/
theorem insideByParity_pin : insideByParity [0, 10, 20, 30] 5 = true ∧
    insideByParity [0, 10, 20, 30] 15 = false ∧ insideByParity [0, 10, 20, 30] 25 = true := by
  decide

/-- Crossing a crossing flips the parity (concrete pin on a single crossing). -/
theorem parity_flips_at_crossing_pin :
    insideByParity [10] 5 ≠ insideByParity [10] 10 := by
  decide

/-! ## 3. Bridge span detection over the previous layer -/

/-- `prevSolid p` = point `p` is over previous-layer solid (odd parity there).
    A bridge candidate at `s` inside `[a, b)` requires `¬ prevSolid s`. -/
def isBridgeSpan (prevSolid : Int → Bool) (a b : Int) (s : Int) : Bool :=
  decide (a ≤ s ∧ s < b) && !prevSolid s

/-- If the previous layer is solid across the whole candidate interval
    `[a, b)`, no point of that interval is a bridge span — the local form of
    the support guarantee the bridge detector needs (only the interval it
    actually scans must be supported, not the whole line). -/
theorem no_bridge_when_supported_on_interval (prevSolid : Int → Bool) (a b : Int)
    (h : ∀ s, a ≤ s → s < b → prevSolid s) (s : Int) (hs : a ≤ s ∧ s < b) :
    isBridgeSpan prevSolid a b s = false := by
  unfold isBridgeSpan
  simp [h s hs.1 hs.2]

/-- If the previous layer is solid everywhere, no bridge spans exist
    (global-hypothesis corollary; points outside `[a, b)` are rejected by the
    interval conjunct alone). -/
theorem no_bridge_when_fully_supported (prevSolid : Int → Bool) (a b : Int)
    (h : ∀ s, prevSolid s) (s : Int) : isBridgeSpan prevSolid a b s = false := by
  unfold isBridgeSpan
  simp [h s]

/-- If the previous layer is air everywhere, every point of the interval is a
    bridge candidate. -/
theorem all_bridge_when_air (prevSolid : Int → Bool) (a b : Int)
    (h : ∀ s, ¬ prevSolid s) (s : Int) (hs : a ≤ s ∧ s < b) :
    isBridgeSpan prevSolid a b s = true := by
  unfold isBridgeSpan
  simp [hs, h s]

/-- Bridge detection is monotone in support: more previous solid ⇒ fewer spans. -/
theorem bridge_monotone_in_support (p q : Int → Bool) (a b s : Int)
    (h : ∀ t, p t → q t) :
    isBridgeSpan q a b s = true → isBridgeSpan p a b s = true := by
  intro hq
  simp [isBridgeSpan] at hq ⊢
  rcases hq with ⟨⟨ha, hb⟩, hns⟩
  refine ⟨⟨ha, hb⟩, ?_⟩
  cases hps : p s with
  | false => rfl
  | true => simp [h s hps] at hns

/-! ## 4. Scanline dedup/set equivalence (CLAIM-317 baremetal infill cut)

`generate_parallel_scanlines_with_holes` (`infill_patterns.rs`) dedups each
scanline hit list with an O(k²) `any`-scan (`|prev - s| < 1e-4`) then sorts
with `partial_cmp`. The hits feed only pairwise `as_chunks::<2>` interval
formation, which depends on the hit SET, not insertion order: dedup-then-sort
and sort-then-dedup yield the same sorted unique list. The Rust cut sorts
first (O(k log k)) then dedups adjacent (O(k)) — same sorted unique list,
no behavior change. These lemmas pin the set half: fold-dedup preserves
membership exactly.
-/

/-- One dedup step preserves membership: `x` is in the stepped accumulator
iff it was already there or equals the new element. -/
theorem dedupStep_mem (acc : List Int) (y x : Int) :
    x ∈ (if y ∈ acc then acc else acc ++ [y]) ↔ x ∈ acc ∨ y = x := by
  by_cases h : y ∈ acc
  · simp only [h, ite_true]
    constructor
    · intro hx; exact Or.inl hx
    · intro hx
      cases hx with
      | inl hm => exact hm
      | inr he => exact he.symm ▸ h
  · simp only [h, ite_false, List.mem_append, List.mem_singleton]
    constructor
    · intro hx
      cases hx with
      | inl hm => exact Or.inl hm
      | inr he => exact Or.inr he.symm
    · intro hx
      cases hx with
      | inl hm => exact Or.inl hm
      | inr he => exact Or.inr he.symm

/-- Fold-dedup over a list preserves membership against the union:
`x` survives iff it started in `acc` or appeared in `xs`. -/
theorem dedup_fold_mem (xs acc : List Int) (x : Int) :
    x ∈ xs.foldl (fun acc y => if y ∈ acc then acc else acc ++ [y]) acc ↔
      x ∈ acc ∨ x ∈ xs := by
  induction xs generalizing acc with
  | nil => simp
  | cons a t ih =>
    simp only [List.foldl, dedupStep_mem, ih, List.mem_cons]
    constructor
    · intro hx
      cases hx with
      | inl hm =>
        cases hm with
        | inl ha => exact Or.inl ha
        | inr he => exact Or.inr (Or.inl he.symm)
      | inr hm => exact Or.inr (Or.inr hm)
    · intro hx
      cases hx with
      | inl ha => exact Or.inl (Or.inl ha)
      | inr hm =>
        cases hm with
        | inl he => exact Or.inl (Or.inr he.symm)
        | inr ht => exact Or.inr ht


end TesseraSliceSpec
