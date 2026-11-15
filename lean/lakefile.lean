import Lake
open Lake DSL

package tessera_slice_spec where
  -- Package configuration options

@[default_target]
lean_lib TesseraSliceSpec where
  srcDir := "."
  roots := #[`TesseraSliceSpec, `SlicerLayers, `SlicerSpline, `SlicerInfill, `SlicerSupports, `SlicerAdhesion, `SlicerExport, `SlicerAdaptive, `SlicerIroning, `SlicerSafety, `SlicerTravel, `SlicerVariableWidth, `SlicerFuzzySkin, `SlicerGcode, `SlicerMotion, `SlicerWallWinding, `SlicerBridging, `SlicerStitch, `SlicerLowMem, `SlicerRowPadding]

-- CLAIM-301: compiled contract-pin dump. `lean --run` re-interprets the whole
-- dump (~5.4s) on every bridge test run; the native exe prints the identical
-- pins in milliseconds. `@[default_target]` so plain `lake build` produces it.
@[default_target]
lean_exe contractdump where
  root := `ContractDump
