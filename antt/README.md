# TesseraSlice Formal Verification Suite (AnTT)

Cartesian cubical dependent-type formal specifications and mechanized proofs for
`vectrafw-tesseraslice`, migrated from Lean 4 (`lean/` and `slicer_verify/`) to
**AnTT** (Anthropic Type Theory) and extended with Pass 40–60 optimization
invariants.

## Modules (`antt/src/`)

- **`Lib.antt`** — Root module exporting all 34 verification modules.
- **`SlicerVertexPools.antt`** — Passes 100–107c best-fit vertex pool selection, cap bounds (`1024` / `4096`), `cap >= 16` recycle guard against `Bridge::` pool pollution, `clip_bead_if_changed_into` footprint accounting, stack-allocated lookahead bounds (`STACK_CAP = 8`), and slab/arena `Range<u32>` invariants.
- **`SlicerShaderContracts.antt`** — `SweptVertexHot` (16 B) + `SweptVertexCold` (24 B) = 40 B split layout conservation, 60% hot-shadow bandwidth reduction, active-weight branch-guard soundness, dual-lobe LTC shared-setup savings, 6-step GTAO projection hoist, and `0.004 mm` `SUBDIV_EPS_MM` precision gate.
- **`SlicerLayerWindow.antt`** — `LayerCoverageIndex` CSR band-offset invariants, sliding lookahead window reuse, `CLAMP_TOL_MM` (`410 µm`) tolerance chain, bottom-zone short-circuit soundness, and Passes 44–107c `WorkOp` allocation ledger.
- **`SlicerOptimizations.antt`** — Pass 40–60 verified optimization invariants:
  - 128-byte `WorkOp` clock-free dominance partial order (reflexive, transitive, antisymmetric)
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

## Testing

`crates/vectra-cli/tests/antt_contract_bridge.rs` (`cargo test -p vectra-cli --test antt_contract_bridge`) gates the suite without needing the AnTT toolchain:

- every `.antt` module file is exported from `Lib.antt`, and vice versa
- no `sorry`/`admit`/`axiom`/hole (`{! … !}`) markers in the sources
- the `SlicerExport.antt` container constants equal the `tessera-export` constants and record sizes (drift alarm — editing one side only fails here)
- the `SlicerLowMem.antt` budget constants equal the `tessera-slicer`/`vectra-cli` constants
- the `ContractDump.antt` pins equal the Rust values

When an `antt` binary is available (`ANTT_BIN` or `PATH`), the same test also runs `antt check --no-cache antt/src` (exit 0, no error/warning/info diagnostics) and `antt report --no-cache antt/src` (verdict exactly `accepted`, `trust.clean` true); otherwise it skips with a loud message, mirroring `lean_contract_bridge.rs`.
