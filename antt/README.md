# TesseraSlice Formal Verification Suite (AnTT)

Cartesian cubical dependent-type formal specifications and mechanized proofs for
`vectrafw-tesseraslice`, migrated from Lean 4 (`lean/` and `slicer_verify/`) to
**AnTT** (Anthropic Type Theory) and extended with Pass 40–60 optimization
invariants.

## Modules (`antt/src/`)

- **`Lib.antt`** — Root module exporting all 27 verification modules.
- **`SlicerOptimizations.antt`** — Pass 40–60 verified optimization invariants:
  - 96-byte `WorkOp` clock-free dominance partial order (reflexive, transitive, antisymmetric)
  - In-place CSR prefix-sum total conservation
  - Lazy `g100` fallback equivalence
  - In-place bowtie compaction write-behind-read safety (`w ≤ i`)
  - Zero-alloc hairpin scan length preservation
  - Ring-cached `LayerCoverageIndex` parity invariance
  - Flat `(key, phase, seq)` CSR schedule monotonicity
  - `SpatialCellGrid` `touched_slots` reset purity
  - `UnitRange` flip involution & scarf in-place splice length (`n + 2 * steps - 1`)
- **`TesseraSliceSpec.antt`** — Core slicer specification (27 mechanized theorems
  covering ray-cast commutation, AABB filtering, brick stacking, Bolzano clipping,
  quintic spline clamping, even-odd parity, island-major schedule, medial-axis
  coverage, 2-opt order-lock soundness, and curvature-bounded feedrate).
- **`SlicerVerify{Basic,PrecisionGate,TravelMoves,WallOffset}.antt`** — Migrated
  from `slicer_verify/SlicerVerify/*.lean`, including the unconditional `0.004 mm`
  (4 µm < 12.5 µm AD5M 1/16 microstep) precision gate.
- **`Slicer{Adaptive,Adhesion,Bridging,Export,FuzzySkin,Gcode,Infill,Ironing,Layers,LowMem,Motion,RowPadding,Safety,Spline,Stitch,Supports,Sweep,Travel,VariableWidth,WallWinding}.antt`** & **`ContractDump.antt`** — Full 1-to-1 migration of all 22 `lean/*.lean` modules.

## Checking

With `antt` built from `anthropics/rattle` (`cargo build --release -p antt`):

```bash
antt check --no-cache antt/src
```

Zero holes (`?`), zero `sorry`/`admit`, zero `axiom`.
