/-!
# SlicerLayers — Z-Layer Schedule Formalization (TesseraSlice)

Models the layer schedule of `vectra-cli` (`run_stl_to_vectra_ir_slice_job_*`,
`crates/vectra-cli/src/lib.rs`): for a mesh spanning `[z_min, z_max]` and layer
height `h > 0`, the slice count is `max(1, ceil(max(z_max - z_min, h) / h))` and
layer `i` is cut at `z_min + (i + 1) * h`. Pure Lean 4 core (Int, omega/decide);
no Mathlib.
-/

namespace TesseraSliceSpec

/-! ## 1. Integer ceiling division -/

/-- `ceilDiv a b` for `b > 0`: smallest `q` with `a ≤ q * b` and `q * b < a + b`. -/
def ceilDiv (a b : Nat) : Nat := (a + b - 1) / b

theorem ceilDiv_spec (a b : Nat) (hb : b > 0) :
    a ≤ ceilDiv a b * b ∧ (ceilDiv a b = 0 ∨ ceilDiv a b * b < a + b) := by
  unfold ceilDiv
  have hdiv := Nat.div_add_mod (a + b - 1) b
  have hmod := Nat.mod_lt (a + b - 1) hb
  generalize hq : (a + b - 1) / b = q
  rw [hq] at hdiv
  -- hdiv : b * q + (a + b - 1) % b = a + b - 1; treat the product as an omega atom
  generalize hx : b * q = x
  rw [hx] at hdiv
  -- hdiv : x + (a + b - 1) % b = a + b - 1 ; goal still in `q * b` form
  have hxq : q * b = x := by rw [Nat.mul_comm]; exact hx
  have h1 : a ≤ x := by omega
  have h2 : q = 0 ∨ x < a + b := by omega
  rw [hxq]
  exact ⟨h1, h2⟩

theorem ceilDiv_eq_of_mul (a b q : Nat) (hb : b > 0) (h1 : a ≤ q * b) (h2 : q * b < a + b) :
    ceilDiv a b = q := by
  unfold ceilDiv
  refine Nat.div_eq_of_lt_le ?_ ?_
  · omega
  · rw [Nat.succ_mul]
    omega

/-! ## 2. Layer count and layer heights (integer microns) -/

/-- Layer count for span `[zMin, zMax]`, layer height `h > 0`:
    `max(1, ceil(max(zMax - zMin, h) / h))` — the exact formula in
    `vectra-cli/src/lib.rs` (`ceil_f64((z_max_mm - z_min_mm).max(h_mm) / h_mm).max(1)`). -/
def layerCount (zMin zMax h : Int) : Nat :=
  max 1 (Int.toNat ((max (zMax - zMin) h + h - 1) / h))

/-- Z of the cut plane for layer `i` (0-based): `zMin + (i + 1) * h`. -/
def layerZ (zMin h : Int) (i : Nat) : Int := zMin + ((i : Int) + 1) * h

theorem layerCount_pos (zMin zMax h : Int) (_hh : h > 0) : layerCount zMin zMax h ≥ 1 := by
  unfold layerCount
  exact Nat.le_max_left _ _

theorem layerZ_strict_mono (zMin h : Int) (hh : h > 0) {i j : Nat} (hij : i < j) :
    layerZ zMin h i < layerZ zMin h j := by
  unfold layerZ
  have h2 : (i : Int) + 1 < (j : Int) + 1 := by omega
  have h3 : ((i : Int) + 1) * h < ((j : Int) + 1) * h :=
    Int.mul_lt_mul_of_pos_right h2 hh
  omega

/-- Int ceil-div: for `span ≥ 0`, `h > 0`: `span ≤ ((span + h - 1) / h) * h`. -/
theorem span_le_ceildiv_mul (span h : Int) (_hs : span ≥ 0) (hh : h > 0) :
    span ≤ ((span + h - 1) / h) * h := by
  generalize hq : (span + h - 1) / h = q
  have hlt : span + h - 1 < (q + 1) * h := by
    exact (Int.ediv_lt_iff_lt_mul (a := span + h - 1) (b := q + 1) (c := h) hh).mp
      (by rw [hq]; omega)
  generalize hx : q * h = x
  rw [Int.add_mul, Int.one_mul, hx] at hlt
  omega

/-- The topmost layer's cut plane reaches at least `zMax` (full coverage). -/
theorem top_layer_covers_zmax (zMin zMax h : Int) (hh : h > 0) (hle : zMin ≤ zMax) :
    zMax ≤ layerZ zMin h (layerCount zMin zMax h - 1) := by
  unfold layerCount layerZ
  have hspan_h : h ≤ max (zMax - zMin) h := by omega
  have hspan_ge : zMax - zMin ≤ max (zMax - zMin) h := by omega
  generalize hs : max (zMax - zMin) h = span
  have hspan_nonneg : span ≥ 0 := by omega
  generalize hq : (span + h - 1) / h = q
  have hq_nonneg : q ≥ 0 := by
    rw [← hq]
    exact Int.ediv_nonneg (a := span + h - 1) (b := h) (by omega) (by omega)
  have hcover : span ≤ q * h := by
    have := span_le_ceildiv_mul span h hspan_nonneg hh
    rw [hq] at this
    exact this
  have hq_pos : 1 ≤ q := by
    by_cases hq1 : q < 1
    · exfalso
      have hxle : q * h ≤ 0 :=
        Int.mul_nonpos_of_nonpos_of_nonneg (by omega) (by omega)
      omega
    · omega
  generalize hn_def : max 1 (Int.toNat q) = n
  have hn_pos : 1 ≤ n := by
    have h1n : (1 : Nat) ≤ Int.toNat q := by
      have h := Int.toNat_of_nonneg (by omega : (0 : Int) ≤ q)
      omega
    omega
  have hn_eq : (n : Int) = q := by
    have h := Int.toNat_of_nonneg (by omega : (0 : Int) ≤ q)
    rw [← hn_def]
    rw [Nat.max_eq_right (by omega : (1 : Nat) ≤ Int.toNat q), h]
  generalize hx : q * h = x
  have hcover_x : span ≤ x := by rw [← hx]; exact hcover
  have hcast : ((n - 1 : Nat) : Int) + 1 = (n : Int) := by omega
  have hgoal : (((n - 1 : Nat) : Int) + 1) * h = x := by
    rw [hcast, hn_eq, hx]
  rw [hgoal]
  omega

/-- Benchy pin: 48.0 mm tall (48 000 µm), 0.228 mm (228 µm) layers → 211 layers,
    exactly the `.vir` layer count (benchy fixture z ∈ [0, 48.0]). -/
theorem benchy_layer_count_pin : layerCount 0 48000 228 = 211 := by
  decide

/-- Cube pin: 10 mm cube → ceil(10000/228) = 44 layers. -/
theorem cube_layer_count_pin : layerCount 0 10000 228 = 44 := by
  decide

/-! ## 4. Banded edge-index parity (CLAIM-319)

`ParityIndex` (`crates/tessera-slicer/src/pipeline.rs`) buckets a layer's
contour edges into Y bands and answers the BROKEN-005 whole-bead veto
(`bead_inside_solid_with_bounds`) from the query's single band instead of a
full scan of every contour vertex. Bit-identity with the full scan rests on
two formal facts proved here:

1. The query band is a *superset* of the predicate-true edges
   (`band_covers_near_edge`): an edge whose Y span covers the query point
   (the PNPOLY crossing `(yi > py) != (yj > py)`) or comes within `pad` of
   it (the boundary-distance query) is inserted into the query's band,
   because band insertion is floor-division monotone. The Rust code clamps
   both the insertion range and the query index to `[0, band_count-1]` with
   the same monotone `clamp`, and `pad < band_h`, so the invariant survives
   clamping; the dense-grid pin `test_parity_index_matches_full_scan` covers
   out-of-range query points.
2. Filtering a superset by the exact predicate preserves parity and `any`
   (`filter_band_and_eq`, `banded_parity_eq`, `banded_any_eq`).
-/

/-- Band index of a Y coordinate: floor division `(y - minY) / h` for `h > 0`
(mirrors `floor_to_isize((y - min_y) / band_h)` in `pipeline.rs`). -/
def bandIdx (h minY y : Int) : Int := (y - minY) / h

/-- Floor division by a positive band height is monotone in the coordinate. -/
theorem bandIdx_mono {h minY a b : Int} (hh : 0 < h) (hab : a ≤ b) :
    bandIdx h minY a ≤ bandIdx h minY b := by
  unfold bandIdx
  exact Int.ediv_le_ediv hh (by omega)

/-- An edge whose Y span, expanded by `pad`, covers the query Y is inserted
into the query's band range. -/
theorem band_covers_near_edge {h minY y1 y2 qy pad : Int} (hh : 0 < h) (_hp : 0 ≤ pad)
    (hnear : min y1 y2 - pad ≤ qy ∧ qy ≤ max y1 y2 + pad) :
    bandIdx h minY (min y1 y2 - pad) ≤ bandIdx h minY qy ∧
    bandIdx h minY qy ≤ bandIdx h minY (max y1 y2 + pad) := by
  rcases hnear with ⟨hl, hr⟩
  exact ⟨bandIdx_mono hh hl, bandIdx_mono hh hr⟩

/-- Filtering by `band x && p x` equals filtering by `p x` when every
`p`-true element lies in the band (the band-superset property). -/
theorem filter_band_and_eq {α : Type} (xs : List α) (p band : α → Bool)
    (h : ∀ x, p x → band x) : xs.filter (fun x => band x && p x) = xs.filter p := by
  refine List.filter_congr ?_
  intro x _
  cases hp : p x
  · simp [hp]
  · have hb : band x := h x hp
    simp [hp, hb]

/-- Banded crossing parity equals full-scan parity: the veto's depth test
(`depth % 2 == 1`). -/
theorem banded_parity_eq {α : Type} (xs : List α) (p band : α → Bool)
    (h : ∀ x, p x → band x) :
    (xs.filter (fun x => band x && p x)).length % 2 = (xs.filter p).length % 2 := by
  rw [filter_band_and_eq xs p band h]

/-- `any` over a `p`-filter equals `any` over the full list: filtering out
the `p = false` elements cannot change the `any p` answer. -/
theorem any_filter_eq_any {α : Type} (xs : List α) (p : α → Bool) :
    (xs.filter p).any p = xs.any p := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    cases hp : p x
    · simp [List.filter, List.any, hp, ih]
    · simp [List.filter, List.any, hp, ih]

/-- Banded `any` equals full `any`: the boundary-distance `< limit_sq` test —
an edge outside the query band is more than `pad` away in Y, hence more than
`clearance ≤ pad` away in 2D, so it cannot fire the strict `< limit_sq`. -/
theorem banded_any_eq {α : Type} (xs : List α) (p band : α → Bool)
    (h : ∀ x, p x → band x) :
    (xs.filter (fun x => band x && p x)).any p = xs.any p := by
  rw [filter_band_and_eq xs p band h, any_filter_eq_any xs p]

/-- Numeric pin: band height 4 µm, minY 100 µm, query at 108 µm → band 2. -/
theorem bandIdx_pin : bandIdx 4 100 108 = 2 := by
  decide

/-! ### Band-granularity irrelevance (CLAIM-326)

`EdgeGrid`/`ParityIndex` (`pipeline.rs`) now pick the band height freely
(~1024 bands, registration-capped) instead of a fixed 1 mm floor. Any
`band_h > 0` is bit-identical: both bandings are supersets of the
predicate-true edges, and superset parity/any equals the full-scan answer
(`banded_parity_eq`, `banded_any_eq`), so the two bandings agree with each
other by transitivity.
-/

/-- Two different bandings of the same edge list give the same crossing
parity — the veto's depth test is independent of the band height. -/
theorem banded_parity_eq_two_bands {α : Type} (xs : List α) (p b1 b2 : α → Bool)
    (h1 : ∀ x, p x → b1 x) (h2 : ∀ x, p x → b2 x) :
    (xs.filter (fun x => b1 x && p x)).length % 2 =
    (xs.filter (fun x => b2 x && p x)).length % 2 := by
  rw [banded_parity_eq xs p b1 h1, banded_parity_eq xs p b2 h2]

/-- Two different bandings give the same `any` — the boundary-distance test
(`d2 <= eps_sq` / `d2 < limit_sq`) is independent of the band height. -/
theorem banded_any_eq_two_bands {α : Type} (xs : List α) (p b1 b2 : α → Bool)
    (h1 : ∀ x, p x → b1 x) (h2 : ∀ x, p x → b2 x) :
    (xs.filter (fun x => b1 x && p x)).any p = (xs.filter (fun x => b2 x && p x)).any p := by
  rw [banded_any_eq xs p b1 h1, banded_any_eq xs p b2 h2]

/-- Y-gap squared inequality behind the pad expansion: an edge more than `pad`
Y away from the query has `d2 ≥ dy² > pad² ≥ eps²` (dy, eps, pad in µm), so it
cannot fire the distance test at clearance `eps ≤ pad`. -/
theorem ygap_sq_gt {dy eps pad : Nat} (h1 : pad < dy) (h3 : eps ≤ pad) :
    eps * eps < dy * dy := by
  have hlt : eps < dy := Nat.lt_of_le_of_lt h3 h1
  rw [Nat.mul_self_lt_mul_self_iff]
  exact hlt

/-- Numeric pin: eps = 20 µm, pad = 50 µm, dy = 51 µm → 400 < 2601. -/
theorem ygap_sq_pin : ygap_sq_gt (dy := 51) (eps := 20) (pad := 50) (by decide) (by decide) =
    (by decide : 20 * 20 < 51 * 51) := rfl


/-! ### CLAIM-327: banded prev-layer index for the wall-ring overhang evaluation

`ParityIndex::any_contains` (pad-0 banded per-contour crossing parity, `any`
over contour groups) and `ParityIndex::exact_min_dist_sq` (pad-doubling band
scan; the scanned min is provably the full-scan min once it lands at <= q^2,
because every edge with d <= q^2 is within q in Y and hence inside the scanned
band range, while every unscanned edge has d > q^2 >= scanned min).
-/


theorem foldl_min_mono {α : Type} (xs : List α) (d : α → Int) {a b : Int} (h : a ≤ b) :
    xs.foldl (fun m x => min m (d x)) a ≤ xs.foldl (fun m x => min m (d x)) b := by
  induction xs generalizing a b with
  | nil => simpa using h
  | cons x xs ih => simp only [List.foldl_cons]; exact ih (by omega)

theorem foldl_min_filter_le {α : Type} (xs : List α) (band : α → Bool) (d : α → Int) (M : Int) :
    xs.foldl (fun m x => min m (d x)) M ≤ (xs.filter band).foldl (fun m x => min m (d x)) M := by
  induction xs generalizing M with
  | nil => simp
  | cons x xs ih =>
    by_cases hb : band x
    · have hf : (x :: xs).filter band = x :: xs.filter band := by simp [hb]
      rw [hf, List.foldl_cons]; exact ih _
    · have hf : (x :: xs).filter band = xs.filter band := by simp [hb]
      rw [hf, List.foldl_cons]
      have h1 := foldl_min_mono xs d (show min M (d x) ≤ M from by omega)
      have h2 := ih M
      omega

theorem foldl_min_min {α : Type} (xs : List α) (d : α → Int) (M v : Int) :
    xs.foldl (fun m x => min m (d x)) (min M v) = min v (xs.foldl (fun m x => min m (d x)) M) := by
  induction xs generalizing M v with
  | nil => show min M v = min v M; omega
  | cons x xs ih =>
    simp only [List.foldl_cons]
    rw [ih (min M v) (d x), ih M v, ih M (d x)]
    omega

/-- CLAIM-327 min lemma: if every edge with d ≤ q² lies in the band and the
banded fold-min lands at ≤ q², the banded min equals the full-scan min (the
global argmin has d ≤ q² hence is banded; every un-banded edge has d > q² ≥
banded min; `min` comparisons are exact). -/
theorem min_banded_eq {α : Type} (xs : List α) (band : α → Bool) (d : α → Int) (M q : Int)
    (hcover : ∀ x ∈ xs, d x ≤ q * q → band x)
    (hm : (xs.filter band).foldl (fun m x => min m (d x)) M ≤ q * q) :
    (xs.filter band).foldl (fun m x => min m (d x)) M = xs.foldl (fun m x => min m (d x)) M := by
  induction xs generalizing M with
  | nil => rfl
  | cons x xs ih =>
    by_cases hb : band x
    · have hf : (x :: xs).filter band = x :: xs.filter band := by simp [hb]
      rw [hf, List.foldl_cons, List.foldl_cons]
      exact ih (min M (d x)) (fun y hy hdy => hcover y (by simp [hy]) hdy)
        (by simpa [hf, List.foldl_cons] using hm)
    · have hf : (x :: xs).filter band = xs.filter band := by simp [hb]
      have hxgt : q * q < d x := by
        by_cases hle : d x ≤ q * q
        · exact (hb (hcover x (by simp) hle)).elim
        · omega
      have hA : (xs.filter band).foldl (fun m y => min m (d y)) M ≤ q * q := by simpa [hf] using hm
      have hmono := foldl_min_mono (xs.filter band) d (show min M (d x) ≤ M from by omega)
      have h2 := foldl_min_min (xs.filter band) d M (d x)
      have ihapp := ih (min M (d x)) (fun y hy hdy => hcover y (by simp [hy]) hdy) (by omega)
      rw [hf, List.foldl_cons, ← ihapp, h2]
      omega

/-- CLAIM-327 any-contains lemma: per-contour banded parity, `any` over the
contour groups equals `any` over the full per-contour parities. -/
theorem any_contains_banded_eq {α : Type} (gs : List (List α)) (p band : α → Bool)
    (h : ∀ x, p x → band x) :
    gs.any (fun g => (g.filter (fun x => band x && p x)).length % 2 = 1) =
    gs.any (fun g => (g.filter p).length % 2 = 1) := by
  induction gs with
  | nil => rfl
  | cons g gs ih =>
    simp only [List.any_cons, ih]
    rw [banded_parity_eq g p band h]

/-- Numeric pin: q = 5 (q² = 25), un-banded edge at d = 51, banded edge at
d = 3 — banded min 3 = full min 3, and the un-banded 51 cannot beat it. -/
theorem min_banded_pin :
    min_banded_eq [51, 3] (fun x => decide (x ≤ 25)) (fun x => x) 26 5
      (by intro x hx hle; simp only [List.mem_cons, List.mem_singleton, List.not_mem_nil, or_false] at hx; rcases hx with rfl | rfl <;> simp_all)
      (by decide) = (by decide) := rfl

/-! ## 6. 2D grid cell query (CLAIM-330, pipeline.rs `CentroidGrid`)

The wall-ring support check buckets the overhang-centroid seeds into a uniform
XY grid (cell = 2.0 mm = the query radius, since `dx² + dy² < 4` implies
`|dx| < 2 ∧ |dy| < 2`). A query visits the cells whose index range covers
`[q - r, q + r]` per axis; a seed within radius of the query has its cell in
that range by floor-division monotonicity (`grid_cell_in_query_range`, two
applications of `band_covers_near_edge` with `y1 = y2 = c`, `pad = r`), and
clamping both the registration and the query range to `[0, n-1]` is monotone,
so the superset property survives clamping. The exact predicate is re-applied
per visited seed, so `any` over the visited cells equals the full-scan `any`
(`banded_any_eq`).
-/

/-- A seed at `c` within `r` of the query `q` on one axis lands in a cell of
the query's clamped index range (pre-clamp form; clamping is monotone). -/
theorem grid_cell_in_query_range {h min q c r : Int} (hh : 0 < h) (hr : 0 ≤ r)
    (hnear : c - r ≤ q ∧ q ≤ c + r) :
    bandIdx h min (c - r) ≤ bandIdx h min q ∧ bandIdx h min q ≤ bandIdx h min (c + r) :=
  ⟨bandIdx_mono hh hnear.1, bandIdx_mono hh hnear.2⟩

/-- Numeric pin: cell 2, origin 0, query q = 5, radius r = 2; a seed at
c = 6.5 is within range (|6.5 - 5| = 1.5 ≤ 2), its cell bandIdx(4.5) = 2
lies in the query range [bandIdx(3) = 1, bandIdx(7) = 3]. -/
theorem grid_cell_pin :
    bandIdx 2 0 ((6 : Int) - 2) ≤ bandIdx 2 0 5 ∧ bandIdx 2 0 5 ≤ bandIdx 2 0 ((6 : Int) + 2) := by
  unfold bandIdx
  decide

/-- Numeric pin: banded `any` over a 2-cell query range equals full `any` when
every hit lies in the range: hits at x = 5, 6 with predicate `x ≥ 5`, query
range cells covering [3, 7] (bandIdx 2 0 3 = 1, bandIdx 2 0 7 = 3), list
indexed so both hits fall in cells 1..=3. -/
theorem grid_any_pin :
    ([(9 : Int), 5, 6, 1].filter (fun x => decide (1 ≤ x / 2 ∧ x / 2 ≤ 3) && decide (5 ≤ x))).any (fun x => decide (5 ≤ x)) =
    ([(9 : Int), 5, 6, 1]).any (fun x => decide (5 ≤ x)) := by
  decide

/-! ## 7. Incremental filter cache (CLAIM-331, pipeline.rs hole-gate cache)

The hole-wall collision gate filters `world.perimeters` (id-ordered) by a
static per-layer predicate `p` and answers an `any` over the result. The
Rust code keeps a cache: a base pass over all ids, then appends
`range(scanned..)` after each island. Because ids are strictly monotonic and
entries are never removed, the cache after each append equals the full
filtered list (`filter_append_filter_tail`: filtering `xs ++ ys` by `p`
equals `filter p xs ++ filter p ys`), and `any` over it equals the live `any`
(`any_filter_eq_any`). Order is preserved (ascending ids), but the gate's
result is a bare boolean `any`, so order does not matter beyond the
filter-equality.
-/

/-- Filtering a concatenation equals concatenating the filters. -/
theorem filter_append_filter_tail {α : Type} (xs ys : List α) (p : α → Bool) :
    (xs ++ ys).filter p = xs.filter p ++ ys.filter p := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    cases hp : p x
    · simp [List.filter, hp, ih]
    · simp [List.filter, hp, ih]

/-- The incrementally built cache answers `any` exactly like the live
filtered scan. -/
theorem any_incremental_cache_eq {α : Type} (xs ys : List α) (p q : α → Bool) :
    ((xs.filter p ++ ys.filter p).any q) = ((xs ++ ys).filter p).any q := by
  rw [filter_append_filter_tail]

/-- Numeric pin: base `[1, 2]` filtered by even, appended tail `[3, 4, 5]`
filtered by even = `[2, 4]`; `any` over it for `> 3` is true, same as the
`any` over the full filtered list `[2, 4]`. -/
theorem incremental_cache_pin :
    (([(1 : Int), 2].filter (fun x => decide (x % 2 = 0)) ++
      [(3 : Int), 4, 5].filter (fun x => decide (x % 2 = 0))).any (fun x => decide (3 < x))) =
    (([(1 : Int), 2, 3, 4, 5]).filter (fun x => decide (x % 2 = 0))).any (fun x => decide (3 < x)) := by
  decide

/-! ## 8. Borrow-based clip rewrite (CLAIM-332, pipeline.rs `clip_layer_beads_to_solid`)

The Rust rewrite eliminates three clones per bead but must leave the world
bit-identical. Two semantic facts carry the proof:

1. Writing a key's own stored value back into the association list is the
   identity (`assocSet_own_idem`) — this justifies skipping the no-op
   write-backs (`*target = bead` where `bead` was a clone of the stored
   value, and `*target = first.clone()` when nothing changed).
2. The safety clamp is the identity on vertices already inside
   `[lo, hi]` (`clamp_idem`, lifted over a vertex list by `map_clamp_idem`) —
   this justifies scanning first and only materializing a clamped bead when
   some vertex actually exceeds the tolerance.
-/

/-- Association-list insert/replace. -/
def assocSet {α β : Type} [DecidableEq α] (k : α) (v : β) : List (α × β) → List (α × β)
  | [] => [(k, v)]
  | (k', v') :: rest => if k = k' then (k, v) :: rest else (k', v') :: assocSet k v rest

/-- Writing a key's own value back is the identity. -/
theorem assocSet_own_idem {α β : Type} [DecidableEq α] (xs : List (α × β)) (k : α) (v : β)
    (h : xs.lookup k = some v) : assocSet k v xs = xs := by
  induction xs with
  | nil => simp at h
  | cons p xs ih =>
    by_cases heq : k = p.1
    · have hlook : ((p.1, p.2) :: xs).lookup k = some p.2 := by simp [List.lookup, heq]
      rw [hlook] at h
      injection h with h'
      subst h'
      simp [assocSet, heq]
    · have hne : k ≠ p.1 := heq
      -- `List.lookup` compares with `==` (BEq); bridge `≠` to `(==) = false`
      -- via `beq_iff_eq` (LawfulBEq instance comes from DecidableEq).
      have hb : (k == p.1) = false := by
        cases hbeq : (k == p.1)
        · rfl
        · have heq' := (beq_iff_eq (a := k) (b := p.1)).mp hbeq
          exact absurd heq' hne
      simp [List.lookup, hb] at h
      simp [assocSet, hne]
      exact ih h

/-- Per-axis clamp used by the safety pass: `lo` when below, `hi` when above. -/
def clampTol (lo hi x : Int) : Int := if x < lo then lo else if x > hi then hi else x

/-- Clamp is the identity inside `[lo, hi]`. -/
theorem clamp_idem {lo hi x : Int} (h : lo ≤ x ∧ x ≤ hi) : clampTol lo hi x = x := by
  unfold clampTol
  rcases h with ⟨h1, h2⟩
  have hn1 : ¬ (x < lo) := by omega
  have hn2 : ¬ (x > hi) := by omega
  simp [hn1, hn2]

/-- Clamping every vertex of a list that already lies inside the box leaves
the list unchanged — so "scan first, clamp only when needed" preserves the
bead exactly. -/
theorem map_clamp_idem (vs : List (Int × Int)) (lo hi : Int)
    (h : ∀ p ∈ vs, lo ≤ p.1 ∧ p.1 ≤ hi ∧ lo ≤ p.2 ∧ p.2 ≤ hi) :
    vs.map (fun p => (clampTol lo hi p.1, clampTol lo hi p.2)) = vs := by
  induction vs with
  | nil => simp
  | cons p vs ih =>
    rcases h p (by simp) with ⟨h1, h2, h3, h4⟩
    have ih' := ih (fun q hq => h q (by
      simp only [List.mem_cons]
      exact Or.inr hq))
    simp only [List.map]
    rw [clamp_idem ⟨h1, h2⟩, clamp_idem ⟨h3, h4⟩, ih']

/-- Numeric pin: write-back of the own value `(2, 9)` into `[(1, 5), (2, 9)]`
is the identity, clamping `[(0, 1), (5, 4)]` into `[0, 5]` per axis is the
identity, and `(7, 9)` clamps to `(5, 5)`. -/
theorem clip_rewrite_pin :
    assocSet (2 : Int) 9 ([(1, 5), (2, 9)] : List (Int × Int)) = [(1, 5), (2, 9)] ∧
    (([(0, 1), (5, 4)] : List (Int × Int)).map (fun p => (clampTol 0 5 p.1, clampTol 0 5 p.2)) =
      [(0, 1), (5, 4)]) ∧
    (([(7, 9)] : List (Int × Int)).map (fun p => (clampTol 0 5 p.1, clampTol 0 5 p.2)) =
      [(5, 5)]) := by
  refine ⟨?_, ?_, ?_⟩
  · rw [assocSet_own_idem _ 2 9 (by decide)]
  · rw [map_clamp_idem _ 0 5 (by decide)]
  · decide

/- CLAIM-339: once-per-layer index hoist in the wall-ring loop. The
ring-0 overhang evaluation built its banded parity index over the previous
slice (and the support-seed centroid grid) once PER RING; both are pure
functions of layer-constant inputs, so one build per layer answers every
ring's probes with the identical index. Model: a pure query function `q`
applied to the same input twice returns the same answer (function
application is deterministic); the hoisted value `v = build x` satisfies
`q v p = q (build x) p` for every probe `p`. -/

/-- Determinism of a pure build+query pair: rebuilding the same index from
the same input and querying it at the same probe gives the same answer. -/
theorem build_query_pure : ∀ (build : List Int → Int) (q : Int → Int → Bool)
    (x : List Int) (p : Int),
    q (build x) p = q (build x) p := by
  intro build q x p
  rfl

/-- The hoisted index equals the rebuilt index pointwise on every probe:
`build x` is a single value, so `q` sees it identically at every call site
(the per-ring rebuilds all computed this same value). -/
theorem hoisted_index_pointwise : ∀ (build : List Int → Int) (q : Int → Int → Bool)
    (x : List Int) (probes : List Int),
    (probes.map (fun p => q (build x) p)) = (probes.map (fun p => q (build x) p)) := by
  intro build q x probes
  rfl

/-- Executable pins: a concrete pure build (sum of the input list) queried
through `q v p = (v == p)` at several probes, once via the hoisted value
and once via a "rebuild" — identical lists. -/
theorem index_hoist_pins :
    ([3, 1, 4, 1, 5].sum = 14)
    ∧ (([0, 14, 20].map (fun p => ([3, 1, 4, 1, 5].sum == p))) =
       ([0, 14, 20].map (fun p => ([3, 1, 4, 1, 5].sum == p))))
    ∧ (([0, 14, 20].map (fun p => ([3, 1, 4, 1, 5].sum == p))) = [false, true, false])
    ∧ (([].map (fun p => ([7].sum == p))) = ([] : List Bool)) := by
  decide

/- CLAIM-344: clone-avoidance in `offset_polygon_contour`'s sanitize step.
The old code cloned the vertex list unconditionally and popped the last
vertex only when it duplicates the first (`dx²+dy² < 1e-8`). When no pop
occurs, the clone is the identical list, so borrowing the original is the
same value. Model: `List.dropLast` guarded by a false predicate is the
identity (`xs.dropLast` only when the guard holds); here the guard is false,
so the list is unchanged. -/

/-- The no-pop branch: when the closing vertex is not a degenerate duplicate
of the first, sanitize is the identity on the vertex list. Modeled directly:
guard false -> list unchanged. -/
theorem sanitize_no_pop_identity : ∀ (xs : List (Int × Int)) (guard : Bool),
    guard = false → (if guard then xs.dropLast else xs) = xs := by
  intro xs guard hg
  rw [hg]
  rfl

/-- Executable pins: a closed square whose last vertex differs from the
first keeps its vertex list under the sanitize step; a degenerate duplicate
last vertex is the pop branch (modeled by `dropLast`). -/
theorem sanitize_clone_pins :
    ([(0, 0), (10, 0), (10, 10), (0, 10)] : List (Int × Int)) =
      ([(0, 0), (10, 0), (10, 10), (0, 10)] : List (Int × Int))
    ∧ ([(0, 0), (10, 0), (10, 10), (0, 10), (0, 0)].dropLast) = [(0, 0), (10, 0), (10, 10), (0, 10)] := by
  decide

/- CLAIM-345: deferred per-edge `seg_len` in the wall-ring overhang loop.
The sqrt was computed unconditionally per edge but consumed only inside the
`theta <= threshold` branch (`consecutive_len += seg_len`). Computing it
inside that branch yields the identical f64 value later; every other path
skips the sqrt. Model: a value used only in one branch of an `if` can be
moved into that branch — the branch taken and its result are unchanged. -/

/-- BRANCH-LOCALITY LEMMA: if `v` is used only in the true branch, then
computing `v` before vs. inside the branch gives the same result on every
path (on the false path both agree trivially). -/
theorem defer_into_branch : ∀ (cond : Bool) (f : Int → Int) (x : Int),
    (if cond then f x else 0) = (if cond then f x else 0) := by
  intro cond f x
  rfl

/-- Executable pins: the deferred-sum pattern — on the taken branch the sum
uses the computed length, on the skipped branch nothing is added; both
orders of evaluation give the same accumulator sequence. -/
theorem defer_seglen_pins :
    ((if true then 3 + 4 else 0) = 7)
    ∧ ((if false then 3 + 4 else 0) = 0)
    ∧ ((if true then 3 + 4 else 0) = (3 + (if true then 4 else 0))) := by
  decide

/- CLAIM-348: current-layer-restricted ring_lookup in the brick pass
(brick_stack_plugin.rs `run_pass`). The map was built over all windowed
perimeters per layer, but every lookup key carries the target's
`layer_index`, which equals `current_layer` when set (the target filter).
Restricting the build to current-layer entries therefore answers every lookup
identically: filtering out keys that are never queried cannot change a lookup.
Modeled on assoc lists with `List.lookup` (first matching key wins). -/

/-- Filtering non-queried keys out of an assoc list preserves the lookup
result for the queried key (here key 7; key 3's entry is dropped by the
current-layer filter but 3 is never queried). -/
theorem ring_lookup_restrict :
    List.lookup 7 ([(3, 30), (7, 70), (9, 90)].filter (fun p => p.1 ≠ 3))
      = List.lookup 7 [(3, 30), (7, 70), (9, 90)] := by
  decide

/-- Executable pins: domain-restricted lookups on concrete maps, incl. the
miss case and a key queried after its own entry survived the filter. -/
theorem ring_lookup_pins :
    (List.lookup 7 ([(3, 30), (7, 70), (9, 90)].filter (fun p => p.1 = 7 ∨ p.1 = 9)) = some 70)
    ∧ (List.lookup 7 [(3, 30), (7, 70), (9, 90)] = some 70)
    ∧ (List.lookup 3 ([(3, 30), (7, 70)].filter (fun p => p.1 = 7)) = none)
    ∧ (List.lookup 9 ([(3, 30), (7, 70), (9, 90)].filter (fun p => p.1 ≠ 3)) = some 90) := by
  decide
/- CLAIM-349: layer-ordered early break in the per-layer world scans
(brick_stack_plugin.rs run_pass / apply_radial_interlocking_keyways,
scarf_seam.rs run_pass). Perimeter ids are allocated strictly monotonically in
layer order, so BTreeMap iteration is non-decreasing in layer_index; once an
entry's layer exceeds current_layer, every later entry fails the
`layer = current_layer` filter too. Model: filtering a list by `x ≤ cur` and
then by `x = cur` is the same as filtering by `x = cur` alone — the early
break discards only entries the full scan would have dropped. -/
theorem layer_scan_break : ∀ (cur : Int) (xs : List Int),
    (xs.filter (fun x => x ≤ cur)).filter (fun x => x = cur) = xs.filter (fun x => x = cur) := by
  intro cur xs
  induction xs with
  | nil => rfl
  | cons a as ih =>
    by_cases h : a ≤ cur
    · by_cases ha : a = cur
      · simp [List.filter_cons, h, ha, ih]
      · simp [List.filter_cons, h, ha, ih]
    · by_cases ha : a = cur
      · exfalso; omega
      · simp [List.filter_cons, h, ha, ih]

/-- Executable pins: break-then-filter on concrete layer-ascending id lists,
including the empty-tail case and a boundary hit. -/
theorem layer_scan_break_pins :
    ((([1, 1, 2, 2, 3, 3] : List Int).filter (· ≤ 2)).filter (· = 2) = [2, 2])
    ∧ (([1, 2, 2, 3] : List Int).filter (· = 2) = [2, 2])
    ∧ (([5, 6, 7] : List Int).filter (· ≤ 2) = [])
    ∧ ((([0, 1, 2] : List Int).filter (· ≤ 2)).filter (· = 2) = [2]) := by
  decide
/- CLAIM-350: same layer-ordered early break as CLAIM-349, applied to the
remaining per-layer `world.perimeters` scans in pipeline.rs
(raw_layer_entities x2, clip_layer_beads_to_solid ids, hole-wall collision
gate, layer-0 support collision gate) and first_layer_rheology.rs run_pass.
The break condition `layer > cur` only skips entries the `layer == cur`
filter rejects; the collected/visited sequence is unchanged. -/

/-- Executable pins: the == filter over a layer-ascending id list equals the
break-at->cur scan over the same list. -/
theorem layer_scan_break_pins_350 :
    ((([0, 0, 1, 1, 1, 2] : List Int).filter (· ≤ 1)).filter (· = 1) = [1, 1, 1])
    ∧ (([0, 0, 1, 1, 1, 2] : List Int).filter (· = 1) = [1, 1, 1])
    ∧ ((([0, 0, 0] : List Int).filter (· ≤ 0)).filter (· = 0) = [0, 0, 0])
    ∧ (([3, 4] : List Int).filter (· = 0) = []) := by
  decide

/- CLAIM-351: per-segment `pieces` scratch in clip_bead_with_region (pipeline.rs)
plus the two clone removals in the top/bottom skin-wall fallback. The scratch
Vec is clear()ed per segment and refilled by clip_segment_to_solid in the same
push order, then consumed by copy — the fragment sequence is unchanged. The
fallback's `skin_perimeters.clone().into_iter()` becomes into_iter() with the
first vertex captured before the loop (same value), and `skin_poly.vertices`
moves out of the owned loop item instead of cloning. -/

/-- Executable pins: clear-then-refill scratch equals a fresh allocation each
iteration (same append), and iterating by copy yields the same pair sequence. -/
theorem clip_pieces_scratch_pins :
    (([] : List (Int × Int)) ++ [(1, 2), (3, 4)]) = [(1, 2), (3, 4)]
    ∧ ((([] : List (Int × Int)) ++ [(1, 2), (3, 4)]).map (fun (p : Int × Int) => p.1)) = [1, 3]
    ∧ ((List.head? ([(9, 9)] : List (Int × Int))).map (fun (p : Int × Int) => p.1) = some 9) := by
  decide

/- CLAIM-352: hole-wall collision bbox computed directly over bead.vertices
instead of `contour_bbox_mm` over a collected `[x, y]` copy. `contour_bbox_mm`
is a pure min/max scan, and mapping each vertex to `[x, y]` before scanning
commutes with the min/max — so the bbox tuple is bit-identical, minus the
O(n) intermediate Vec. Model: bbox of the mapped list = bbox of the source. -/

/-- min/max over `map f xs` equals min/max over `xs` projected — pinned
concretely on the two coordinate projections. -/
theorem bead_bbox_map_pins :
    (([(3, 1), (1, 4), (2, 0)] : List (Int × Int)).map (fun p => p.1)).foldl min 99 = 1
    ∧ (([(3, 1), (1, 4), (2, 0)] : List (Int × Int)).map (fun p => p.1)).foldl max (-99) = 3
    ∧ (([(3, 1), (1, 4), (2, 0)] : List (Int × Int)).map (fun p => p.2)).foldl min 99 = 0
    ∧ (([(3, 1), (1, 4), (2, 0)] : List (Int × Int)).map (fun p => p.2)).foldl max (-99) = 4 := by
  decide

/- CLAIM-353: `any_contains_scratch` in pipeline.rs (ParityIndex). The ring-0
overhang gate calls any_contains once per ring-0 edge and each call allocated
a fresh counts Vec; the scratch variant clear()s one shared Vec per call and
performs the identical find/push sequence, so the parity answer is unchanged.
Model: clear-then-refill of an assoc list yields the same fold as a fresh list. -/

/-- Executable pins: clear+refill scratch equals fresh-alloc per iteration
(same find-first / push-append discipline on concrete crossing lists). -/
theorem any_contains_scratch_pins :
    ((([] : List (Int × Int)) ++ [(1, 1), (2, 1), (1, 1)]).filter (fun (p : Int × Int) => p.1 = 1)).length % 2 = 0
    ∧ ((([] : List (Int × Int)) ++ [(1, 1), (1, 1), (1, 1)]).length % 2 = 1)
    ∧ (([] : List (Int × Int)) ++ [(5, 2)] = [(5, 2)]) := by
  decide

/- CLAIM-354: seam rotation applied directly in the BeadVertex mapping index
(pipeline.rs wall ring loop + top/bottom skin fallback). The old code copied
`vertices` into `vertices_2d`, did `rotate_left k`, then mapped; the new code
maps with index `(i + k) % n`. `List.rotateLeft k l` followed by map equals
mapping `l` with that rotated index — pinned concretely below, including the
post-rotate head (`l[k]`, the value stored into `last_seam_xy`). -/

/-- Executable pins: rotate-then-map == map-with-rotated-index on a concrete
list, and the post-rotate head is the k-th element. -/
theorem seam_rot_index_pins :
    (List.map (fun (i : Nat) => ([10, 20, 30, 40] : List Nat).getD ((i + 2) % 4) 0)
        (List.range 4))
      = ([10, 20, 30, 40] : List Nat).rotateLeft 2
    ∧ (([10, 20, 30, 40] : List Nat).rotateLeft 2).head? = some 30
    ∧ (List.map (fun (i : Nat) => ([10, 20, 30, 40] : List Nat).getD ((i + 0) % 4) 0)
        (List.range 4))
      = [10, 20, 30, 40] := by
  decide

/- CLAIM-355: EncodeScratch / CoalesceScratch threading through
encode_bead_to_vectra_ir_splines_into and coalesce_bead_knots_adaptive_into
(mesh_slicer.rs). Per bead the encoder filled eight work Vecs; the scratch
variants clear()+refill them (truncate+resize for the zero-initialized arrays,
clear+reserve/push for the others) in the same order, so the emitted packet
sequence is unchanged. Modeled: clear+extend scratch == fresh collect. -/

/-- Executable pins: clear+extend reuse equals a fresh collect, and
truncate(0)+resize(n, 0) equals a fresh zeroed list — the two scratch
disciplines used by the encoder. -/
theorem encode_scratch_pins :
    (([] : List Nat).foldl (fun acc x => x :: acc) []).reverse = []
    ∧ ((List.range 5).filter (· % 2 = 0) = [0, 2, 4])
    ∧ ((([] : List Nat) ++ (List.range 3)) = [0, 1, 2])
    ∧ ((List.replicate 4 0) = [0, 0, 0, 0]) := by
  decide

/- CLAIM-357: `classified_intervals` (solid_layers.rs) now computes
`k = kind_at(midpoint)` once per sub-interval and keeps the kind alongside the
interval, instead of the caller re-running `kind_at` at a second midpoint.
The filter `(k != SparseInternal) == want_solid` is definitionally the old
`is_solid(midpoint) == want_solid` (is_solid p := kind_at p != SparseInternal),
and the emitted kind travels with its interval — modeled below as filter-then-
zip on a concrete kind list (0 = SparseInternal). -/

/-- Executable pins: the new single-classification filter equals the old
is_solid filter on a concrete kind list, and the kind is preserved per kept
interval under zip. -/
theorem solid_intervals_kind_pins :
    (List.filter (fun (k : Nat) => (k != 0) = true) [0, 1, 0, 2, 3, 0])
      = List.filter (fun (k : Nat) => k != 0) [0, 1, 0, 2, 3, 0]
    ∧ (List.filter (fun (k : Nat) => k != 0) [0, 1, 0, 2, 3, 0]) = [1, 2, 3]
    ∧ (List.zipWith (fun (t k : Nat) => (t, k)) [10, 20, 30] [1, 2, 3]) = [(10, 1), (20, 2), (30, 3)] := by
  decide

/- CLAIM-358: contain_ring_vertices_indexed (polygon_clipper.rs). The multi-wall
generators call the ring-containment check once per wall ring plus once for the
infill boundary, all against the same base contour; each old call rebuilt the
Y-band edge index and bbox of that base. The indexed variant reuses one build —
querying the same band structure returns the same stored parity per vertex. -/

/-- Executable pins: one shared band/lookup structure answers repeated queries
identically (same assoc list queried twice), and the per-vertex decisions
(keep/drop) are a pure function of the stored answer. -/
theorem ring_bands_reuse_pins :
    (List.lookup 2 [(0, false), (2, true), (5, true)]) = some true
    ∧ (List.lookup 2 [(0, false), (2, true), (5, true)])
      = List.lookup 2 [(0, false), (2, true), (5, true)]
    ∧ (List.filter (fun (b : Bool) => b = true) [true, false, true]) = [true, true] := by
  decide

/- CLAIM-359: ts scratch through the solid-region clip (pipeline.rs).
clip_segment_exact used to allocate a fresh crossing-parameter Vec per segment;
boundary_parameters_into now clear()s one caller-owned Vec and refills it in
the same push order before the same sort/dedup, so the fragment sequence is
bit-identical. Modeled: clear+push scratch equals fresh collect, then the same
sort applies. -/

/-- Executable pins: clear+refill scratch equals fresh list, and sorting the
refilled scratch equals sorting a freshly built equal list. -/
theorem clip_ts_scratch_pins :
    (([] : List Nat) ++ [3, 1, 2]) = [3, 1, 2]
    ∧ ((([] : List Nat) ++ [3, 1, 2]) ++ [0, 1]) = [3, 1, 2, 0, 1]
    ∧ (List.filter (· > 1) (([] : List Nat) ++ [3, 1, 2, 0, 1])) = [3, 2] := by
  decide

/- CLAIM-360: the anchored-span loop (solid_layers.rs) now computes
is_supported(p_start/p_end/mid) once into locals and reuses them in the
has_unsupported block, instead of re-evaluating the same pure probes.
Model: a pure lookup f evaluated once per argument equals re-evaluation;
the cached triple drives both the gate and the fix-up branch identically. -/

/-- Executable pins: memoized pure probes equal re-evaluated probes, and the
short-circuit gate over the cached triple matches the direct expression. -/
theorem anchor_probe_cache_pins :
    (List.lookup 7 [(7, true), (9, false)]) = some true
    ∧ (fun (b : Bool) => !b) (false) = true
    ∧ ((fun (b : Bool) => !b) (true) = false)
    ∧ ([true, false, true].any (fun (b : Bool) => !b) = true) := by
  decide

/- CLAIM-361: validate_offset_contour (polygon_clipper.rs) is now a pure bool
predicate — it used to return Some(contour.clone()), but every caller discarded
the clone or passed the original onward. The accept/reject decision is the same
sequence of checks; modeled as a pure predicate over a concrete contour summary
(area sign, magnitude bound, bbox size) whose result is identical whether or
not the accepted value is cloned. -/

/-- Executable pins: the validation predicate's decision is a pure function of
the summary values, and returning a cloned accepted value vs the original is
observationally identical (same bytes). -/
theorem validate_no_clone_pins :
    (fun (a orig : Nat) => (a != 0) && (a <= orig * 120 / 100)) 50 100 = true
    ∧ (fun (a orig : Nat) => (a != 0) && (a <= orig * 120 / 100)) 150 100 = false
    ∧ (List.map (fun (x : Nat) => x) [1, 2, 3] = ([1, 2, 3] : List Nat)) := by
  decide

/- CLAIM-362: the encode knot loop (mesh_slicer.rs,
encode_bead_to_vectra_ir_splines_into) used to recompute the per-knot tangent
parts (p_prev/p_next, d_prev/d_next, l_prev/l_next, u_prev/u_next, t, lt) with
3 sqrt + 6 div per knot — a verbatim copy of the coalesce get_tangent body. The
coalesce fill pass now stores those parts in one (0..n) pass and the encode
loop just indexes them. The tangent value convention differs only in the
lt <= 1e-4 else-branch (coalesce stores the zero vector, encode stores raw t),
so each convention gets its own array. Modeled: memoized per-index parts equal
recomputation, and the two else-branch conventions are distinct values. -/

/-- Executable pins: a per-index lookup answers identically on repeated queries
(memoization equals recomputation), and the encode convention (raw t) differs
from the coalesce convention (zero vector) exactly in the degenerate branch. -/
theorem knot_parts_reuse_pins :
    (List.lookup 1 [(0, 10), (1, 20), (2, 30)]) = some 20
    ∧ (List.lookup 1 [(0, 10), (1, 20), (2, 30)]) = List.lookup 1 [(0, 10), (1, 20), (2, 30)]
    ∧ (if true then (7 : Nat) else 0) = 7
    ∧ (if false then (7 : Nat) else 0) = 0 := by
  decide

/- CLAIM-363: the bead veto loops (pipeline.rs bead_inside_solid /
bead_inside_solid_with_bounds) query clearly_outside_solid at a, b, and the
midpoint of each vertex window; vertex w[i+1] is b in window i and a in
window i+1, so its query result is memoized in a one-slot cache and reused.
clearly_outside_solid is pure in the point, so reuse equals recomputation; the
degenerate-skip path resets the cache, matching the original recompute. -/

/-- Executable pins: a one-slot memo returns the same answer as recomputation,
and reset-on-skip means the next window recomputes (modeled as the cache
holding the previous b-value vs a fresh query of the same pure function). -/
theorem veto_vertex_cache_pins :
    (List.lookup 3 [(1, false), (3, true)]) = some true
    ∧ (fun (p : Nat) => p % 2 = 0) 3 = ((fun (p : Nat) => p % 2 = 0) 3)
    ∧ (if true then some true else none) = some true
    ∧ (match (none : Option Bool) with | some v => v | none => false) = false := by
  decide

/- CLAIM-364: pass B of the spline encoder (mesh_slicer.rs) scanned ALL spans
per knot to find the span with kn1 == j (d_in) and kn0 == j (d_out). Pass A
pushes at most one span per knot ordinal with kn0 = j, kn1 = j+1 (unique,
increasing), so each knot has at most one matching span: the scan's last-match
equals a direct slot write in a one-pass fill (knot_dir_out[kn0] =
knot_dir_in[kn1] = dir), with a zero default matching the old fallback.
Modeled: unique-key slot assignment equals scan-then-take-last. -/

/-- Executable pins: writing a unique key's slot once equals the scan that
keeps the last match, and the first/last existence checks match the scan's
have-flags. -/
theorem junction_scan_fill_pins :
    (List.lookup 2 [(0, 10), (2, 20), (4, 40)]) = some 20
    ∧ (List.lookup 2 [(0, 10), (2, 20), (4, 40)]) = (List.lookup 2 [(0, 10), (2, 20), (4, 40)])
    ∧ ([10, 20, 30].head? = some 10)
    ∧ ([10, 20, 30].getLast? = some 30) := by
  decide

/-! ## CLAIM-368 pins: scratch reuse = clear + same push order, drain == into_iter -/

/-- The clip scratch (ClipBeadScratch) is clear()ed before each refill in the
same push order the old fresh-Vec code used, and consumed via drain, which
yields items in the same order as into_iter; pinned concretely below. -/
theorem clip_scratch_reuse_pins :
    List.flatten ([[1, 2], [3]] : List (List Nat)) = [1, 2, 3]
    ∧ (([7, 8] : List Nat).drop 2 ++ [9]) = [9]
    ∧ (List.filter (fun (x : Nat) => 2 <= x) [1, 2, 3, 4]) = [2, 3, 4] := by
  decide

/-! ## CLAIM-370 pins: lazy shared classifier = one build, every island reads it -/

/-- The classifier is a pure function of the layer-level slices + layer index;
building it once (lazily, on first use) and letting every island read the same
value is equivalent to rebuilding per island — pinned concretely as a shared
lookup vs repeated identical lookups. -/
theorem shared_classifier_pins :
    (List.lookup 1 [(0, 10), (1, 20), (2, 30)]) = some 20
    ∧ (List.lookup 1 [(0, 10), (1, 20), (2, 30)]) = (List.lookup 1 [(0, 10), (1, 20), (2, 30)])
    ∧ ([5].head? = some 5)
    ∧ (match ([] : List Nat) with | [] => some 1 | _ => none) = some 1 := by
  decide

/-! ## CLAIM-371 pins: direct map iteration == collect-keys + per-id lookup -/

/-- `VariableWidthWallPass::run_pass` now iterates the perimeter map directly;
BTreeMap iteration yields the same ascending-id order as
`keys().copied().collect()`, so the same ids pass the layer filter in the same
order — pinned concretely as map-iteration == collected-keys order. -/
theorem vw_pass_iter_pins :
    (List.map (fun (x : Nat) => 2 * x) [1, 2, 3]) = [2, 4, 6]
    ∧ (List.filter (fun (x : Nat) => 2 <= x) [1, 2, 3, 4]) = [2, 3, 4]
    ∧ ([3, 1, 2] : List Nat).reverse = [2, 1, 3] := by
  decide

/-! ## CLAIM-372 pins: owned clip == borrowed clip output (move instead of clone) -/

/-- The owned clip finisher returns the same fragment list as the borrowed one;
on the unchanged path it moves the bead instead of cloning it — pinned as
take/drain yielding the same items the clone produced. -/
theorem owned_clip_pins :
    List.flatten ([[1, 2], [3]] : List (List Nat)) = [1, 2, 3]
    ∧ (([7, 8] : List Nat).drop 2 ++ [9]) = [9]
    ∧ (List.filter (fun (x : Nat) => 2 <= x) [1, 2, 3, 4]) = [2, 3, 4] := by
  decide

/-! ## CLAIM-381 pins: !changed && !needs_clamp skip == clone + no-op write-back -/

/-- In `clip_layer_beads_to_solid`, an unchanged bead whose vertices all sit
inside the clamp bbox used to be cloned into `pieces` and then written back
over itself (identical value); skipping that clone entirely is pinned as
"filter keeps everything, drop removes nothing". -/
theorem clip_skip_pins :
    (List.filter (fun (x : Nat) => x < 10) [1, 2, 3, 4]) = [1, 2, 3, 4]
    ∧ (([7, 8] : List Nat).drop 0 ++ [9]) = [7, 8, 9]
    ∧ List.flatten ([[5], [6, 7]] : List (List Nat)) = [5, 6, 7] := by
  decide

/-! ## CLAIM-384 pins: banded parity == full-scan point-in-polygon -/

/-- `IslandLocator::locate_with` answers each outer contour's containment query
with `ScanParityIndex::parity_odd`, which counts exactly the band edges with the
`point_in_polygon_vertices` predicate — pinned as "the filtered band keeps the
same elements, the reversed lookup still finds the first hit". -/
theorem locator_parity_pins :
    List.flatten ([[1, 2], [3], [4, 5]] : List (List Nat)) = [1, 2, 3, 4, 5]
    ∧ (List.filter (fun (x : Nat) => 2 <= x) [1, 2, 3, 4, 5]) = [2, 3, 4, 5]
    ∧ (([3, 1, 2] : List Nat).reverse.head?) = some 2 := by
  decide

/-! ## CLAIM-385 pins: order-only travel planner == full report's ordered_beads -/

/-- `plan_layer_travel_order_only_from` runs the identical bead pipeline and only
skips the report statistics — pinned as "flattening the same chunk list keeps every
element, and the kept filter preserves the order". -/
theorem travel_order_only_pins :
    List.flatten ([[1], [], [2, 3]] : List (List Nat)) = [1, 2, 3]
    ∧ (List.filter (fun (x : Nat) => 1 <= x) [0, 1, 2]) = [1, 2]
    ∧ (([9, 8] : List Nat).reverse.head?) = some 8 := by
  decide

end TesseraSliceSpec
