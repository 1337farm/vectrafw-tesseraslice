import SlicerVerify.Basic

namespace SlicerVerify

open Pt2 BBox SamplePt

-- The centre-line precision gate as a computable Bool function
def centre_line_precision_gate_bool (samples : List SamplePt) (mesh_bbox : BBox) : Bool :=
  samples.all (fun p =>
    p.x >= mesh_bbox.min_x - centre_line_tol_mm &&
    p.x <= mesh_bbox.max_x + centre_line_tol_mm &&
    p.y >= mesh_bbox.min_y - centre_line_tol_mm &&
    p.y <= mesh_bbox.max_y + centre_line_tol_mm)

-- Example: empty sample list always passes the gate
theorem empty_samples_pass_gate {mesh_bbox : BBox} :
    centre_line_precision_gate_bool [] mesh_bbox = true := by
  simp [centre_line_precision_gate_bool]

-- Example: single sample inside the bbox passes
theorem single_inside_sample_pass {mesh_bbox : BBox} (p : SamplePt)
    (hpx : p.x >= mesh_bbox.min_x - centre_line_tol_mm)
    (hpx2 : p.x <= mesh_bbox.max_x + centre_line_tol_mm)
    (hpy : p.y >= mesh_bbox.min_y - centre_line_tol_mm)
    (hpy2 : p.y <= mesh_bbox.max_y + centre_line_tol_mm) :
    centre_line_precision_gate_bool [p] mesh_bbox = true := by
  simp [centre_line_precision_gate_bool, hpx, hpx2, hpy, hpy2]

end SlicerVerify
