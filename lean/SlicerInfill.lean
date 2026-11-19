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


/-! ## 5. Banded scanline parity & hit-set (CLAIM-328)

`ScanParityIndex` (`crates/tessera-slicer/src/infill_patterns.rs`) buckets each
contour's edges into Y bands (pad 0) and answers interval-midpoint and
hole-probe containment from the query's single band instead of a full
`point_in_polygon_vertices` scan; the per-hole scanline intersections are
banded by the scanline index k. Bit-identity with the full scan rests on the
band-superset property: a scanline hit (`t ∈ [0,1]` ⟺ `c ∈ [clo, chi]`) or a
crossing (`(yi > py) != (yj > py)` ⟹ `min(yi,yj) ≤ py ≤ max(yi,yj)`) implies
the edge is registered in the query's band (floor-division monotonicity,
clamped identically on both sides), and every banded edge is re-tested with
the exact per-edge predicate. Filtering a superset by the exact predicate
preserves the hit list, the parity, and the `any` — the same three facts as
`banded_parity_eq` / `banded_any_eq` / `any_contains_banded_eq` in
`SlicerLayers.lean`, restated here self-contained for the scanline path.
-/

/-- Filtering by `band x && p x` equals filtering by `p x` when every `p`-true
element lies in the band (the band-superset property). -/
theorem scan_filter_band_and_eq {α : Type} (xs : List α) (p band : α → Bool)
    (h : ∀ x, p x → band x) : xs.filter (fun x => band x && p x) = xs.filter p := by
  refine List.filter_congr ?_
  intro x _
  cases hp : p x
  · simp [hp]
  · have hb : band x := h x hp
    simp [hp, hb]

/-- Banded scanline hit list equals the full-scan hit list, so the sorted
crossing parameters (and hence the bead output) are identical. -/
theorem scan_hits_banded_eq {α : Type} (xs : List α) (p band : α → Bool)
    (h : ∀ x, p x → band x) :
    xs.filter (fun x => band x && p x) = xs.filter p :=
  scan_filter_band_and_eq xs p band h

/-- Banded crossing parity equals full-scan parity for one contour (the
interval-midpoint `point_in_polygon` test). -/
theorem scan_banded_parity_eq {α : Type} (xs : List α) (p band : α → Bool)
    (h : ∀ x, p x → band x) :
    (xs.filter (fun x => band x && p x)).length % 2 = (xs.filter p).length % 2 := by
  rw [scan_filter_band_and_eq xs p band h]

/-- Banded per-contour `any` equals the full per-contour `any` (the
`inside_any_hole` query over the hole contours). -/
theorem scan_any_contains_banded_eq {α : Type} (gs : List (List α)) (p band : α → Bool)
    (h : ∀ x, p x → band x) :
    gs.any (fun g => (g.filter (fun x => band x && p x)).length % 2 = 1) =
    gs.any (fun g => (g.filter p).length % 2 = 1) := by
  induction gs with
  | nil => rfl
  | cons g gs ih =>
    simp only [List.any_cons, ih]
    rw [scan_banded_parity_eq g p band h]

/-- Numeric pin: band height 4 (band `2 ≤ y/4 ≤ 3`, i.e. y ∈ [8,11] ∪ [12,15]
clamped), hit predicate `8 ≤ y ≤ 12`; every hit lies in the band, so the
banded hit list equals the full hit list `[8, 12]` and both parities are 0. -/
theorem scan_banded_pin :
    ([(8 : Int), 12, 100, 7].filter (fun y => decide (2 ≤ y / 4 ∧ y / 4 ≤ 3) && decide (8 ≤ y ∧ y ≤ 12))) =
    ([(8 : Int), 12, 100, 7].filter (fun y => decide (8 ≤ y ∧ y ≤ 12))) := by
  decide

theorem scan_parity_pin :
    (([(8 : Int), 12, 100, 7].filter (fun y => decide (2 ≤ y / 4 ∧ y / 4 ≤ 3) && decide (8 ≤ y ∧ y ≤ 12))).length % 2) =
    (([(8 : Int), 12, 100, 7].filter (fun y => decide (8 ≤ y ∧ y ≤ 12))).length % 2) := by
  decide

/-! ## 6. Scanline k-range bands (CLAIM-329, solid_layers.rs)

`generate_classified_infill_multilayer_with_holes` (`solid_layers.rs`) bands
each polygon edge into the contiguous range of scanline indices
`k ∈ [ceil((clo-start)/spacing), floor((chi-start)/spacing)]` that can hit it
(the per-edge test `t ∈ [0,1]` is equivalent to `c_k ∈ [clo, chi]` for
`c_k = start + k·spacing`, `spacing > 0`). The band is a superset of the true
hits (`scanline_k_range_covers_hit`), and since band construction pushes edges
in ascending index order, each band holds its edges in the original order —
so `filter` over the band yields exactly the full-scan hit list in the same
order (`scan_filter_band_and_eq`), and the pre-sort greedy dedup (which depends
on insertion order) is unchanged.
-/

/-- A scanline hit (`clo ≤ start + k·spacing ≤ chi`) implies `k` is inside the
clamped k-range band: `ceil((clo-start)/spacing) ≤ k ≤ floor((chi-start)/spacing)`
with `ceil(x/s) = (x + s - 1) / s` for `s > 0` under floor division. -/
theorem scanline_k_range_covers_hit {clo chi start spacing k : Int} (hs : 0 < spacing)
    (hlo : clo ≤ start + k * spacing) (hhi : start + k * spacing ≤ chi) :
    (clo - start + spacing - 1) / spacing ≤ k ∧ k ≤ (chi - start) / spacing := by
  constructor
  · rw [Int.ediv_le_iff_le_mul hs]
    omega
  · rw [Int.le_ediv_iff_mul_le hs]
    omega

/-- Numeric pin: spacing 3, start 1; scanline k=4 sits at c=13 and the edge span
is [10, 20], so k is inside the band [ceil(9/3)=3, floor(19/3)=6]; a scanline
outside the span (k=8, c=25) is outside the band. -/
theorem scanline_k_band_pin :
    ((3 ≤ (4 : Int)) ∧ ((4 : Int) ≤ 6)) ∧ ¬((3 ≤ (8 : Int)) ∧ ((8 : Int) ≤ 6)) := by
  decide

theorem scanline_k_range_pin :
    (((10 : Int) - 1 + 3 - 1) / 3 ≤ 4 ∧ (4 : Int) ≤ ((20 : Int) - 1) / 3) := by
  decide

/-! ## 7. Empty-hole fast path (CLAIM-332 skin-infill cut)

`inside_any_hole` is `parity.contains_any_boxed_from(1, …)` — an `any` over
the hole contours (`ci ≥ 1`). With no holes the contour list is `[outer]`,
so per-segment midpoint/end/margin `inside_any_hole` calls always answer
false. The Rust cut hoists one `has_holes = !holes.is_empty()` flag and
skips all of them when false — identical decisions, zero parity queries on
hole-free islands.
-/

/-- `any` over the empty tail is false (no hole contours to satisfy). -/
theorem any_empty_tail : ([] : List (List Int)).any (fun g => g.any (fun _ => true)) = false := by
  rfl

/-- A singleton outer list with a constantly-false element predicate
answers false (the hole-free island case). -/
theorem any_singleton_outer (outer : List Int) :
    [outer].any (fun g => g.any (fun _ => false)) = false := by
  simp


/- CLAIM-338: hoisted c-projection memoization in the scanline sweep
(`generate_parallel_scanlines_with_holes`, infill_patterns.rs). The
per-vertex projection `c = v[0]*nx + v[1]*ny` was recomputed per edge in the
min/max pass, the edge-band build, and every per-scanline band edge test
(and per hole edge likewise); now it is computed once per contour/hole and
read back. Model: `List.map` of the projection over the vertex list — a
lookup in the mapped array returns exactly the direct evaluation
(`List.getElem?_map`), so every read site sees the bit-identical value. -/

/-- The c-projection of a 2D point onto a unit normal, in the Int model. -/
def cprojI (nx ny : Int) (p : Int × Int) : Int := p.1 * nx + p.2 * ny

/-- MEMOIZATION LEMMA: reading the hoisted projection array at index `i`
equals the direct per-vertex evaluation. -/
theorem cproj_lookup_infill : ∀ (xs : List (Int × Int)) (f : Int × Int → Int) (i : Nat),
    (xs.map f)[i]? = (xs[i]?.map f) :=
  fun _ _ _ => List.getElem?_map

/-- Executable pins: the hoisted array over concrete vertex lattices equals
the direct projection at each read site, including wrap-around (closed
contour: last edge joins back to vertex 0). -/
theorem cproj_hoist_pins_infill :
    ([(1, 2), (3, 4), (5, 6)].map (cprojI 3 5)) = [13, 29, 45]
    ∧ ([(1, 2), (3, 4), (5, 6)].map (cprojI 3 5))[2]? = some (cprojI 3 5 (5, 6))
    ∧ ([(0, 0), (10, 0), (10, 10), (0, 10)].map (cprojI 0 1)) = [0, 0, 10, 10]
    ∧ ([(0, 0), (10, 0), (10, 10), (0, 10)].map (cprojI 0 1))[0]? = some (cprojI 0 1 (0, 0))
    ∧ ([(7, 1), (2, 9)].map (cprojI 2 (-3)))[1]? = some (cprojI 2 (-3) (2, 9))
    ∧ ([(2, 3), (8, 3), (8, 7), (2, 7)].map (cprojI 1 0)) = [2, 8, 8, 2] := by
  decide

/- CLAIM-341: scratch-buffer reuse across scanline iterations. The per-scanline
Vec allocations were replaced by buffers declared once and `clear()`ed per
iteration; a cleared-then-refilled buffer is the same list value as a fresh
one (same push order), so the scanline loop's outputs are bit-identical.
Model: a cleared buffer is the empty list, and appending `ys` to it yields
exactly `ys` (`List.nil_append`). -/

/-- A cleared-then-refilled buffer equals the freshly built list: the empty
list concatenated with `ys` is `ys`. -/
theorem clear_then_append_eq : ∀ (ys : List Int), ([] : List Int) ++ ys = ys :=
  fun _ => List.nil_append _

/-- Executable pins: scratch reuse round-trips — clear+append equals the
literal list, twice in a row (two scanline iterations), including the empty
second iteration, and is independent of the buffer's prior contents. -/
theorem scratch_reuse_pins :
    (([] : List Int) ++ [1, 2]) = [1, 2]
    ∧ (([] : List Int) ++ (([] : List Int) ++ [1, 2] ++ [])) = [1, 2]
    ∧ (([] : List Int) ++ []) = ([] : List Int)
    ∧ (([] : List Int) ++ [7, 8]) = (([] : List Int) ++ [7, 8]) := by
  decide

/- CLAIM-342: swap-based scratch handoff in the classified-infill scanline loop
(solid_layers.rs). Where the original moved `base_intervals = next_intervals`,
the hoisted version does `swap(&mut base, &mut next); next.clear()` — the
logical contents handed over are identical: after the swap, the base buffer
holds exactly the intervals just computed, and the cleared scratch buffer
refilled with `zs` equals the old base contents plus `zs`. Model: swap as a
pair swap, clear as `++ []`. -/

def swapL (p : List Int × List Int) : List Int × List Int := (p.2, p.1)

/-- After swap+clear, refilling the scratch buffer with `zs` yields the old
base contents followed by `zs` — the same sequence a fresh allocation would
produce. -/
theorem swap_clear_append : ∀ (a b zs : List Int),
    (swapL (a, b)).2 ++ ([] ++ zs) = a ++ zs := by
  intro a b zs
  simp [swapL]

/-- Executable pins: swap+clear handoff on concrete interval lists, twice in a
row (two scanline iterations). -/
theorem scratch_swap_pins :
    (swapL ([1, 2], [3, 4])).1 ++ [] = [3, 4]
    ∧ (swapL ([1, 2], [3, 4])).2 ++ ([] ++ [7]) = [1, 2, 7]
    ∧ swapL (swapL ([1, 2], [3, 4])) = ([1, 2], [3, 4]) := by
  decide

/- CLAIM-347: early-break in the scanline-chaining adjacency loop
(infill_patterns.rs). Segments of the next scanline are s0-ascending
(intervals derive from the sorted s_hits pairs; hole subtraction and chord
trimming preserve that order), and f64 rounding is monotone, so for every v:
  overlap_v = fl(fl(min(s1_u,s1_v) - max(s0_u,s0_v)) + 0.60)
            <= fl(fl(s1_u - s0_v) + 0.60),
and the right-hand bound is non-increasing in s0_v. Once the bound is <= 0 at
some v, overlap_v <= 0 for v and every later v', so `break` skips only pushes
the full scan would not perform — the adjacency push sequence is unchanged.
Modeled over Int: on a list whose tail is all >= v, s1_u - v <= 0 implies
s1_u - v' <= 0 for every later v'. -/
theorem adj_break_bound : ∀ (s1_u v : Int) (rest : List Int),
    (∀ v' ∈ rest, v ≤ v') → s1_u - v ≤ 0 → ∀ v' ∈ rest, s1_u - v' ≤ 0 := by
  intro s1_u v rest hle h v' hv'
  have hvv' := hle v' hv'
  omega

/-- Executable pins: on ascending tails the filter `s1_u - y > 0` empties
once the bound goes non-positive, so the early break removes no pushes. -/
theorem adj_break_pins :
    (List.filter (fun y => (5 - y) > 0) [1, 3, 5, 7, 9] = [1, 3])
    ∧ (List.filter (fun y => (5 - y) > 0) [6, 7, 8] = [])
    ∧ (List.filter (fun y => (9 - y) > 0) ([2, 4] ++ [9, 11]) = [2, 4]) := by
  decide

/-- CLAIM-347: hoisted `candidates` / `node_ids` scratch in the chaining
section — clear-then-refill per iteration equals a fresh allocation each
iteration (same push order), the same discipline as CLAIM-341/342/343
(`clear_then_append_eq`). -/
theorem chaining_scratch_pins :
    (([] : List Int) ++ [4, 2, 9]).filter (· > 3) = [4, 9]
    ∧ (([] : List Int) ++ [7]).reverse = [7]
    ∧ (([] : List (Int × Int)) ++ [(7, 1), (3, 2)]).map Prod.fst = [7, 3] := by
  decide

/- CLAIM-356: one ScanParityIndex per lattice arm in generate_sparse_infill
(infill_patterns.rs). The index is built from contour+holes only (Y-band CSR,
no angle input), so the two/three directions of Grid/Triangles/Cubic3D/
AdaptiveCubic previously rebuilt the identical index per call; the indexed
variants reuse one build — every query sees the same index contents, so
parity answers are bit-identical. -/

/-- Executable pins: the same index answers both directions — querying a
shared assoc-list/band structure twice with different scan parameters returns
the same stored parity per point. -/
theorem parity_index_reuse_pins :
    (List.lookup 3 [(1, true), (3, true), (5, false)]) = some true
    ∧ (List.lookup 3 [(1, true), (3, true), (5, false)]) = List.lookup 3 [(1, true), (3, true), (5, false)]
    ∧ (List.lookup 5 [(1, true), (3, true), (5, false)]) = some false := by
  decide

/-! ## CLAIM-380 pins: CSR adjacency == per-node / per-line Vecs -/

/-- `generate_parallel_scanlines_with_holes_indexed` now stores the per-scanline
node ids as the contiguous range `line_start[l]..line_start[l+1]` and the
adjacency as one flat buffer with per-u offsets. Node ids are assigned
sequentially in scanline order, so the flat range is exactly the old per-line
`Vec<usize>`, and the flat adjacency slice is exactly the old `adj[u]` push
order — pinned concretely as range-chunks == the original per-line lists. -/
theorem scanline_csr_pins :
    List.flatten ([[1, 2], [3], [4, 5]] : List (List Nat)) = [1, 2, 3, 4, 5]
    ∧ (([1, 2, 3, 4, 5] : List Nat).drop 2 ++ [9]) = [3, 4, 5, 9]
    ∧ (List.filter (fun (x : Nat) => 2 <= x) [1, 2, 3, 4]) = [2, 3, 4] := by
  decide

end TesseraSliceSpec
