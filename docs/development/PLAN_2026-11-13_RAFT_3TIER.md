# CLAIM-302 — Raft 3-tier model restatement + executable bridge pins

## Unfinished-item provenance

CLAIM-297 recorded a "raft = 3-tier (documented gap)": the Lean `SlicerAdhesion`
raft model was membership-only (`raftLayer l := l < raftLayers`), while the real
`AdhesionPass::generate_raft` (adhesion.rs:347) is a concrete 3-tier serpentine
lattice. This claim closes the gap. (Also recorded: the CLAIM-296 gcode fixture
finding is already resolved — the bridge generates its own well-formed program;
the viz-local `cube_gcode()` zigzag-E fixture is fine for its non-enforcing
parser. Ledger note only, no code change.)

## Real model (adhesion.rs `generate_raft`, ground truth)

Bounding box of all contours expanded by `raft_margin_mm` (default 5.0). Then:

| tier | lines along | start (µm) | spacing | width | height | z |
|---|---|---|---|---|---|---|
| Base | X | min_y + w/2 | 2500 | 800 | 300 | bed + 300 |
| Interface | Y | min_x + w/2 | 1000 | 500 | 250 | z_base + 250 |
| Surface | X | min_y + w/2 | 380 | 400 | 200 | z_iface + 200 |

- Lattice: `start + i·spacing` **while ≤ max** (INCLUSIVE upper bound — unlike
  ironing's strict `<`; count = ⌊(max − start)/spacing⌋ + 1 when max ≥ start).
- Serpentine: direction flips every line (even i → min→max, odd i → max→min).
- `model_z_offset = 0.30 + 0.25 + 0.20 + raft_air_gap_mm` (default 0.15 → 0.90).
- Empty contours → no beads, offset 0.

## Lean restatement (lean/SlicerAdhesion.lean §3)

Int µm fixed point, matching the skirt/brim conventions. New defs:
`raftBaseW/H/Spacing`, `raftIfaceW/H/Spacing`, `raftSurfW/H/Spacing`,
`raftLinePos minC half spacing i = minC + half + i·spacing`,
`raftLineCount minC maxC half spacing` (inclusive-bound formula via `Int.ediv`),
`raftZBase/ZIface/ZSurf bed`, `raftModelZOffset airGap bed = 750 + airGap` (bed=0
for the offset), `raftSerpentineDir i` (+1/−1; separate def from ironing's to
keep modules independent).

Theorems: lines strictly increasing; lines within span (pos i < count →
pos ≤ max, via `Int.ediv_lt_iff_lt_mul` + `Int.ediv_mul_le`); count formula
correctness (last line ≤ max < hypothetical next); z-stack composition;
model-offset pins; serpentine alternation; empty-contour zero.

Pins (Lean, into ContractDump): 10×10 mm square at [0,10000]², margin 5000 →
bbox [−5000,15000]:
- base: start −4600, count ⌊19600/2500⌋+1 = 8
- interface: start −4750, count ⌊19750/1000⌋+1 = 20
- surface: start −4800, count ⌊19800/380⌋+1 = 53
- z 300/550/750; modelZOffset 750+150 = 900; serpentine +1/−1.

## Bridge (crates/vectra-cli/tests/lean_contract_bridge.rs)

New `raft_pins(&pins)` stitch: real `AdhesionPass` with default config
(`raft_margin_mm` 5.0, `raft_air_gap_mm` 0.15), square contour
`PolygonContour2D` (0,0)→(10,10) mm, `generate_raft(&[square], 0.0)`:
- tier counts 8/20/53 by role_tag;
- z means 0.30/0.55/0.75 (1e-9);
- model offset == 0.90 (1e-9);
- first base line +x, second −x (serpentine);
- per-tier width/height (800/300, 500/250, 400/200 µm);
- empty contours → (0 beads, 0.0).

## Guards

- No changes to `adhesion.rs` (read-only ground truth; the model MATCHES the
  real generator — this is a restatement, not a bug fix).
- Golden regen via the compiled `contractdump` exe (byte-identical to `--run`).
- All gates: lake build, golden diff, bridge debug+release, formal 5/5,
  suite 6/6.
