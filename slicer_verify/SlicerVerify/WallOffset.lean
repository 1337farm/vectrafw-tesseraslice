import SlicerVerify.Basic

namespace SlicerVerify

open Pt2 BBox SamplePt

-- The inset distance for ring k (0-indexed) from the outer boundary
def ring_inset_mm (k : Nat) (wall_width : Float) : Float :=
  (k.toFloat + 0.5) * wall_width

#eval ring_inset_mm 0 outer_wall_width_mm
#eval ring_inset_mm 1 outer_wall_width_mm

-- Theorem: ring 0 centreline is exactly bead_half_width_mm inside the boundary
theorem ring_0_inset_is_half_bead :
    ring_inset_mm 0 outer_wall_width_mm = bead_half_width_mm := by sorry

-- Theorem: ring k centreline is (k+0.5) * wall_width inside
theorem ring_k_inset_formula (k : Nat) :
    ring_inset_mm k outer_wall_width_mm = (k.toFloat + 0.5) * outer_wall_width_mm := by
  rfl

end SlicerVerify
