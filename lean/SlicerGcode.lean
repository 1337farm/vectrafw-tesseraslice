/-!
# SlicerGcode — G-code Export Formalization (TesseraSlice)

Models the `.gcode` writer in `vectra-cli`: a text file with a header, one
`;LAYER_CHANGE` + `;Z:` marker per layer with strictly increasing Z, `G1` moves
whose extrusion `E` is non-decreasing, and a footer. Pure Lean 4 core.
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

end TesseraSliceSpec
