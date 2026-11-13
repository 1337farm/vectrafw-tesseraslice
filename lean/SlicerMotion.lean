/-!
# SlicerMotion — Trapezoidal Velocity Profile & Lookahead (TesseraSlice)

Models `vectra-motion/src/lookahead_planner.rs`: a segment of length `s` with
entry speed `v0`, exit speed `v1`, accel limit `a > 0`, and cruise cap `vMax`
follows `v² = v0² + 2·a·Δs`. Provable invariants: distance needed to stop from
speed `v` is `v² / (2a)`; entry speed into a segment never exceeds the speed
reachable over the distance; speeds stay within `[0, vMax]`. Pure Lean 4 core
(fixed-point: speeds/accels in 1000× units to stay in Int).
-/

namespace TesseraSliceSpec

/-! ## 1. Kinematic core: v² = v0² + 2·a·d  (all quantities ×1000 fixed point) -/

/-- Speed² after travelling distance `d` at accel `a` from `v0` (fixed point). -/
def speedSqAfter (v0 a d : Int) : Int := v0 * v0 + 2 * a * d

/-- Distance needed to decelerate from `v` to 0 at accel `a > 0`: `v² / (2a)`. -/
def stopDist (v a : Int) : Int := (v * v) / (2 * a)

/-- `v² = v0² + 2ad` is exactly the energy relation; stopping distance is
    monotone in `v` for `a > 0`. -/
theorem stopDist_monotone (v w a : Int) (_ha : a > 0) (hvw : 0 ≤ v ∧ v ≤ w) :
    stopDist v a ≤ stopDist w a := by
  unfold stopDist
  have h1 : v * v ≤ w * w := by
    have h2 : v * v ≤ v * w := Int.mul_le_mul_of_nonneg_left hvw.2 hvw.1
    have h3 : v * w ≤ w * w := Int.mul_le_mul_of_nonneg_right hvw.2 (by omega)
    omega
  exact Int.ediv_le_ediv (by omega) h1

/-- Stopping budget rounded **up** to the next integer distance:
    `(v² + 2a − 1) / (2a)`. As a *required* budget this is the safe rounding
    direction — the floored `stopDist` can under-cover the kinetic energy
    `v²` by up to `2a − 1` fixed-point units. -/
def stopDistCeil (v a : Int) : Int := (v * v + 2 * a - 1) / (2 * a)

/-- Safety direction: the ceiling budget always covers the kinetic energy
    `v²` — reserving `stopDistCeil v a` of distance is always enough to
    decelerate from `v` to 0 at accel `a > 0`. -/
theorem stopDistCeil_covers_energy (v a : Int) (ha : 0 < a) :
    v * v ≤ stopDistCeil v a * (2 * a) := by
  unfold stopDistCeil
  have hmod : 0 ≤ (v * v + 2 * a - 1) % (2 * a) ∧
      (v * v + 2 * a - 1) % (2 * a) < 2 * a :=
    ⟨Int.emod_nonneg _ (by omega), Int.emod_lt_of_pos _ (by omega)⟩
  have key := Int.emod_add_mul_ediv (v * v + 2 * a - 1) (2 * a)
  generalize hp : (v * v + 2 * a - 1) % (2 * a) = r at hmod key
  generalize hq : (v * v + 2 * a - 1) / (2 * a) = q at key ⊢
  rw [Int.mul_comm q (2 * a)]
  omega

/-- The ceiling budget never reserves less distance than the floored one. -/
theorem stopDist_le_stopDistCeil (v a : Int) (ha : 0 < a) :
    stopDist v a ≤ stopDistCeil v a := by
  unfold stopDist stopDistCeil
  exact Int.ediv_le_ediv (by omega) (by omega : v * v ≤ v * v + 2 * a - 1)

/-- Pin: `v = 3`, `a = 2` — floor budget `9/4 = 2` under-covers the energy `9`
    (`2 \u00b7 4 = 8 < 9`); the ceiling budget `3` covers it (`3 \u00b7 4 = 12 \u2265 9`). -/
theorem stopDist_rounding_pin :
    stopDist 3 2 = 2 ∧ stopDistCeil 3 2 = 3 ∧
      stopDist 3 2 * (2 * 2) < 3 * 3 ∧ 3 * 3 ≤ stopDistCeil 3 2 * (2 * 2) := by
  decide

/-- A segment shorter than the stop distance cannot reach `vMax`. -/
theorem short_segment_caps_speed (v0 s a vMax : Int) (ha : a > 0)
    (hstop : 2 * a * s < vMax * vMax - v0 * v0) :
    speedSqAfter v0 a s < vMax * vMax := by
  unfold speedSqAfter
  omega

/-! ## 2. Lookahead: entry speed limited by what the remaining distance allows -/

/-- Entry speed `vEntry` into a segment of length `s` with exit `vExit` must
    satisfy `vEntry² ≤ vExit² + 2·a·s` (enough room to decelerate to `vExit`). -/
def junctionFeasible (vEntry vExit a s : Int) : Bool :=
  decide (vEntry * vEntry ≤ vExit * vExit + 2 * a * s)

theorem junction_feasible_sound (vEntry vExit a s : Int) (ha : a > 0)
    (h : junctionFeasible vEntry vExit a s = true) :
    vEntry * vEntry ≤ vExit * vExit + 2 * a * s := by
  unfold junctionFeasible at h
  simpa using h

/-- Lookahead chain lemma: energy feasibility composes across consecutive
    segments — if `v1` is reachable from `v0` over distance `s`, and `v2` is
    reachable from `v1` over distance `t`, then `v2` is reachable from `v0`
    over the combined distance `s + t`. This is the invariant the lookahead
    planner relies on when propagating entry-speed limits backward. -/
theorem lookahead_chain_feasible (v0 v1 v2 a s t : Int) (_ha : a > 0)
    (h1 : v1 * v1 ≤ v0 * v0 + 2 * a * s)
    (h2 : v2 * v2 ≤ v1 * v1 + 2 * a * t) :
    v2 * v2 ≤ v0 * v0 + 2 * a * (s + t) := by
  have hab : 2 * a * (s + t) = 2 * a * s + 2 * a * t := Int.mul_add (2 * a) s t
  omega

/-! ## 3. Cruise cap: peak speed never exceeds vMax -/

/-- Peak speed² of the trapezoid over the segment: the smaller of the cruise
    cap squared and the reachable energy `v0² + 2as`. Speeds are compared in
    the squared domain throughout to stay in integer fixed point. -/
def peakSpeedSq (v0 a s vMax : Int) : Int :=
  min (vMax * vMax) (v0 * v0 + 2 * a * s)

/-- The peak speed² never exceeds the cruise cap squared. -/
theorem peakSpeedSq_le_vMax_sq (v0 a s vMax : Int) :
    peakSpeedSq v0 a s vMax ≤ vMax * vMax := by
  unfold peakSpeedSq
  omega

/-- The peak speed² never exceeds the physically reachable energy over the
    segment. -/
theorem peakSpeedSq_le_reachable (v0 a s vMax : Int) :
    peakSpeedSq v0 a s vMax ≤ speedSqAfter v0 a s := by
  unfold peakSpeedSq speedSqAfter
  omega

/-! ## 4. Concrete pins (fixed point ×1000): v0=0, a=4000, s=2000 -> v²=16e6 -> v=4000 -/
theorem motion_pin : speedSqAfter 0 4000 2000 = 16000000 := by
  decide

theorem stop_pin : stopDist 4000 4000 = 2000 := by
  decide

end TesseraSliceSpec
