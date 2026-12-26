/-!
# SlicerExport — `.vir` Container & Packet Record Formalization (TesseraSlice)

Models **both** coexisting container formats of
`tessera-export/src/vir_container.rs` (CLAIM-295 repair: the previous single
model chimera'd the stream format's header/entry sizes and section order with
`VirWriter`'s former raw records and footer, matching neither end-to-end).

After the VPB2 (`e47abae`) / VPB3 (`1955fe2`) codec waves, the indexed
format's per-layer blocks are **variable-length** columnar-compressed
(VPB3): a 16-byte header, 27 word-mode bytes, then data-dependent payload.
The exact total size is therefore data-dependent and cannot be pinned by a
simple formula; the model pins the **fixed overhead** (header + layer table
+ per-block header+word-modes + footer) and the structural constants instead.

1. **Indexed format** (`VirWriter` — the CLI export path,
   `vectra-cli/src/lib.rs`): 24-byte header (`"VIRC"` magic, version u16,
   codec 1, layer count u32, packet count u32, header CRC32C), then a per-layer
   table of 32-byte entries, then one VPB3 block per nonempty layer (16-byte
   header + 27 word-mode bytes + variable payload), then an 8-byte `"VEND"`
   footer with the container CRC.
2. **Stream format** (`VirStreamContainerWriter`): 64-byte header
   (`VirFileHeader64`, includes the `layer_index_offset` field), then 128-byte
   cache-aligned segment packets (`VirSegmentPacket128`), then a 64-byte layer
   index table (`VirLayerIndexEntry64`); no footer.

Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Fixed record sizes (pinned by tests in vir_container.rs) -/

/-- 108-byte raw serialized `VectraIrQuinticSplinePacket` payload (the
    uncompressed reference size; VPB3 compresses below this):
    6+6+6 f32 coeffs (72) + 4 f32 area (16) + u32 ticks (4) + 2×f32 (8)
    + u8 fan + u8 role + u16 flags (4) + u32 crc = 108. -/
def VIR_PACKET_PAYLOAD_SIZE : Nat := 108

/-- 16-byte VPB3 block header: magic `"VPB3"`, packet count, payload length,
    payload CRC32C. -/
def VIR_PACKET_BLOCK_HEADER_SIZE : Nat := 16

/-- VPB3 word count: 27 32-bit words per packet (26 data words + 1 CRC word,
    the CRC word is always `OMITTED_CRC` and never stored). -/
def VIR_VPB3_WORD_COUNT : Nat := 27

/-- VPB3 per-block fixed overhead: 16-byte header + 27 word-mode bytes.
    The variable payload follows these 43 bytes. -/
def VPB3_BLOCK_OVERHEAD : Nat :=
  VIR_PACKET_BLOCK_HEADER_SIZE + VIR_VPB3_WORD_COUNT

/-- Indexed format (`VirWriter`): 24-byte container header. -/
def VIR_INDEXED_HEADER_SIZE : Nat := 24

/-- Indexed format (`VirWriter`): 32-byte per-layer offset-table entry. -/
def VIR_INDEXED_LAYER_ENTRY_SIZE : Nat := 32

/-- Indexed format (`VirWriter`): 8-byte `"VEND"` footer with container CRC. -/
def VIR_FOOTER_SIZE : Nat := 8

/-- Stream format (`VirStreamContainerWriter`): 64-byte header with
    `layer_index_offset`. -/
def VIR_STREAM_HEADER_SIZE : Nat := 64

/-- Stream format: 128-byte cache-aligned segment packet. -/
def VIR_STREAM_PACKET_SIZE : Nat := 128

/-- Stream format: 64-byte layer index entry. -/
def VIR_STREAM_LAYER_ENTRY_SIZE : Nat := 64

/-! ## 2. Indexed format layout (`VirWriter`: header → layer table → VPB3 → footer) -/

/-- Indexed format: the layer table sits immediately after the 24-byte header. -/
def layerTableOffsetIndexed (layers : Nat) : Nat :=
  VIR_INDEXED_HEADER_SIZE + layers * VIR_INDEXED_LAYER_ENTRY_SIZE

/-- Indexed format: the packet area starts after header + layer table. -/
def packetAreaOffsetIndexed (layers : Nat) : Nat :=
  layerTableOffsetIndexed layers

/-- Indexed format **fixed overhead** (VPB3): header + layer table +
    per-nonempty-block (16-byte header + 27 word-mode bytes) + footer.
    The actual container size is this overhead plus the variable VPB3 payload
    data (which is data-dependent and compressed below the raw
    `packets * VIR_PACKET_PAYLOAD_SIZE` bound). -/
def containerSizeIndexedOverhead (layers nonemptyLayers : Nat) : Nat :=
  VIR_INDEXED_HEADER_SIZE + layers * VIR_INDEXED_LAYER_ENTRY_SIZE
    + nonemptyLayers * VPB3_BLOCK_OVERHEAD + VIR_FOOTER_SIZE

/-- The VPB3 minimum payload per block (all 26 data words in `CONST_WORD`
    mode = 4 bytes each; CRC word omitted): 26 * 4 = 104 bytes. -/
def VPB3_MIN_PAYLOAD_PER_BLOCK : Nat := 26 * 4

/-- Minimum possible indexed container size for VPB3: fixed overhead plus
    the minimum payload for each nonempty block. -/
def containerSizeIndexedMin (layers nonemptyLayers : Nat) : Nat :=
  containerSizeIndexedOverhead layers nonemptyLayers
    + nonemptyLayers * VPB3_MIN_PAYLOAD_PER_BLOCK

/-- The VPB1-equivalent size (raw 108-byte payloads + 16-byte block headers)
    is an upper bound: VPB3 compression never exceeds it. -/
def containerSizeIndexedVpb1Equivalent (layers packets nonemptyLayers : Nat) : Nat :=
  VIR_INDEXED_HEADER_SIZE + layers * VIR_INDEXED_LAYER_ENTRY_SIZE
    + packets * VIR_PACKET_PAYLOAD_SIZE
    + nonemptyLayers * VIR_PACKET_BLOCK_HEADER_SIZE + VIR_FOOTER_SIZE

/-- Indexed-format overhead computed with checked (non-wrapping) arithmetic
    (CLI-01 hardening). -/
def containerSizeIndexedOverheadChecked (layers nonemptyLayers : Nat) : Option Nat :=
  let tableBytes := layers * VIR_INDEXED_LAYER_ENTRY_SIZE
  let blockBytes := nonemptyLayers * VPB3_BLOCK_OVERHEAD
  let header := VIR_INDEXED_HEADER_SIZE
  if header + tableBytes < header then none
  else if header + tableBytes + blockBytes < header + tableBytes then none
  else some (header + tableBytes + blockBytes + VIR_FOOTER_SIZE)

/-- The checked overhead computation never wraps on Nat and matches the layout. -/
theorem container_size_indexed_overhead_consistent (layers nonemptyLayers : Nat) :
    containerSizeIndexedOverheadChecked layers nonemptyLayers =
      some (containerSizeIndexedOverhead layers nonemptyLayers) := by
  unfold containerSizeIndexedOverheadChecked containerSizeIndexedOverhead VPB3_BLOCK_OVERHEAD
  simp

/-- Zero layers is a valid (empty) indexed container: overhead is just
    header + footer. -/
theorem empty_indexed_container_overhead :
    containerSizeIndexedOverheadChecked 0 0 = some (VIR_INDEXED_HEADER_SIZE + VIR_FOOTER_SIZE) := by
  decide

/-- Empty layers contribute their table entries but no VPB3 block overhead. -/
theorem empty_layer_has_no_packet_block :
    containerSizeIndexedOverheadChecked 2 0 = some (24 + 2 * 32 + 8) := by
  decide

/-! ## 3. Stream format layout (header → packets → layer index table, no footer) -/

/-- Stream format: the layer index table starts at the header's
    `layer_index_offset` field value. -/
def layerIndexOffsetStream (packets : Nat) : Nat :=
  VIR_STREAM_HEADER_SIZE + packets * VIR_STREAM_PACKET_SIZE

/-- Stream format total size: header + packet stream + layer index table. -/
def containerSizeStream (layers packets : Nat) : Nat :=
  VIR_STREAM_HEADER_SIZE + packets * VIR_STREAM_PACKET_SIZE
    + layers * VIR_STREAM_LAYER_ENTRY_SIZE

/-! ## 4. Magic & version gates -/

def VIR_MAGIC : Nat := 0x43524956  -- "VIRC" little-endian

/-- A reader accepts only magic "VIRC" and version 1. -/
def acceptHeader (magic version : Nat) : Bool :=
  decide (magic = VIR_MAGIC ∧ version = 1)

theorem wrong_magic_rejected : acceptHeader (VIR_MAGIC + 1) 1 = false := by
  decide

theorem wrong_version_rejected : acceptHeader VIR_MAGIC 2 = false := by
  decide

theorem good_header_accepted : acceptHeader VIR_MAGIC 1 = true := by
  decide

/-! ## 5. Pins (executable contract, CLAIM-295) -/

/-- Concrete pins: VPB3 overhead for 2 layers / 2 nonempty blocks, the VPB1
    equivalent upper bound for 2 layers / 3 packets / 2 nonempty, the stream
    format sizes, and the stream layer-index offset for 3 packets. -/
theorem container_size_pins :
    containerSizeIndexedOverhead 2 2 = 182 ∧
      containerSizeIndexedVpb1Equivalent 2 3 2 = 452 ∧
      containerSizeStream 2 3 = 576 ∧ layerIndexOffsetStream 3 = 448 := by
  decide

end TesseraSliceSpec
