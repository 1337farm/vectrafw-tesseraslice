import SlicerMotion
import SlicerSupports
import SlicerInfill
import SlicerWallWinding
import SlicerLayers
import SlicerSafety
import SlicerFuzzySkin
import SlicerExport
import SlicerSpline
import SlicerAdaptive
import SlicerGcode
import SlicerAdhesion
import SlicerVariableWidth
import SlicerIroning
import SlicerTravel
import SlicerBridging
import SlicerStitch
import TesseraSliceSpec

open TesseraSliceSpec

/-!
# ContractDump — executable Lean↔Rust contract pins (CLAIM-288)

Imports the real spec modules (no copies) and prints one `key=value` line per
pinned contract. `crates/vectra-cli/tests/lean_contract_bridge.rs` runs this
via `lake env lean --run ContractDump.lean`, parses the lines, and asserts the
Rust implementations reproduce every value on the same inputs. Editing any
definition below (or in the imported modules) changes the dump and fails the
Rust comparison — that is the drift alarm.

Regenerate the golden file:
  lake build && lake env lean --run ContractDump.lean > contract_pins.golden.txt
-/
def sampleSolid : Int → Bool := fun s => decide (0 ≤ s ∧ s < 10)

def splinePin : Quintic :=
  { c := fun i => match i with
    | 0 => 3 | 1 => 1 | 2 => 4 | 3 => 1 | 4 => 5 | 5 => 9 | _ => 0 }

def main : IO Unit := do
  -- SlicerMotion: kinematic core (fixed point ×1000)
  IO.println s!"speedSqAfter_0_4000_2000={speedSqAfter 0 4000 2000}"
  IO.println s!"stopDist_4000_4000={stopDist 4000 4000}"
  IO.println s!"stopDist_1000_3000={stopDist 1000 3000}"
  IO.println s!"stopDistCeil_1000_3000={stopDistCeil 1000 3000}"
  IO.println s!"stopDistCeil_4000_4000={stopDistCeil 4000 4000}"
  IO.println s!"peakSpeedSq_0_4000_2000_5000={peakSpeedSq 0 4000 2000 5000}"
  IO.println s!"peakSpeedSq_0_4000_2000_3000={peakSpeedSq 0 4000 2000 3000}"
  IO.println s!"junctionFeasible_4000_0_4000_2000={junctionFeasible 4000 0 4000 2000}"
  IO.println s!"junctionFeasible_4100_0_4000_2000={junctionFeasible 4100 0 4000 2000}"
  IO.println s!"junctionFeasible_4000_0_4000_3000={junctionFeasible 4000 0 4000 3000}"
  IO.println s!"junctionFeasible_5000_0_4000_3000={junctionFeasible 5000 0 4000 3000}"
  -- SlicerSupports: pillar layering
  IO.println s!"supportMaxLayer_5000_228={supportMaxLayer 5000 228}"
  IO.println s!"supportMaxLayer_1000_4000={supportMaxLayer 1000 4000}"
  IO.println s!"pillarOnLayer_5000_228_20={pillarOnLayer 5000 228 20}"
  IO.println s!"pillarOnLayer_5000_228_21={pillarOnLayer 5000 228 21}"
  IO.println s!"pillarPlacementOK_solid6000_10000_2000_3={pillarPlacementOK (fun z => decide (z = 6000)) 10000 2000 3}"
  IO.println s!"pillarPlacementOK_solid6000_10000_2000_2={pillarPlacementOK (fun z => decide (z = 6000)) 10000 2000 2}"
  IO.println s!"pillarPlacementOK_slab6to8_10000_2000_3={pillarPlacementOK (fun z => decide (6000 ≤ z ∧ z < 8000)) 10000 2000 3}"
  IO.println s!"pillarPlacementOK_slab6to8_10000_2000_2={pillarPlacementOK (fun z => decide (6000 ≤ z ∧ z < 8000)) 10000 2000 2}"
  IO.println s!"pillarPlacementOK_slab6to8_10000_2000_4={pillarPlacementOK (fun z => decide (6000 ≤ z ∧ z < 8000)) 10000 2000 4}"
  -- SlicerInfill: scanline even-odd parity and bridge spans
  IO.println s!"insideByParity_0_10_20_30_x-1={insideByParity [0, 10, 20, 30] (-1)}"
  IO.println s!"insideByParity_0_10_20_30_x5={insideByParity [0, 10, 20, 30] 5}"
  IO.println s!"insideByParity_0_10_20_30_x15={insideByParity [0, 10, 20, 30] 15}"
  IO.println s!"insideByParity_0_10_20_30_x25={insideByParity [0, 10, 20, 30] 25}"
  IO.println s!"insideByParity_0_10_20_30_x30={insideByParity [0, 10, 20, 30] 30}"
  IO.println s!"isBridgeSpan_solid0to10_0_20_5={isBridgeSpan sampleSolid 0 20 5}"
  IO.println s!"isBridgeSpan_solid0to10_0_20_10={isBridgeSpan sampleSolid 0 20 10}"
  IO.println s!"isBridgeSpan_solid0to10_0_20_15={isBridgeSpan sampleSolid 0 20 15}"
  IO.println s!"isBridgeSpan_solid0to10_0_20_-1={isBridgeSpan sampleSolid 0 20 (-1)}"
  -- TesseraSliceSpec: clamp, nesting parity, extrusion head, print phases, winding
  IO.println s!"clampVal_5_0_3={clampVal 5 0 3}"
  IO.println s!"clampVal_-2_0_3={clampVal (-2) 0 3}"
  IO.println s!"clampVal_1_0_3={clampVal 1 0 3}"
  IO.println s!"isSolidEvenOdd_1={isSolidEvenOdd 1}"
  IO.println s!"isSolidEvenOdd_2={isSolidEvenOdd 2}"
  IO.println s!"extrusionHead_1000_50={extrusionHead 1000 50}"
  IO.println s!"printOrderPhase_5={printOrderPhase 5}"
  IO.println s!"printOrderPhase_6={printOrderPhase 6}"
  IO.println s!"printOrderPhase_7={printOrderPhase 7}"
  IO.println s!"printOrderPhase_8={printOrderPhase 8}"
  IO.println s!"printOrderPhase_9={printOrderPhase 9}"
  IO.println s!"printOrderPhase_11={printOrderPhase 11}"
  IO.println s!"centripetalAcc_3_5={centripetalAcc 3 5}"
  IO.println s!"ensureWinding_cw_ccw={(ensureWinding ⟨(-32)⟩ true).signedArea}"
  IO.println s!"ensureWinding_ccw_ccw={(ensureWinding ⟨32⟩ true).signedArea}"
  IO.println s!"reverseContour_ccw={(reverseContour ⟨32⟩).signedArea}"
  -- SlicerWallWinding: ring orientation, nesting parity, offset clamp
  IO.println s!"winding_ccwRect_area2={signedArea2 [(0, 0), (4, 0), (4, 4), (0, 4)]}"
  IO.println s!"winding_cwRect_area2={signedArea2 [(0, 0), (0, 4), (4, 4), (4, 0)]}"
  IO.println s!"winding_ccwTri_area2={signedArea2 [(0, 0), (2, 0), (0, 2)]}"
  IO.println s!"winding_ccwRect_isOuter={isOuterContour [(0, 0), (4, 0), (4, 4), (0, 4)]}"
  IO.println s!"winding_ccwRect_isHole={isHoleContour [(0, 0), (4, 0), (4, 4), (0, 4)]}"
  IO.println s!"winding_cwRect_isOuter={isOuterContour [(0, 0), (0, 4), (4, 4), (4, 0)]}"
  IO.println s!"winding_cwRect_isHole={isHoleContour [(0, 0), (0, 4), (4, 4), (4, 0)]}"
  IO.println s!"winding_depth0_isHole={isHoleDepth 0}"
  IO.println s!"winding_depth1_isHole={isHoleDepth 1}"
  IO.println s!"winding_depth2_isHole={isHoleDepth 2}"
  IO.println s!"winding_clampOffset_7={clampOffset 7 1 4}"
  IO.println s!"winding_clampOffset_neg2={clampOffset (-2) 1 4}"
  IO.println s!"winding_clampOffset_3={clampOffset 3 1 4}"
  IO.println s!"winding_reverseCcwRect_area2={signedArea2 ([(0, 0), (4, 0), (4, 4), (0, 4)] : List (Int × Int)).reverse}"
  -- SlicerLayers: layer count and cut planes (integer microns)
  IO.println s!"layerCount_0_4600_228={layerCount 0 4600 228}"
  IO.println s!"layerCount_0_100_400={layerCount 0 100 400}"
  IO.println s!"layerZ_0_228_0={layerZ 0 228 0}"
  IO.println s!"layerZ_0_228_20={layerZ 0 228 20}"
  -- SlicerSafety: FW-04 NaN rejection + AD5M envelope gatekeeper
  IO.println s!"scalarOk_0_220_none={scalarOk 0 220 none}"
  IO.println s!"scalarOk_0_220_some220={scalarOk 0 220 (some 220)}"
  IO.println s!"scalarOk_0_220_some221={scalarOk 0 220 (some 221)}"
  IO.println s!"verifySegment_nan={verifySegment ad5mEnvelope {x0 := some 10, y0 := some 10, z0 := some 0, x1 := none, y1 := some 10, z1 := some 0, hotendC := some 200, bedC := some 60, flow := some 500}}"
  IO.println s!"verifySegment_oob221={verifySegment ad5mEnvelope {x0 := some 221, y0 := some 10, z0 := some 0, x1 := some 20, y1 := some 10, z1 := some 0, hotendC := some 200, bedC := some 60, flow := some 500}}"
  IO.println s!"verifySegment_ok={verifySegment ad5mEnvelope {x0 := some 10, y0 := some 10, z0 := some 0, x1 := some 20, y1 := some 10, z1 := some 0, hotendC := some 200, bedC := some 60, flow := some 500}}"
  -- SlicerFuzzySkin: SLC-08 subdivision guard (min 1, cap 64)
  IO.println s!"subDivCount_2000_500={subDivCount 2000 500}"
  IO.println s!"subDivCount_100000_100={subDivCount 100000 100}"
  IO.println s!"subDivCount_400_500={subDivCount 400 500}"
  IO.println s!"subPoint_0_100_3_4={subPoint 0 100 3 4}"
  -- SlicerExport: .vir container two-format layout (CLAIM-295, VPB3-aware)
  IO.println s!"virIndexedHeaderSize={VIR_INDEXED_HEADER_SIZE}"
  IO.println s!"virIndexedLayerEntrySize={VIR_INDEXED_LAYER_ENTRY_SIZE}"
  IO.println s!"virPacketPayloadSize={VIR_PACKET_PAYLOAD_SIZE}"
  IO.println s!"virPacketBlockHeaderSize={VIR_PACKET_BLOCK_HEADER_SIZE}"
  IO.println s!"virVpb3WordCount={VIR_VPB3_WORD_COUNT}"
  IO.println s!"vpb3BlockOverhead={VPB3_BLOCK_OVERHEAD}"
  IO.println s!"virFooterSize={VIR_FOOTER_SIZE}"
  IO.println s!"virStreamHeaderSize={VIR_STREAM_HEADER_SIZE}"
  IO.println s!"virStreamPacketSize={VIR_STREAM_PACKET_SIZE}"
  IO.println s!"virStreamLayerEntrySize={VIR_STREAM_LAYER_ENTRY_SIZE}"
  IO.println s!"containerSizeIndexedOverhead_2_2={containerSizeIndexedOverhead 2 2}"
  IO.println s!"containerSizeIndexedVpb1Equivalent_2_3_2={containerSizeIndexedVpb1Equivalent 2 3 2}"
  IO.println s!"containerSizeStream_2_3={containerSizeStream 2 3}"
  IO.println s!"layerIndexOffsetStream_3={layerIndexOffsetStream 3}"
  IO.println s!"acceptHeader_good={acceptHeader VIR_MAGIC 1}"
  IO.println s!"acceptHeader_badMagic={acceptHeader (VIR_MAGIC + 1) 1}"
  IO.println s!"acceptHeader_badVersion={acceptHeader VIR_MAGIC 2}"
  -- SlicerSpline: quintic Horner evaluation + bead-width clamp
  IO.println s!"quinticEval_3_1_4_1_5_9_u0={quinticEval splinePin 0}"
  IO.println s!"quinticEval_3_1_4_1_5_9_u1={quinticEval splinePin 1}"
  IO.println s!"quinticEval_3_1_4_1_5_9_u2={quinticEval splinePin 2}"
  IO.println s!"beadWidth_84000_228={beadWidth 84000 228 50 2500}"
  IO.println s!"beadWidth_100000_228={beadWidth 100000 228 50 2500}"
  IO.println s!"beadWidth_1000000_228={beadWidth 1000000 228 50 2500}"
  IO.println s!"beadWidth_1000_228={beadWidth 1000 228 50 2500}"
  -- SlicerAdaptive: adaptive layer-height clamp
  IO.println s!"clampHeight_50_2500_368={clampHeight 50 2500 368}"
  IO.println s!"clampHeight_50_2500_10={clampHeight 50 2500 10}"
  IO.println s!"clampHeight_50_2500_5000={clampHeight 50 2500 5000}"
  -- SlicerGcode: well-formed program invariants (CLAIM-296, load_gcode parser)
  IO.println s!"gcode_z_pin_cube={zStrictlyIncreasing [200, 400, 600]}"
  IO.println s!"gcode_z_pin_dup={zStrictlyIncreasing [200, 400, 400]}"
  IO.println s!"gcode_e_pin_bridge={eNonDecreasing [50, 100, 150, 200, 250, 300, 350, 400, 450, 500, 550, 600]}"
  IO.println s!"gcode_e_pin_decreasing={eNonDecreasing [12, 5]}"
  -- SlicerAdhesion: skirt/brim offsets + print-order phases (CLAIM-297)
  IO.println s!"skirtOffset_4210_420_0={skirtOffset 4210 420 0}"
  IO.println s!"skirtOffset_4210_420_1={skirtOffset 4210 420 1}"
  IO.println s!"skirtOffset_4210_420_2={skirtOffset 4210 420 2}"
  IO.println s!"brimOffset_420_210_0={brimOffset 420 210 0}"
  IO.println s!"brimOffset_420_210_1={brimOffset 420 210 1}"
  IO.println s!"brimOffset_420_210_2={brimOffset 420 210 2}"
  IO.println s!"adhesionPhase_skirt={adhesionPhase 1}"
  IO.println s!"adhesionPhase_raft={adhesionPhase 2}"
  IO.println s!"adhesionPhase_brim={adhesionPhase 3}"
  IO.println s!"adhesionPhase_part={adhesionPhase 5}"
  -- SlicerVariableWidth: thin gate + residual gap + modulate (CLAIM-298)
  IO.println s!"thinRegion_250_650_500={thinRegion 250 650 500}"
  IO.println s!"thinRegion_250_650_499={thinRegion 250 650 499}"
  IO.println s!"thinRegion_250_650_1300={thinRegion 250 650 1300}"
  IO.println s!"thinRegion_250_650_1301={thinRegion 250 650 1301}"
  IO.println s!"thinRegion_250_650_1500={thinRegion 250 650 1500}"
  IO.println s!"residualGap_1200={residualGap 450 250 650 1200}"
  IO.println s!"residualGap_1000={residualGap 450 250 650 1000}"
  IO.println s!"residualGap_1750={residualGap 450 250 650 1750}"
  IO.println s!"residualGap_1400={residualGap 450 250 650 1400}"
  IO.println s!"variableMod_slot1200={modulate { width := 300, wMin := 250, wMax := 650 }}"
  IO.println s!"variableMod_slot2000={modulate { width := 500, wMin := 250, wMax := 650 }}"
  IO.println s!"variableMod_slot2400={modulate { width := 600, wMin := 250, wMax := 650 }}"
  IO.println s!"clampBead_250_650_100={clampBead { width := 400, wMin := 250, wMax := 650 } 100}"
  IO.println s!"clampBead_250_650_800={clampBead { width := 400, wMin := 250, wMax := 650 } 800}"
  IO.println s!"clampBead_250_650_400={clampBead { width := 400, wMin := 250, wMax := 650 } 400}"
  -- SlicerIroning: half-spacing lattice + gates (CLAIM-299)
  IO.println s!"ironingCount_40000_100_50={ironingLineCount 40000 100 50}"
  IO.println s!"ironingCount_10000_100_50={ironingLineCount 10000 100 50}"
  IO.println s!"ironingCount_150_100_50={ironingLineCount 150 100 50}"
  IO.println s!"ironingCount_51_100_50={ironingLineCount 51 100 50}"
  IO.println s!"ironingCount_50_100_50={ironingLineCount 50 100 50}"
  IO.println s!"ironingCount_0_100_50={ironingLineCount 0 100 50}"
  IO.println s!"ironingPos_100_50_0={ironingLinePos 100 50 0}"
  IO.println s!"ironingPos_100_50_3={ironingLinePos 100 50 3}"
  IO.println s!"isTop_0_10={isTopLayer 0 10}"
  IO.println s!"isTop_8_10={isTopLayer 8 10}"
  IO.println s!"isTop_9_10={isTopLayer 9 10}"
  IO.println s!"isTop_0_1={isTopLayer 0 1}"
  IO.println s!"isTop_0_0={isTopLayer 0 0}"
  IO.println s!"serpentine_0={serpentineDir 0}"
  IO.println s!"serpentine_1={serpentineDir 1}"
  IO.println s!"serpentine_2={serpentineDir 2}"
  IO.println s!"ironingBeadHeight_200_10={ironingBeadHeight 200 10}"
  IO.println s!"ironingBudget_20_15={budgetLen 20 15}"
  IO.println s!"ironingKept_300_10={keptCount 300 10}"
  -- SlicerTravel: squared-Euclidean metric + order lock (CLAIM-300)
  IO.println s!"distSq_0_0_3_4={distSq (0, 0) (3, 4)}"
  IO.println s!"distSq_0_0_1_7={distSq (0, 0) (1, 7)}"
  IO.println s!"distSq_0_0_5_0={distSq (0, 0) (5, 0)}"
  IO.println s!"travelPathLen_line={pathLen (0, 0) [(10, 0), (20, 0), (30, 0)]}"
  IO.println s!"travelPathLen_reversed={pathLen (0, 0) [(30, 0), (10, 0), (20, 0)]}"
  IO.println s!"twoOptGain_ac={distSq (0, 0) (1, 0)}"
  IO.println s!"twoOptGain_bd={distSq (100, 0) (101, 0)}"
  IO.println s!"twoOptGain_ab={distSq (0, 0) (100, 0)}"
  IO.println s!"twoOptGain_cd={distSq (1, 0) (101, 0)}"
  IO.println s!"orderLocked_skin={orderLocked ['S', 'k', 'i', 'n', ':', ':', 'M', 'o', 'n']}"
  IO.println s!"orderLocked_perimeter={orderLocked ['P', 'e', 'r', 'i', 'm', 'e', 't', 'e', 'r', ':', ':', 'O', 'u', 't']}"
  IO.println s!"orderLocked_bridge={orderLocked ['B', 'r', 'i', 'd', 'g', 'e', ':', ':', 'S', 'p']}"
  IO.println s!"orderLocked_infill={orderLocked ['I', 'n', 'f', 'i', 'l', 'l', ':', ':', 'G']}"
  IO.println s!"sharesLock_skin_skin={sharesOrderLock skinTag skinTag}"
  IO.println s!"sharesLock_skin_perimeter={sharesOrderLock skinTag perimeterTag}"

  -- SlicerAdhesion: raft 3-tier lattice (CLAIM-302) — 10×10 mm square at
  -- [0,10000]² µm, margin 5000 ⇒ bbox [−5000, 15000].
  IO.println s!"raftBaseW={raftBaseDims.1}"
  IO.println s!"raftBaseH={raftBaseDims.2.1}"
  IO.println s!"raftBaseSpacing={raftBaseDims.2.2}"
  IO.println s!"raftIfaceW={raftIfaceDims.1}"
  IO.println s!"raftIfaceH={raftIfaceDims.2.1}"
  IO.println s!"raftIfaceSpacing={raftIfaceDims.2.2}"
  IO.println s!"raftSurfW={raftSurfDims.1}"
  IO.println s!"raftSurfH={raftSurfDims.2.1}"
  IO.println s!"raftSurfSpacing={raftSurfDims.2.2}"
  IO.println s!"raftBaseCount={raftLineCount (-5000) 15000 400 2500}"
  IO.println s!"raftIfaceCount={raftLineCount (-5000) 15000 250 1000}"
  IO.println s!"raftSurfCount={raftLineCount (-5000) 15000 200 380}"
  IO.println s!"raftZBase={raftZBase 0}"
  IO.println s!"raftZIface={raftZIface 0}"
  IO.println s!"raftZSurf={raftZSurf 0}"
  IO.println s!"raftModelOffset={raftModelZOffset 150 0}"
  IO.println s!"raftSerp0={raftSerpentineDir 0}"
  IO.println s!"raftSerp1={raftSerpentineDir 1}"
  IO.println s!"raftBaseLast={raftLinePos (-5000) 400 2500 7}"
  IO.println s!"raftIfaceLast={raftLinePos (-5000) 250 1000 19}"
  IO.println s!"raftSurfLast={raftLinePos (-5000) 200 380 52}"

  -- SlicerAdhesion: mouse-ear corner + deflection model (CLAIM-303).
  -- Corner predicate on milli-scaled invariants (adhesion.rs cross > 0.05 ∧
  -- dot < 0.35 on unit edges).
  IO.println s!"earCorner_1000_0={earCorner 1000 0}"
  IO.println s!"earCorner_40_0={earCorner 40 0}"
  IO.println s!"earCorner_1000_400={earCorner 1000 400}"
  IO.println s!"earCorner_0_neg500={earCorner 0 (-500)}"
  IO.println s!"earCorner_51_349={earCorner 51 349}"
  -- Deflection trigger: strict d² < r² (boundary vertex untouched).
  IO.println s!"earDeflects_1484_1600={earDeflects 1484 1600}"
  IO.println s!"earDeflects_1600_1600={earDeflects 1600 1600}"
  IO.println s!"earDeflects_1601_1600={earDeflects 1601 1600}"
  IO.println s!"earDeflects_7089_10000={earDeflects 7089 10000}"
  -- Exact radial deflection (3-4-5 → radius 10) and the 90° bisector sum.
  IO.println s!"deflect_345={deflectPt 3 4 0 0 5 10}"
  IO.println s!"earBisector_90={earBisectorSum (-1, 0) (0, -1)}"

  -- SlicerBridging: bridge-scan chord lattice (CLAIM-304). The design-doc Q5
  -- fallback doubles the sample step; the lattice model pins the effective
  -- formulas that `bridging.rs::collect_bridge_spans_indexed` mirrors in f64.
  IO.println s!"chordSampleStep_420={chordSampleStep 420}"
  IO.println s!"chordSampleStep_100={chordSampleStep 100}"
  IO.println s!"chordNumSamples_10000_420={chordNumSamples 10000 420}"
  IO.println s!"chordNumSamples_840_420={chordNumSamples 840 420}"
  IO.println s!"chordNumSamples_100_420={chordNumSamples 100 420}"
  IO.println s!"chordDs_10000_420={chordDs 10000 420}"
  -- SlicerBridging: angle-0 sorted-crossing parity scan (CLAIM-309). The Rust
  -- fast path sorts the per-chord crossing list and answers each sample with a
  -- monotone pointer walk; `parityGt` models the even-odd inside test, `walkLe`
  -- the pointer walk. Pins: parity of the strict-greater count, order
  -- invariance, and walk counts that the Rust merge-walk mirrors.
  IO.println s!"parityGt_514_s0={parityGt [5, 1, 4] 0}"
  IO.println s!"parityGt_514_s2={parityGt [5, 1, 4] 2}"
  IO.println s!"parityGt_sorted_eq_unsorted={parityGt [1, 4, 5] 2 == parityGt [5, 1, 4] 2}"
  IO.println s!"walkLe_1357_s4={walkLe [1, 3, 5, 7] 4}"
  IO.println s!"walkLe_1357_s0={walkLe [1, 3, 5, 7] 0}"
  IO.println s!"walkLe_empty_s9={walkLe ([] : List Int) 9}"
  IO.println s!"walkParity_1357_s5={(([1, 3, 5, 7].length - walkLe [1, 3, 5, 7] 5) % 2 == 1)}"
  -- SlicerStitch: contour-stitching argmin + zero-distance early exit
  -- (CLAIM-310). `argminFold` models the Rust first-strict-min left fold over
  -- the 3×3 grid-cell candidate stream; `argmin_zero_is_final` proves that a
  -- zero-distance best cannot be beaten, licensing the Rust
  -- `best_candidate.map_or(false, |b| b.2 == 0.0)` early exit. `Nat × Int`
  -- tuples have no `ToString`, so dump the components (`.1` idx, `.2` distSq).
  IO.println s!"argminBest_idx_543={(argminFold (9, 9) [(7, 3), (2, 1), (5, 4)]).1}"
  IO.println s!"argminBest_dist_543={(argminFold (9, 9) [(7, 3), (2, 1), (5, 4)]).2}"
  IO.println s!"argminZero_idx_7102454={(argminFold (9, 9) [(7, 1), (2, 0), (5, 4)]).1}"
  IO.println s!"argminZero_dist_7102454={(argminFold (9, 9) [(7, 1), (2, 0), (5, 4)]).2}"
  IO.println s!"argminEmpty_idx={(argminFold (3, 2) ([] : List (Nat × Int))).1}"
  IO.println s!"argminEmpty_dist={(argminFold (3, 2) ([] : List (Nat × Int))).2}"
  IO.println s!"argminTie_idx_73_23={(argminFold (9, 9) [(7, 3), (2, 3)]).1}"
  IO.println s!"argminTie_dist_73_23={(argminFold (9, 9) [(7, 3), (2, 3)]).2}"
  IO.println s!"stitchDistSq_3_4={stitchDistSq 3 4}"
  IO.println s!"stitchDistSq_0_0={stitchDistSq 0 0}"
  IO.println s!"stitchDistSq_neg3_4_nonneg={decide (0 ≤ stitchDistSq (-3) 4)}"
  -- SlicerBridging: general-angle c-band soundness (CLAIM-311). `bandOf`
  -- models the c-band index under the sweep-angle rotation; the Rust
  -- ScanlineCrossingIndex registers each edge in every band its c-span
  -- overlaps and the band-superset lemma (`toggle_band_covered`) guarantees
  -- the per-scanline crossing list is complete. The chord-direction parity
  -- walk is the same strict-greater parity the CLAIM-309 walk computes.
  IO.println s!"bandOf_0_10_15={bandOf 0 10 15}"
  IO.println s!"bandOf_0_10_3={bandOf 0 10 3}"
  IO.println s!"bandOf_0_10_26={bandOf 0 10 26}"
  IO.println s!"bandCovered_3_15_26={decide (bandOf 0 10 3 ≤ bandOf 0 10 15 ∧ bandOf 0 10 15 ≤ bandOf 0 10 26)}"
  IO.println s!"bandOf_5_7_40={bandOf 5 7 40}"
  IO.println s!"chordParity_149_s0={parityGt [1, 4, 9] 0}"
  IO.println s!"chordParity_149_s4={parityGt [1, 4, 9] 4}"
  IO.println s!"chordParity_149_s9={parityGt [1, 4, 9] 9}"
  IO.println s!"chordWalk_149_s4={walkLe [1, 4, 9] 4}"
  IO.println s!"chordWalkParity_149_s0={(([1, 4, 9].length - walkLe [1, 4, 9] 0) % 2 == 1)}"
