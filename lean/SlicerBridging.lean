import TesseraSliceSpec
import SlicerInfill

namespace TesseraSliceSpec

/-!
# SlicerBridging — executable contract for the bridge-scan chord lattice

Ground truth: `crates/tessera-slicer/src/bridging.rs`
(`collect_bridge_spans_indexed`). The scan samples each candidate bridge chord
on a lattice to detect solid-to-air transitions via even-odd parity against the
previous layer's contours (Y-band edge index).

CLAIM-304 (design-doc `AUTOPILOT_PLAN_2026-11-12.md` Q5 fallback): the chord
sample step is DOUBLED from `spacing_mm / 2` to `spacing_mm` (keeping the
0.10 mm floor, also doubled). Consequences pinned here:

* `chordSampleStep`: effective step = `max(spacing/2, 0.1 mm) · 2` ≥ 0.2 mm.
* `chordNumSamples`: the lattice has `max(2, ⌊len/step⌋)` samples (Rust
  `(chord_len / sample_step).max(2.0) as usize` truncates toward zero = floor
  for positive values).
* `chordDsBound`: the realized lattice pitch `ds = len / numSamples` is at
  most `len / 2` (the `max 2` floor guarantees the lattice never degenerates).
* `transitionDetectedWithinOneCell`: a true solid-to-air transition strictly
  between two lattice points is detected at the LATER point, so the detected
  position overshoots the truth by strictly less than one cell `ds` per side.
* `spanDetectedEdgesWithinOneCell` + `spanLengthErrorBounded` (CLAIM-307): the
  composed span-level consequence, stated precisely: BOTH detected span edges
  land within one cell to the RIGHT of the true void boundaries, so the
  emitted span is a rightward SHIFT of the true void — its length errs by
  ≤ `ds` upward and < `ds` downward (NOT a pure ≤ 2·ds overestimate; the
  earlier prose bound was loose). The trailing (high-s) edge always extends
  into solid — the conservative, anchor-deeper direction; the leading edge
  may start up to one cell later, inside the void. The sag penalty (δ ∝ L⁴)
  is bounded by the length error (design-doc quality argument).

All units are milli-mm (Int) so every statement kernel-decides; the Rust side
mirrors the formulas in f64 and is pinned by `lean_contract_bridge`.
-/

/-- Effective chord sample step in milli-mm: the design-doc fallback doubles
    the original `spacing/2` (0.10 mm floor) to `spacing` (0.20 mm floor). -/
def chordSampleStep (spacingMilli : Int) : Int :=
  (max (spacingMilli / 2) 100) * 2

/-- Number of parity samples along a chord of `lenMilli` milli-mm:
    Rust `(chord_len / sample_step).max(2.0) as usize` — truncation = floor
    on positives, with the 2-sample floor. -/
def chordNumSamples (lenMilli spacingMilli : Int) : Int :=
  max 2 (lenMilli / chordSampleStep spacingMilli)

/-- Realized lattice pitch: Rust `ds = chord_len / (num_samples as f64)` —
    the Int model floors the quotient (the f64 value differs by < 1 milli,
    which only shifts samples within a cell; the count pins are exact). -/
def chordDs (lenMilli spacingMilli : Int) : Int :=
  lenMilli / chordNumSamples lenMilli spacingMilli

/-- The step floor: ≥ 0.2 mm for any spacing. -/
theorem chord_step_ge_200 (s : Int) : chordSampleStep s ≥ 200 := by
  have h := Int.le_max_right (s / 2) 100
  simp only [chordSampleStep]
  omega

/-- The lattice never degenerates: at least 2 samples. -/
theorem chord_num_samples_ge_2 (len s : Int) : chordNumSamples len s ≥ 2 := by
  simp only [chordNumSamples]
  exact Int.le_max_left 2 (len / chordSampleStep s)

/-- The realized pitch is at most half the chord (len ≥ 0): `2·ds ≤ len`,
    i.e. `ds ≤ len/2` — the `max 2` floor in `chordNumSamples` bounds `ds`. -/
theorem chord_ds_mul_bound (len s : Int) (hlen : 0 ≤ len) :
    2 * chordDs len s ≤ len := by
  have hn : 2 ≤ chordNumSamples len s := chord_num_samples_ge_2 len s
  have hnpos : 0 ≤ chordNumSamples len s := by omega
  have hz : chordNumSamples len s ≠ 0 := by omega
  have h1 : len / chordNumSamples len s * chordNumSamples len s ≤ len :=
    Int.ediv_mul_le len hz
  have h2 : 0 ≤ len / chordNumSamples len s := Int.ediv_nonneg hlen hnpos
  have h3 : 2 * (len / chordNumSamples len s)
      ≤ chordNumSamples len s * (len / chordNumSamples len s) :=
    Int.mul_le_mul_of_nonneg_right hn h2
  rw [Int.mul_comm (chordNumSamples len s) (len / chordNumSamples len s)] at h3
  show 2 * (len / chordNumSamples len s) ≤ len
  omega

/-- A transition strictly inside a lattice cell is detected at the cell's
    far endpoint: overshoot strictly less than one pitch `ds` per side. -/
theorem transitionDetectedWithinOneCell (sk t ds : Int) (hgt : sk < t)
    (_hle : t ≤ sk + ds) : sk + ds - t < ds := by
  omega

/-- Composed span-level bound (CLAIM-307): with the true void `(bl, br)`
    sampled on the lattice (left transition in the cell `(sl, sl+ds]`, right
    transition in the cell `[sr-ds, sr)`), BOTH detected span edges
    (`sl+ds` and `sr`) land within one cell to the RIGHT of the true
    boundaries: the leading edge is late by `[0, ds)`, the trailing edge by
    `(0, ds]`. -/
theorem spanDetectedEdgesWithinOneCell (sl sr bl br ds : Int)
    (hsl : sl < bl) (hbl : bl ≤ sl + ds)
    (hbr : sr - ds ≤ br) (hsr : br < sr) :
    0 ≤ sl + ds - bl ∧ sl + ds - bl < ds ∧ 0 < sr - br ∧ sr - br ≤ ds := by
  omega

/-- Composed span-level length bound (CLAIM-307): the detected span length
    `sr - sl - ds` errs against the true void length `br - bl` by at most one
    cell — ≤ `ds` upward and < `ds` downward. The emitted span is a
    rightward shift of the true void, not a pure overestimate. -/
theorem spanLengthErrorBounded (sl sr bl br ds : Int)
    (hsl : sl < bl) (hbl : bl ≤ sl + ds)
    (hbr : sr - ds ≤ br) (hsr : br < sr) :
    (sr - sl - ds) - (br - bl) ≤ ds ∧ (br - bl) - (sr - sl - ds) < ds := by
  omega

/-- Executable pins (milli-mm): step formula, count formula incl. the
    2-sample floor, and the realized pitch. -/
theorem chord_lattice_pins :
    chordSampleStep 420 = 420
    ∧ chordSampleStep 100 = 200
    ∧ chordNumSamples 10000 420 = 23
    ∧ chordNumSamples 840 420 = 2
    ∧ chordNumSamples 100 420 = 2
    ∧ chordDs 10000 420 = 434 := by
  decide

/-! ## CLAIM-309: angle-0 sorted-crossing parity scan

Along an angle-0 chord the query height `py` is constant, so the even-odd
parity query `inside(s) = #{crossings x_at > s} mod 2` ranges over a
per-chord-constant crossing list. The Rust fast path sorts that list once per
chord and answers each sample with a monotone pointer walk: advance `ptr`
while `xs[ptr] ≤ s`, then `inside = (m - ptr) % 2 == 1`. Two facts make this
bit-exact equivalent to the per-sample band scan:

1. parity is order-invariant (sorting the crossing list is sound), and
2. on an ascending list the pointer walk computes exactly the strict-greater
   count, so `(m - ptr) % 2` equals `parityGt`.
-/

/-- The even-odd inside test along a scanline: parity of the number of
crossings strictly right of `s`. -/
def parityGt (xs : List Int) (s : Int) : Bool :=
  (xs.filter (· > s)).length % 2 == 1

/-- The Rust pointer walk: number of leading elements of `xs` that are `≤ s`.
In Rust the pointer persists across samples; per sample it has advanced past
exactly the elements `≤ s` seen so far, which on an ascending list is this
count (see `walkLe_count_gt`). -/
def walkLe : List Int → Int → Nat
  | [], _ => 0
  | x :: rest, s => if x ≤ s then 1 + walkLe rest s else 0

/-- Self-contained ascending-list predicate (core `List.Sorted` API is awkward
for the induction we need). -/
inductive Asc : List Int → Prop
  | nil : Asc []
  | cons : ∀ x xs, (∀ y ∈ xs, x ≤ y) → Asc xs → Asc (x :: xs)

theorem walkLe_le_length : ∀ (xs : List Int) (s : Int), walkLe xs s ≤ xs.length := by
  intro xs s
  induction xs with
  | nil => simp [walkLe]
  | cons x rest ih =>
    have ih' := ih
    by_cases h : x ≤ s
    · have hdec : decide (x ≤ s) = true := by simp [h]
      have hwalk : walkLe (x :: rest) s = 1 + walkLe rest s := by
        show (if x ≤ s then 1 + walkLe rest s else 0) = 1 + walkLe rest s
        rw [if_pos h]
      simp only [List.length_cons]
      omega
    · have hdec : decide (x ≤ s) = false := by simp [h]
      have hwalk : walkLe (x :: rest) s = 0 := by
        show (if x ≤ s then 1 + walkLe rest s else 0) = 0
        rw [if_neg h]
      simp only [List.length_cons]
      omega

/-- Tail of an ascending list is ascending. -/
theorem Asc.tail : ∀ {x : Int} {xs : List Int}, Asc (x :: xs) → Asc xs := by
  intro x xs h
  cases h with
  | cons _ _ _ hxs => exact hxs

/-- KEY THEOREM: on an ascending list, the pointer walk consumes exactly the
elements `≤ s`, so the remaining count `length - walkLe` equals the number of
elements strictly greater than `s`. This is the per-sample invariant of the
Rust merge-walk. -/
theorem walkLe_count_gt : ∀ (xs : List Int) (s : Int), Asc xs →
    xs.length - walkLe xs s = (xs.filter (· > s)).length := by
  intro xs s hasc
  induction xs with
  | nil => simp [walkLe]
  | cons x rest ih =>
    have hrest : Asc rest := Asc.tail hasc
    have hlen : walkLe rest s ≤ rest.length := walkLe_le_length rest s
    cases hasc with
    | cons _ _ hall _ =>
      by_cases hx : x ≤ s
      · have hdec : decide (x ≤ s) = true := by simp [hx]
        have hgt : decide (x > s) = false := by
          have hns : ¬x > s := by omega
          simp [hns]
        have hwalk : walkLe (x :: rest) s = 1 + walkLe rest s := by
          show (if x ≤ s then 1 + walkLe rest s else 0) = 1 + walkLe rest s
          rw [if_pos hx]
        have hfilt : (x :: rest).filter (· > s) = rest.filter (· > s) := by
          simp only [List.filter_cons]
          exact if_neg (by rw [hgt]; exact fun hq => Bool.noConfusion hq)
        have hih := ih hrest
        simp only [List.length_cons, hwalk, hfilt]
        omega
      · have hdec : decide (x ≤ s) = false := by simp [hx]
        have hgt : decide (x > s) = true := by
          have hns : x > s := by omega
          simp [hns]
        have hallDec : ∀ y ∈ rest, decide (y > s) = true := by
          intro y hy
          have hle := hall y hy
          have hygt : y > s := by omega
          simp [hygt]
        have hwalk : walkLe (x :: rest) s = 0 := by
          show (if x ≤ s then 1 + walkLe rest s else 0) = 0
          rw [if_neg hx]
        have hfilt : (x :: rest).filter (· > s) = x :: rest := by
          simp only [List.filter_cons]
          rw [if_pos hgt]
          congr 1
          exact List.filter_eq_self.mpr (fun y hy => hallDec y hy)
        simp only [List.length_cons, hwalk, hfilt, List.length_cons]
        omega

/-- COROLLARY: the Rust decision `(m - ptr) % 2 == 1` equals `parityGt` on an
ascending crossing list. -/
theorem walk_parity_correct : ∀ (xs : List Int) (s : Int), Asc xs →
    parityGt xs s = ((xs.length - walkLe xs s) % 2 == 1) := by
  intro xs s hasc
  unfold parityGt
  rw [walkLe_count_gt xs s hasc]

/-- Parity of the strict-greater count is invariant under permutation: the
Rust sort of the per-chord crossing list cannot change the inside verdict.
(Core `List.Perm.filter` + `length_eq`.) -/
theorem parityGt_perm : ∀ (xs ys : List Int) (s : Int), xs.Perm ys →
    parityGt xs s = parityGt ys s := by
  intro xs ys s hperm
  unfold parityGt
  have h := hperm.filter (· > s)
  rw [h.length_eq]

/-- Executable pins for the walk + parity model. -/
theorem parity_walk_pins :
    parityGt [5, 1, 4] 0 = true
    ∧ parityGt [5, 1, 4] 2 = false
    ∧ parityGt [1, 4, 5] 2 = parityGt [5, 1, 4] 2
    ∧ walkLe [1, 3, 5, 7] 4 = 2
    ∧ walkLe [1, 3, 5, 7] 0 = 0
    ∧ walkLe ([] : List Int) 9 = 0
    ∧ (([1, 3, 5, 7] : List Int).length - walkLe [1, 3, 5, 7] 5) % 2 == 1 := by
  decide

/-! ## CLAIM-311: general-angle sorted-crossing scan (c-band soundness)

CLAIM-309's fast path needed the query height to be constant along the chord
(angle 0). For a general sweep angle the even-odd inside test is instead
evaluated with the ray cast ALONG the chord direction `+u`: at a generic
sample the ray-direction choice does not change the even-odd verdict, so

  supported(s) = #{scanline crossings with s' > s} mod 2 == 1,

the same `parityGt` shape on the s-parameterized crossing list of scanline
`c`. That list is a per-scanline constant: the Rust fast path collects it
from a c-band CSR index over the previous layer's edges (each edge rotated
to (c, s) coordinates and registered in every c-band its c-span overlaps),
sorts it, and answers every sample of every interval on the scanline with
the SAME pointer walk already proven correct (`walkLe_count_gt`,
`walk_parity_correct` — reused verbatim; no new parity proof).

The one new proof obligation is the BAND-SUPERSET lemma: an edge whose
c-span is `[lo, hi]` is registered in c-bands `[bandOf lo, bandOf hi]`, and
a scanline that can toggle the edge satisfies `lo ≤ c < hi`, so its band
`bandOf c` lies inside the registration range — the visited candidate set
is a superset of the toggling set, hence the crossing list is complete.
-/

/-- The c-band of coordinate `y` under band height `h` anchored at `minY`.
Rust: `((y - min_y) / band_h) as isize` on non-negatives = truncated (floor)
division, exactly `Int.ediv` here. -/
def bandOf (minY h y : Int) : Int := (y - minY) / h

/-- Band index is monotone in the coordinate (band height positive): the
cornerstone of the superset lemma. -/
theorem bandOf_le : ∀ (minY h a b : Int), 0 < h → a ≤ b → bandOf minY h a ≤ bandOf minY h b := by
  intro minY h a b hh hab
  unfold bandOf
  have hsub : a - minY ≤ b - minY := by omega
  exact Int.ediv_le_ediv hh hsub

/-- BAND-SUPERSET LEMMA: an edge with c-span `[lo, hi]` is registered in
c-bands `[bandOf lo, bandOf hi]`; a scanline `c` that toggles the edge
satisfies `lo ≤ c < hi` (the toggle predicate `(c0 > c) ≠ (c1 > c)` holds
exactly when `c ∈ [min c0 c1, max c0 c1)`), so its band lies inside the
registration range — the scanline's candidate visit set contains every
edge it can toggle. -/
theorem toggle_band_covered : ∀ (minY h lo hi c : Int), 0 < h → lo ≤ c → c < hi →
    bandOf minY h lo ≤ bandOf minY h c ∧ bandOf minY h c ≤ bandOf minY h hi := by
  intro minY h lo hi c hh hlo hhi
  have h1 := bandOf_le minY h lo c hh hlo
  have hle : c ≤ hi := by omega
  have h2 := bandOf_le minY h c hi hh hle
  exact ⟨h1, h2⟩

/-- Executable pins for the general-angle model (plain `decide`, axiom-free):
band containment on a concrete lattice, and the chord-direction parity walk
on an s-parameterized crossing list — the same strict-greater parity the
Rust `(m - ptr) % 2` decision computes for all four sweep angles. -/
theorem general_angle_band_pins :
    bandOf 0 10 15 = 1
    ∧ bandOf 0 10 3 = 0
    ∧ bandOf 0 10 26 = 2
    ∧ (bandOf 0 10 3 ≤ bandOf 0 10 15 ∧ bandOf 0 10 15 ≤ bandOf 0 10 26)
    ∧ (bandOf 5 7 40 = 5)
    ∧ parityGt [1, 4, 9] 0 = true
    ∧ parityGt [1, 4, 9] 4 = true
    ∧ parityGt [1, 4, 9] 9 = false
    ∧ walkLe [1, 4, 9] 4 = 2
    ∧ (([1, 4, 9] : List Int).length - walkLe [1, 4, 9] 0) % 2 == 1 := by
  decide

/- CLAIM-337: hoisted c-projection memoization. The Rust code projects every
vertex/edge endpoint onto the scanline normal (`c = p[0]*nx + p[1]*ny`) ONCE
into an array and reads it back in the min/max pass, the CSR band
registration, and every per-scanline edge test, instead of recomputing the
identical expression each time. The model: `cproj` maps the vertex list; a
`List.map` lookup returns exactly the direct evaluation of the projection at
that index — so every read site sees the same value the recomputation would
produce. -/

/-- The c-projection of a 2D point onto a unit normal, in the Int model. -/
def cproj (nx ny : Int) (p : Int × Int) : Int := p.1 * nx + p.2 * ny

/-- MEMOIZATION LEMMA: reading the hoisted projection array at index `i`
equals evaluating the projection directly on the vertex — the value every
pre-hoist recomputation produced. -/
theorem cproj_lookup : ∀ (xs : List (Int × Int)) (f : Int × Int → Int) (i : Nat),
    (xs.map f)[i]? = (xs[i]?.map f) :=
  fun _ _ _ => List.getElem?_map

/-- COROLLARY: at a valid index the hoisted array holds exactly the direct
projection of the vertex — the value every pre-hoist recomputation produced. -/
theorem cproj_lookup_valid : ∀ (nx ny : Int) (verts : List (Int × Int)) (i : Nat)
    (hi : i < verts.length),
    (verts.map (cproj nx ny))[i]? = some (cproj nx ny (verts.get ⟨i, hi⟩)) := by
  intro nx ny verts i hi
  rw [cproj_lookup, List.getElem?_eq_getElem hi]
  rfl

/-- Executable pins: the hoisted array over a concrete lattice equals the
direct per-vertex evaluation at every read site, including the wrap-around
edge (last vertex -> first) the closed-contour band registration uses. -/
theorem cproj_hoist_pins :
    ([(1, 2), (3, 4), (5, 6)].map (cproj 3 5)) = [13, 29, 45]
    ∧ ([(1, 2), (3, 4), (5, 6)].map (cproj 3 5))[2]? = some (cproj 3 5 (5, 6))
    ∧ ([(0, 0), (10, 0), (10, 10), (0, 10)].map (cproj (-1) 0)) = [0, -10, -10, 0]
    ∧ ([(7, 1), (2, 9)].map (cproj 2 (-3)))[0]? = some 11
    ∧ ([(7, 1), (2, 9)].map (cproj 2 (-3)))[1]? = some (cproj 2 (-3) (2, 9)) := by
  decide

/- CLAIM-343: scratch-buffer reuse in the bridge-span scanline loop
(bridging.rs `collect_bridge_spans_inner`), same discipline as CLAIM-341/342:
per-scanline Vecs (s_hits, kept, base_intervals, hole_s_hits, hole_kept,
next_intervals, current_sub, split, crossings) are now declared once and
clear()ed per iteration, with pair-swap for the dedup handoff
(`s_hits = kept` became `swap(s_hits, kept)`). Same push order -> bit-identical
spans. Model: `swapL` pair swap (from SlicerInfill discipline), clear as `++ []`. -/

/-- Executable pins: dedup handoff by swap — after swap the scanline buffer
holds the kept (deduped) values and the scratch holds the stale ones, which
the next-iteration clear empties; double swap is the identity. -/
theorem bridge_scratch_swap_pins :
    (swapL ([1, 2], [3, 4])).1 ++ [] = [3, 4]
    ∧ (swapL ([1, 2], [3, 4])).2 ++ ([] ++ [7]) = [1, 2, 7]
    ∧ swapL (swapL ([5, 6], [8])) = ([5, 6], [8]) := by
  decide

/-! ## CLAIM-367 pins: scratch reuse = clear + same push order -/

/-- The 4-angle bridge sweep now reuses one scratch: a cleared (dropped-all)
buffer refilled by appends holds the same contents as a fresh buffer, and
flattening per-band buckets equals the flat push sequence. -/
theorem bridge_scratch_reuse_pins :
    (([9, 9, 9] : List Nat).drop 3 ++ [1, 2, 3]) = [1, 2, 3]
    ∧ (List.flatten ([[1, 2], ([] : List Nat), [3]] : List (List Nat)) = [1, 2, 3])
    ∧ (([7] : List Nat).drop 1 = []) := by
  decide

end TesseraSliceSpec
