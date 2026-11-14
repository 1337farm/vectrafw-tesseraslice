# PLAN — CLAIM-295: SlicerExport `.vir` model repair (two-format restatement) + bridge round 3

**Status**: CLAIMED
**Date**: 2026-11-13
**Author**: AUTO
**Branch**: `vibe/lean-bridge-round2-1d74d0`

## Finding (bridge round 3 survey — genuine model bug)

`lean/SlicerExport.lean` is a **chimera of two coexisting Rust container formats** in
`tessera-export/src/vir_container.rs` and matches **neither** end-to-end:

| aspect | Lean model | `VirWriter` (CLI export path, `vectra-cli/src/lib.rs:372`) | `VirStreamContainerWriter` |
|---|---|---|---|
| header | 64 B ✓ docstring w/ layer-table offset | **24 B** (16 B fields + CRC32C, no offset field) | 64 B (`VirFileHeader64`, has `layer_index_offset`) |
| layer entry | 64 B | **32 B** | 64 B (`VirLayerIndexEntry64`) |
| packet record | 132 B | **132 B** (108 payload + 24 pad) | **128 B** (`VirSegmentPacket128`) |
| section order | header → packets → table | header → **table → packets** | header → packets → table ✓ |
| footer | 8 B | 8 B (`"VEND"` + CRC) | **none** |
| total | 64 + P·132 + L·64 + 8 | 24 + L·32 + P·132 + 8 | 64 + P·128 + L·64 |

The Lean model took the stream format's header/entry sizes and section order but
`VirWriter`'s 132-byte record and 8-byte footer. No Rust reader/writer produces or
accepts a container of the modeled shape. (No Lean module imports `SlicerExport`;
`lean_formal_verification.rs` pins none of its names — free to restate.)

## Fix — restate `SlicerExport.lean` as two explicit formats

1. **Indexed format** (`VirWriter`, what the CLI ships):
   - `VIR_INDEXED_HEADER_SIZE = 24`, `VIR_INDEXED_LAYER_ENTRY_SIZE = 32`,
     `VIR_PACKET_RECORD_SIZE = 132`, `VIR_PACKET_PAYLOAD_SIZE = 108` (payload+pad
     theorem kept: 108 + 24 = 132), `VIR_FOOTER_SIZE = 8`.
   - `layerTableOffsetIndexed = 24` (table immediately after header);
     `packetAreaOffsetIndexed layers = 24 + layers·32`.
   - `containerSizeIndexed layers packets = 24 + layers·32 + packets·132 + 8`.
   - Benchy pin restated: 211 layers × 32 B + 76 840 packets × 132 B.
2. **Stream format** (`VirStreamContainerWriter`):
   - `VIR_STREAM_HEADER_SIZE = 64`, `VIR_STREAM_PACKET_SIZE = 128`,
     `VIR_STREAM_LAYER_ENTRY_SIZE = 64`, no footer.
   - `layerIndexOffsetStream packets = 64 + packets·128` (the header's
     `layer_index_offset` field — now matches the docstring).
   - `containerSizeStream layers packets = 64 + packets·128 + layers·64`.
3. Keep `acceptHeader`/magic gates (both formats share `"VIRC"`/version 1).

## Bridge round 3 pins (Lean dump + Rust stitches)

- **Export**: `VIR_*` size pins ×7, `containerSizeIndexed 2 3 = 492`,
  `containerSizeStream 2 3 = 576`, `layerIndexOffsetStream 3 = 448`,
  `acceptHeader` ×3.
- **Rust stitches (real calls)**: the `VIR_*` consts from
  `tessera_export::vir_container`; end-to-end `VirWriter::new()` + 2 layers +
  3 packets → `finish().len() == 492`; `VirStreamContainerWriter` same shape →
  `finish().len() == 576` and `header.layer_index_offset == 448`.
- **SlicerSpline**: `quinticEval` ↔ `VectraIrQuinticSplinePacket::eval_position`
  (`horner6`) — real call on a constructed packet with canonical integer
  coefficients at u = 0, 1, 2 (f32-exact); `beadWidth` ↔ the exact flatten
  expression `(pkt.area_poly[0] / h_mm).clamp(0.05, 2.5)`
  (`vectra-layer-viz/src/flatten.rs:70`) — formula mirror, µm-scaled pins incl.
  the 84000/228 → 368 case from flatten's own test.
- **SlicerAdaptive**: `clampHeight` ↔ `.clamp()` semantics (same pattern as the
  `clampVal` pins).

## Verification gates

1. `lake build` — exit 0; `ContractDump` golden regenerated (73 → ~90 pins), diff empty.
2. `cargo test -p vectra-cli --test lean_contract_bridge` — debug + release green.
3. `cargo test -p tessera-slicer --test lean_formal_verification` — 5/5.
4. `cargo test -p tessera-export --lib` — container tests green (unchanged code).

## Non-goals

- No Rust container changes — the Rust side is the ground truth; only the Lean
  model is repaired.
- Gcode/travel/ironing stay unpinned (conventions recorded in CLAIM-293).
