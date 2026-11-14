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

/-! ## 3. Raft — explicit 3-tier serpentine lattice (CLAIM-302)

Restates the old membership-only model (`raftLayer l := l < raftLayers`) as the
concrete lattice built by adhesion.rs `generate_raft`: three serpentine raster
tiers over the margin-expanded bbox — Base (along X, w 800 µm, h 300 µm,
spacing 2500 µm), Interface (along Y, 500/250/1000), Surface (along X,
400/200/380). Lines sit at `min + half + i·spacing` with an INCLUSIVE upper
bound (`while c ≤ max` — unlike ironing's strict `<`), and the model prints
`0.75 mm + airGap` above the bed.
-/

/-- Tier dimensions (µm): (width, height, spacing) per tier. -/
def raftBaseDims : Int × Int × Int := (800, 300, 2500)
def raftIfaceDims : Int × Int × Int := (500, 250, 1000)
def raftSurfDims : Int × Int × Int := (400, 200, 380)

/-- Line coordinate of raster line `i` in a tier: half-width offset into the
    span, then every `spacing` (µm fixed point). -/
def raftLinePos (minC half spacing : Int) (i : Nat) : Int :=
  minC + half + (i : Int) * spacing

/-- Number of raster lines in a tier: `start + i·spacing ≤ max` (inclusive),
    i.e. `⌊(max − start) / spacing⌋ + 1` when `max ≥ start`, else 0. -/
def raftLineCount (minC maxC half spacing : Int) : Nat :=
  Int.toNat (if maxC - (minC + half) < 0 then 0 else (maxC - (minC + half)) / spacing + 1)

/-- Raster lines strictly increase with the index (positive spacing). -/
theorem raft_lines_strictly_increasing (minC half spacing : Int) (hs : 0 < spacing)
    {i j : Nat} (hij : i < j) :
    raftLinePos minC half spacing i < raftLinePos minC half spacing j := by
  unfold raftLinePos
  have hij' : (i : Int) < (j : Int) := by omega
  have h := Int.mul_lt_mul_of_pos_right hij' hs
  omega

/-- Every counted line stays within the (inclusive) span bound. -/
theorem raft_line_within_span (minC maxC half spacing : Int) (hs : 0 < spacing)
    (hspan : minC + half ≤ maxC) (i : Nat) (hi : i < raftLineCount minC maxC half spacing) :
    raftLinePos minC half spacing i ≤ maxC := by
  unfold raftLineCount at hi
  rw [if_neg (by omega : ¬ (maxC - (minC + half) < 0))] at hi
  have hi' : (i : Int) < (maxC - (minC + half)) / spacing + 1 := Int.lt_toNat.mp hi
  unfold raftLinePos
  have hle : ((maxC - (minC + half)) / spacing) * spacing ≤ maxC - (minC + half) :=
    Int.ediv_mul_le _ (by omega)
  have him : ((i : Int) + 1) * spacing
      ≤ ((maxC - (minC + half)) / spacing + 1) * spacing :=
    Int.mul_le_mul_of_nonneg_right (by omega) (by omega)
  have hexpA : ((i : Int) + 1) * spacing = (i : Int) * spacing + spacing := by
    rw [Int.add_mul, Int.one_mul]
  have hexp : ((maxC - (minC + half)) / spacing + 1) * spacing
      = ((maxC - (minC + half)) / spacing) * spacing + spacing := by
    rw [Int.add_mul, Int.one_mul]
  have h0 : 0 ≤ (i : Int) * spacing := Int.mul_nonneg (by omega) (by omega)
  omega

/-- The line just past the count would exceed the span (count is maximal). -/
theorem raft_line_below_count (minC maxC half spacing : Int) (hs : 0 < spacing)
    (hspan : minC + half ≤ maxC) (i : Nat) (hi : raftLineCount minC maxC half spacing ≤ i) :
    maxC < raftLinePos minC half spacing i := by
  have hle : (raftLineCount minC maxC half spacing : Int) ≤ (i : Int) := by
    exact_mod_cast hi
  unfold raftLineCount at hle
  rw [if_neg (by omega : ¬ (maxC - (minC + half) < 0))] at hle
  have hself := Int.self_le_toNat ((maxC - (minC + half)) / spacing + 1)
  have hq1 : ((maxC - (minC + half)) / spacing + 1 : Int) ≤ (i : Int) := by omega
  have hlt : (maxC - (minC + half)) / spacing < (i : Int) := by omega
  have hiff := Int.ediv_lt_iff_lt_mul (a := maxC - (minC + half)) (b := (i : Int))
    (c := spacing) (by omega)
  rw [hiff] at hlt
  unfold raftLinePos
  omega

/-- Serpentine direction of raster line `i`: +1 rightward on even lines,
    −1 (flipped) on odd lines (adhesion.rs `flip = !flip` per line). -/
def raftSerpentineDir (i : Nat) : Int := if i % 2 = 0 then 1 else -1

theorem raft_serpentine_alternates (i : Nat) :
    raftSerpentineDir i + raftSerpentineDir (i + 1) = 0 := by
  unfold raftSerpentineDir
  by_cases h : i % 2 = 0
  · have h1 : (i + 1) % 2 = 1 := by omega
    simp [h, h1]
  · have h0 : i % 2 = 1 := by omega
    have h1 : (i + 1) % 2 = 0 := by omega
    simp [h0, h1]

/-- Z stack (µm above the bed): base top 300, interface 550, surface 750. -/
def raftZBase (bed : Int) : Int := bed + 300
def raftZIface (bed : Int) : Int := raftZBase bed + 250
def raftZSurf (bed : Int) : Int := raftZIface bed + 200

/-- The model lifts by the full raft stack plus the air gap (µm):
    300 + 250 + 200 + airGap (adhesion.rs `model_z_offset_mm`). -/
def raftModelZOffset (airGap : Int) (_bed : Int) : Int := 750 + airGap

theorem raft_model_offset_composition (airGap bed : Int) :
    raftModelZOffset airGap bed
      = raftZSurf bed - bed + airGap := by
  unfold raftModelZOffset raftZSurf raftZIface raftZBase
  omega

/-- Empty contour set: no raft, no offset (adhesion.rs early return). -/
def raftEmptyContours (n : Nat) : Bool := decide (n = 0)

theorem raft_empty_no_beads (n : Nat) (h : n = 0) :
    raftEmptyContours n = true := by
  unfold raftEmptyContours
  simp [h]

/-- Executable pins (CLAIM-302): 10×10 mm square at [0,10000]² µm, margin 5000
    ⇒ bbox [−5000, 15000]. Base start −4600 count 8; interface start −4750
    count 20; surface start −4800 count 53; z stack 300/550/750; model offset
    900 with the default 150 µm air gap. -/
theorem raft_tier_pins :
    raftLineCount (-5000) 15000 400 2500 = 8
    ∧ raftLineCount (-5000) 15000 250 1000 = 20
    ∧ raftLineCount (-5000) 15000 200 380 = 53
    ∧ raftZBase 0 = 300
    ∧ raftZIface 0 = 550
    ∧ raftZSurf 0 = 750
    ∧ raftModelZOffset 150 0 = 900
    ∧ raftSerpentineDir 0 = 1
    ∧ raftSerpentineDir 1 = -1
    ∧ raftLinePos (-5000) 400 2500 7 = 12900
    ∧ raftLinePos (-5000) 250 1000 19 = 14250
    ∧ raftLinePos (-5000) 200 380 52 = 14960 := by
  decide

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

/-! ## 5. Mouse-ear deflection (CLAIM-303)

Models adhesion.rs `collect_mouse_ear_centers` + the `generate_brim` radial
deflection. A sharp convex corner (unit-edge cross > 0.05, dot < 0.35 —
milli-units: > 50, < 350) gets an ear center at `corner + neckDist · bisector`
(`neckDist = r + neckGap = 4.15 mm` from `CoolingFinPass::ad5m_default`).
A brim vertex with `|p−c|² < r²` (r from `AdhesionConfig` — a second,
independent radius source) is moved radially to distance `R = r + offset`:
`t = c + (p−c)·R/d` with `d = |p−c|`.
-/

/-- Sharp convex corner predicate on milli-scaled unit-edge invariants
    (adhesion.rs: `cross > 0.05 ∧ dot < 0.35`). -/
def earCorner (crossM dotM : Int) : Bool := decide (crossM > 50 ∧ dotM < 350)

theorem ear_corner_pins :
    earCorner 1000 0 = true      -- 90° turn: cross = 1, dot = 0
    ∧ earCorner 40 0 = false     -- cross below threshold
    ∧ earCorner 1000 400 = false -- dot above threshold (shallow turn)
    ∧ earCorner 0 (-500) = false -- reflex (non-convex) turn
    ∧ earCorner 51 349 = true := by
  decide

/-- Deflection trigger: strict inequality — a vertex exactly ON the safe
    circle is NOT deflected (adhesion.rs `d2 < safe_r2`). -/
def earDeflects (d2 r2 : Int) : Bool := decide (d2 < r2)

theorem ear_deflect_pins :
    earDeflects 1484 1600 = true   -- loop-0 corner vertex: 3.8524² < 4²
    ∧ earDeflects 1600 1600 = false -- exact boundary: not deflected
    ∧ earDeflects 1601 1600 = false
    ∧ earDeflects 7089 10000 = true := by
  decide

-- Core-only 4-term commutation (no Mathlib `Int.mul_mul_mul_comm`):
--    a·b·(c·d) = a·c·(b·d)
theorem mul4 (a b c d : Int) : a * b * (c * d) = a * c * (b * d) := by
  rw [Int.mul_assoc, ← Int.mul_assoc b c d, Int.mul_comm b c, Int.mul_assoc c b d,
      ← Int.mul_assoc]

/-- Radial deflection: move `p` to distance `R` from the ear center `c`
    along the `p−c` ray. Exact rational form; callers guarantee the
    divisibility hypotheses (true whenever `d²` is a perfect square, e.g.
    the 3-4-5 pin below). -/
def deflectPt (px py cx cy d R : Int) : Int × Int :=
  (cx + (px - cx) * R / d, cy + (py - cy) * R / d)

/-- The deflected point lands exactly on the target radius: given
    `|p−c|² = d²`, `0 < d`, and the exactness divisibilities, the deflected
    point satisfies `|t−c|² = R²`. Core-only algebra (`mul4` +
    `Int.ediv_mul_cancel` + `Int.eq_of_mul_eq_mul_right`). -/
theorem deflect_lands_on_target_radius
    (px py cx cy d R : Int) (hd : 0 < d)
    (hp : (px - cx) * (px - cx) + (py - cy) * (py - cy) = d * d)
    (hdx : d ∣ (px - cx) * R) (hdy : d ∣ (py - cy) * R) :
    ((deflectPt px py cx cy d R).1 - cx) * ((deflectPt px py cx cy d R).1 - cx)
      + ((deflectPt px py cx cy d R).2 - cy) * ((deflectPt px py cx cy d R).2 - cy)
      = R * R := by
  show ((cx + (px - cx) * R / d - cx) * (cx + (px - cx) * R / d - cx)
      + (cy + (py - cy) * R / d - cy) * (cy + (py - cy) * R / d - cy)) = R * R
  have r1 : cx + (px - cx) * R / d - cx = (px - cx) * R / d := by omega
  have r2 : cy + (py - cy) * R / d - cy = (py - cy) * R / d := by omega
  rw [r1, r2]
  -- per-axis exactness: (t−c)·d = (p−c)·R
  have h1 : ((px - cx) * R / d) * d = (px - cx) * R := Int.ediv_mul_cancel hdx
  have h2 : ((py - cy) * R / d) * d = (py - cy) * R := Int.ediv_mul_cancel hdy
  -- squaring identity per axis: (t−c)² · d² = (p−c)² · R²
  have s1 : ((px - cx) * R / d) * ((px - cx) * R / d) * (d * d)
      = (px - cx) * (px - cx) * (R * R) := by
    have e1 : ((px - cx) * R / d) * ((px - cx) * R / d) * (d * d)
        = ((px - cx) * R / d) * d * (((px - cx) * R / d) * d) :=
      mul4 _ _ _ _
    rw [e1, h1]
    exact mul4 _ _ _ _
  have s2 : ((py - cy) * R / d) * ((py - cy) * R / d) * (d * d)
      = (py - cy) * (py - cy) * (R * R) := by
    have e1 : ((py - cy) * R / d) * ((py - cy) * R / d) * (d * d)
        = ((py - cy) * R / d) * d * (((py - cy) * R / d) * d) :=
      mul4 _ _ _ _
    rw [e1, h2]
    exact mul4 _ _ _ _
  -- sum and cancel d² (nonzero since d > 0)
  have sum : (((px - cx) * R / d) * ((px - cx) * R / d)
      + ((py - cy) * R / d) * ((py - cy) * R / d)) * (d * d)
      = (d * d) * (R * R) := by
    rw [Int.add_mul, s1, s2, ← Int.add_mul, hp]
  have hd2 : d * d ≠ 0 := by
    intro h
    rw [Int.mul_eq_zero] at h
    omega
  rw [Int.mul_comm (d * d) (R * R)] at sum
  exact Int.eq_of_mul_eq_mul_right hd2 sum

/-- Executable pin: 3-4-5 triangle deflected from radius 5 to radius 10 →
    exact point (6, 8). -/
theorem deflect_pin_345 :
    deflectPt 3 4 0 0 5 10 = (6, 8) := by
  decide

/-- Bisector at a 90° CCW corner: the sum of the two outward edge normals
    (adhesion.rs `n1 + n2` before normalization) — for the (0,0) corner of an
    axis-aligned square with incoming edge −y and outgoing +x, both normals
    point (−1, 0) and (0, −1), sum (−1, −1): the outward diagonal. -/
def earBisectorSum (n1 n2 : Int × Int) : Int × Int :=
  (n1.1 + n2.1, n1.2 + n2.2)

theorem ear_bisector_pin_90deg :
    earBisectorSum (-1, 0) (0, -1) = (-1, -1) := by
  decide

end TesseraSliceSpec
