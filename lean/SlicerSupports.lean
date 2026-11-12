/-!
# SlicerSupports — Overhang Support Pillar Formalization (TesseraSlice)

Models `overhang_support.rs`: an overhang triangle whose lowest point is at
`z_min` spawns a sacrificial pillar on every layer below it, down to the bed:
`max_layer = (z_min / h) - 1` (saturating at 0), i.e. pillars occupy layers
`0 .. max_layer` — never the overhang layer itself. Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Support layer range -/

/-- Number of pillar layers under an overhang at height `zMin` (µm),
    layer height `h > 0`: `(zMin / h) - 1`, saturating at 0 (S※LC-04 guard:
    `h ≤ 0` must be rejected upstream, so here `h > 0` is a hypothesis). -/
def supportMaxLayer (zMin h : Int) : Nat :=
  Int.toNat (max ((zMin / h) - 1) 0)

/-- A pillar on layer `l` exists iff `l < max_layer + 1`, i.e. `l ≤ max_layer`. -/
def pillarOnLayer (zMin h : Int) (l : Nat) : Bool :=
  decide ((l : Int) ≤ (supportMaxLayer zMin h : Int))

/-- The overhang layer itself never gets a support pillar. -/
theorem no_pillar_on_overhang_layer (zMin h : Int) (hh : h > 0) :
    pillarOnLayer zMin h (supportMaxLayer zMin h + 1) = false := by
  unfold pillarOnLayer supportMaxLayer
  have hdiv : 0 ≤ zMin / h - 1 ∨ zMin / h - 1 < 0 := by omega
  rcases hdiv with hpos | hneg
  · have : (Int.toNat (zMin / h - 1) : Int) = zMin / h - 1 :=
      Int.toNat_of_nonneg (by omega)
    simp [this]
    omega
  · have h0 : Int.toNat (max (zMin / h - 1) 0) = 0 := by
      rw [Int.toNat_eq_zero]
      omega
    simp [h0]

/-- Pillars start at the bed (layer 0) whenever any exist. -/
theorem pillar_starts_at_bed (zMin h : Int) (hh : h > 0) (hne : supportMaxLayer zMin h > 0) :
    pillarOnLayer zMin h 0 = true := by
  unfold pillarOnLayer
  have h0 : (0 : Int) ≤ (supportMaxLayer zMin h : Int) := by
    have hnn : (0 : Int) ≤ max (zMin / h - 1) 0 := by omega
    have hcast := Int.toNat_of_nonneg hnn
    unfold supportMaxLayer
    omega
  simp [h0]

/-- Monotone: if a pillar exists on layer `l`, it exists on every lower layer. -/
theorem pillar_monotone_downward (zMin h : Int) (l k : Nat) (hkl : k ≤ l)
    (hl0 : pillarOnLayer zMin h l = true) : pillarOnLayer zMin h k = true := by
  unfold pillarOnLayer at hl0 ⊢
  have hl : (l : Int) ≤ (supportMaxLayer zMin h : Int) := by simpa using hl0
  have hk : (k : Int) ≤ (l : Int) := by omega
  simp only [decide_eq_true_eq]
  omega

/-! ## 2. Support only under overhang, never under solid -/

/-- `isOverhang z` marks layers whose cross-section is a down-facing overhang
    (no material below). Supports are emitted only where `isOverhang`. -/
def supportAllowed (isOverhang : Int → Bool) (z : Int) : Bool := isOverhang z

theorem no_support_under_solid (isOverhang : Int → Bool) (z : Int) (h : ¬ isOverhang z) :
    supportAllowed isOverhang z = false := by
  unfold supportAllowed
  simp [h]

/-- Geometric invariant: every pillar layer lies strictly below the
    overhang's own layer index `zMin / h` — a pillar is never emitted on the
    layer that contains the overhang it supports (generalizes the
    `maxLayer + 1` pin above to every existing pillar layer). -/
theorem pillar_below_overhang_layer (zMin h : Int) (hh : h > 0) (hzh : h ≤ zMin)
    (l : Nat) (hl : pillarOnLayer zMin h l = true) :
    (l : Int) < zMin / h := by
  unfold pillarOnLayer at hl
  have hl' : (l : Int) ≤ (supportMaxLayer zMin h : Int) := by simpa using hl
  unfold supportMaxLayer at hl'
  have hge : 1 ≤ zMin / h := by
    have hself : h / h = 1 := Int.ediv_self (Int.ne_of_gt hh)
    have hmono := Int.ediv_le_ediv hh hzh
    omega
  have hcast : (Int.toNat (max (zMin / h - 1) 0) : Int) = max (zMin / h - 1) 0 :=
    Int.toNat_of_nonneg (by omega)
  omega

/-- Pillar-vs-solid collision gate: a pillar may occupy layer `l` only if
    the pillar layer is scheduled (`pillarOnLayer`) **and** the material at
    the pillar's z-span start `l * h` is not solid. -/
def pillarPlacementOK (isSolid : Int → Bool) (zMin h : Int) (l : Nat) : Bool :=
  pillarOnLayer zMin h l && !isSolid ((l : Int) * h)

/-- A pillar admitted by the collision gate never intersects solid material
    at its own z-span. -/
theorem pillar_ok_never_solid (isSolid : Int → Bool) (zMin h : Int) (l : Nat)
    (hok : pillarPlacementOK isSolid zMin h l = true) :
    isSolid ((l : Int) * h) = false := by
  unfold pillarPlacementOK at hok
  simp at hok
  exact hok.2

/-- Pillar layer count is bounded by the model height in layers. -/
theorem support_layers_bounded (zMin zMax h : Int) (hh : h > 0) (hbed : 0 ≤ zMin) (hle : zMin ≤ zMax) :
    (supportMaxLayer zMin h : Int) ≤ zMax / h := by
  unfold supportMaxLayer
  have hdiv : 0 ≤ zMin / h := Int.ediv_nonneg (a := zMin) (b := h) hbed (by omega)
  have hmax : (Int.toNat (max (zMin / h - 1) 0) : Int) = max (zMin / h - 1) 0 :=
    Int.toNat_of_nonneg (by omega)
  rw [hmax]
  have hdivmono : zMin / h ≤ zMax / h := Int.ediv_le_ediv hh hle
  omega

/-- Concrete pin: overhang at z = 5000 µm, h = 228 µm → floor(5000/228) = 21,
    max pillar layer = 21 - 1 = 20 → pillars on layers 0..=20, none on 21. -/
theorem support_pin : supportMaxLayer 5000 228 = 20 ∧
    pillarOnLayer 5000 228 20 = true ∧ pillarOnLayer 5000 228 21 = false := by
  decide

end TesseraSliceSpec
