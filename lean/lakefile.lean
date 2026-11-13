import Lake
open Lake DSL

package tessera_slice_spec where
  -- Package configuration options

@[default_target]
lean_lib TesseraSliceSpec where
  srcDir := "."
  roots := #[`TesseraSliceSpec, `SlicerLayers, `SlicerSpline, `SlicerInfill, `SlicerSupports, `SlicerAdhesion, `SlicerExport, `SlicerAdaptive, `SlicerIroning, `SlicerSafety, `SlicerTravel, `SlicerVariableWidth, `SlicerFuzzySkin, `SlicerGcode, `SlicerMotion, `SlicerWallWinding]
