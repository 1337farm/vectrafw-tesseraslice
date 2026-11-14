/-!
# SlicerGcode — G-code Program Invariant Formalization (TesseraSlice)

Models the invariants of a well-formed `.gcode` program as consumed by the
`vectra-layer-viz` `load_gcode` parser (`crates/vectra-layer-viz/src/model.rs`):
a text file with a header, one `;LAYER_CHANGE` + `;Z:` marker per layer with
strictly increasing Z, and `G1` moves whose extrusion `E` is non-decreasing
(absolute mode, G90/M82). Note: no `.gcode` *writer* exists in the workspace —
the parser is the only counterpart; it creates layers on Z change (the marker
lines themselves are ignored) and does not retain E values. Pure Lean 4 core.
-/ 

namespace TesseraSliceSpec

/-! ## 1. G-code lines -/

inductive GLine where
  | comment : String → GLine
  | layerMark : Int → GLine                        -- ;LAYER_CHANGE / ;Z:<z>
  | move : Int → Int → Int → Int → Int → GLine      -- G1 X Y Z E F
  | other : String → GLine
  deriving Repr

def lineZ (l : GLine) : Option Int :=
  match l with
  | .layerMark z => some z
  | _ => none

def lineE (l : GLine) : Option Int :=
  match l with
  | .move _ _ _ e _ => some e
  | _ => none

/-- The Z-marks extracted from a program are exactly the layer-mark lines. -/
theorem filterMap_lineZ_count (lines : List GLine) :
    (lines.filterMap lineZ).length =
      lines.countP (fun l => match l with | .layerMark _ => true | _ => false) := by
  induction lines with
  | nil => rfl
  | cons l t ih =>
    simp [List.filterMap_cons, List.countP_cons]
    cases l <;> simp [lineZ] <;> omega

/-! ## 2. Layer Z strictly increasing -/

/-- Consecutive Z marks strictly increase. -/
def zStrictlyIncreasing (zs : List Int) : Bool :=
  match zs with
  | [] => true
  | [_] => true
  | a :: b :: rest => decide (a < b) && zStrictlyIncreasing (b :: rest)

/-- Strictly increasing consecutive marks ⟹ the whole list is sorted `<`. -/
theorem zStrictlyIncreasing_sorted (zs : List Int) (h : zStrictlyIncreasing zs = true) :
    zs.Pairwise (· < ·) := by
  induction zs with
  | nil => exact List.Pairwise.nil
  | cons a t ih =>
    cases t with
    | nil =>
      exact List.Pairwise.cons (fun x hx => by simp at hx) List.Pairwise.nil
    | cons b t2 =>
      simp [zStrictlyIncreasing] at h
      rw [List.pairwise_cons]
      refine ⟨?_, ih h.2⟩
      intro x hx
      rcases List.mem_cons.mp hx with rfl | hx'
      · exact by simpa using h.1
      · have hs := ih h.2
        have hbx := (List.pairwise_cons.mp hs).1 x hx'
        omega

/-! ## 3. Extrusion E non-decreasing -/

/-- Consecutive E values are non-decreasing. -/
def eNonDecreasing (es : List Int) : Bool :=
  match es with
  | [] => true
  | [_] => true
  | a :: b :: rest => decide (a ≤ b) && eNonDecreasing (b :: rest)

/-- Non-decreasing consecutive E values ⟹ the whole list is sorted `≤`. -/
theorem eNonDecreasing_sorted (es : List Int) (h : eNonDecreasing es = true) :
    es.Pairwise (· ≤ ·) := by
  induction es with
  | nil => exact List.Pairwise.nil
  | cons a t ih =>
    cases t with
    | nil =>
      exact List.Pairwise.cons (fun x hx => by simp at hx) List.Pairwise.nil
    | cons b t2 =>
      simp [eNonDecreasing] at h
      rw [List.pairwise_cons]
      refine ⟨?_, ih h.2⟩
      intro x hx
      rcases List.mem_cons.mp hx with rfl | hx'
      · exact by simpa using h.1
      · have hs := ih h.2
        have hbx := (List.pairwise_cons.mp hs).1 x hx'
        omega

/-! ## 4. Concrete pins -/

/-- Benchy layer marks: 211 layers at 0.23 mm (23 hundredths) are strictly
    increasing. -/
theorem gcode_layer_pin : zStrictlyIncreasing ((List.range 211).map (fun (i : Nat) => (i : Int) * 23)) = true := by
  decide

/-- A monotone E sequence stays sorted. -/
theorem gcode_e_pin : eNonDecreasing [0, 5, 5, 12, 40] = true := by
  decide

/-! ## 5. Bridge pins (reproducible by the real `load_gcode` parser) -/

/-- The bridge program's Z marks (3 layers at 0.2 mm steps, µm-scaled) are
    strictly increasing — and the real parser returns exactly these layers. -/
theorem gcode_z_pin_cube : zStrictlyIncreasing [200, 400, 600] = true := by
  decide

/-- Duplicate Z marks are malformed (the parser silently merges such layers —
    documented tolerance; the invariant flags the program). -/
theorem gcode_z_pin_dup : zStrictlyIncreasing [200, 400, 400] = false := by
  decide

/-- The bridge program's cumulative-E sequence (+50 µm per move, absolute
    mode) is non-decreasing. The parser does not retain E values, so this
    pins the generator contract the well-formed program must satisfy. -/
theorem gcode_e_pin_bridge :
    eNonDecreasing [50, 100, 150, 200, 250, 300, 350, 400, 450, 500, 550, 600] = true := by
  decide

/-- A decreasing E sequence is rejected by the invariant. -/
theorem gcode_e_pin_decreasing : eNonDecreasing [12, 5] = false := by
  decide

end TesseraSliceSpec
