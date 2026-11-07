namespace SlicerVerify

-- A 2D point in millimeters
structure Pt2 where
  x : Float
  y : Float

-- Axis-aligned bounding box in millimeters
structure BBox where
  min_x : Float
  max_x : Float
  min_y : Float
  max_y : Float
  min_z : Float
  max_z : Float

-- A spline sample point (centre-line sample from a VIR packet)
structure SamplePt where
  x : Float
  y : Float
  z : Float

-- Tolerance for centre-line precision gate: 0.2 mm numerical + 0.21 mm half-bead
def centre_line_tol_mm : Float := 0.41

-- Wall width used by the slicer (outer wall)
def outer_wall_width_mm : Float := 0.42

-- Half-bead clearance
def bead_half_width_mm : Float := 0.21

-- Numerical tolerance
def numerical_tol_mm : Float := 0.2

-- Check if a 2D point is inside a bbox XY (with centre-line tolerance)
def pt_in_bbox_xy (p : Pt2) (b : BBox) : Bool :=
  p.x >= b.min_x - centre_line_tol_mm &&
  p.x <= b.max_x + centre_line_tol_mm &&
  p.y >= b.min_y - centre_line_tol_mm &&
  p.y <= b.max_y + centre_line_tol_mm

-- Check if a 3D sample point satisfies the centre-line precision gate (XY containment)
def sample_centre_line_in_bbox (p : SamplePt) (b : BBox) : Bool :=
  pt_in_bbox_xy {x := p.x, y := p.y} b

end SlicerVerify
