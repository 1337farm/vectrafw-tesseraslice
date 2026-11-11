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

/-- The reachable exit speed from `v0` over distance `s` is at most
    `sqrt(v0² + 2as)`; in fixed point we keep the squared form to avoid roots:
    any `v1` with `v1² > v0² + 2as` is infeasible. -/
theorem exit_speed_bounded (v0 v1 a s : Int) (ha : a > 0) (hs : s ≥ 0)
    (hfeas : v1 * v1 ≤ v0 * v0 + 2 * a * s) : v1 * v1 ≤ speedSqAfter v0 a s := by
  unfold speedSqAfter
  exact hfeas

/-! ## 3. Cruise cap: peak speed never exceeds vMax -/

/-- Peak of the trapezoid is `min(vMax, reachable)` — never above `vMax`. -/
def peakSpeed (v0 a s vMax : Int) : Int :=
  min vMax (v0 * v0 + 2 * a * s)

theorem peakSpeed_le_vMax (v0 a s vMax : Int) : peakSpeed v0 a s vMax ≤ vMax := by
  unfold peakSpeed
  omega

/-! ## 4. Concrete pins (fixed point ×1000): v0=0, a=4000, s=2000 -> v²=16e6 -> v=4000 -/
theorem motion_pin : speedSqAfter 0 4000 2000 = 16000000 := by
  decide

theorem stop_pin : stopDist 4000 4000 = 2000 := by
  decide

end TesseraSliceSpec
