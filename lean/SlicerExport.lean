/-!
# SlicerExport — `.vir` Container & Packet Record Formalization (TesseraSlice)

Models `tessera-export/src/vir_container.rs` / `vectra-core/src/vectra_ir.rs`:
the container is a 64-byte header (`"VIRC"` magic, version, layer count, packet
count, layer-table offset, CRC32C), a packet area of `packet_count` 132-byte
records (108-byte quintic payload + 24-byte padding), a layer index table of
`layer_count` 64-byte entries, and a `"VEND"` footer with container CRC.
Pure Lean 4 core.
-/

namespace TesseraSliceSpec

/-! ## 1. Fixed record sizes (pinned by tests in vir_container.rs) -/

/-- 108-byte serialized `VectraIrQuinticSplinePacket` payload:
    6+6+6 f32 coeffs (72) + 4 f32 area (16) + u32 ticks (4) + 2×f32 (8)
    + u8 fan + u8 role + u16 flags (4) + u32 crc = 108. -/
def VIR_PACKET_PAYLOAD_SIZE : Nat := 108

/-- 132-byte record slot = 108-byte payload + 24 bytes zero padding. -/
def VIR_PACKET_RECORD_SIZE : Nat := 132

/-- 64-byte layer index entry. -/
def VIR_LAYER_ENTRY_SIZE : Nat := 64

/-- 64-byte container header. -/
def VIR_HEADER_SIZE : Nat := 64

theorem payload_fits_record : VIR_PACKET_PAYLOAD_SIZE + 24 = VIR_PACKET_RECORD_SIZE := by
  decide

theorem record_is_payload_plus_pad :
    VIR_PACKET_RECORD_SIZE = VIR_PACKET_PAYLOAD_SIZE + (VIR_PACKET_RECORD_SIZE - VIR_PACKET_PAYLOAD_SIZE) := by
  decide

/-! ## 2. Container layout & bounds (CLI-01 hardening) -/

/-- Total container size for `layers` layer entries and `packets` packet
    records, with the layer table at `layerTableOffset` — computed with
    checked (non-wrapping) arithmetic (CLI-01 hardening). -/
def containerSizeChecked (layerTableOffset layers packets : Nat) : Option Nat :=
  let tableBytes := layers * VIR_LAYER_ENTRY_SIZE
  let packetBytes := packets * VIR_PACKET_RECORD_SIZE
  if layerTableOffset + tableBytes < layerTableOffset then none
  else some (VIR_HEADER_SIZE + packetBytes + tableBytes + 8)

/-- Layer-table offset for a well-formed container: right after the packet area. -/
def layerTableOffset (packets : Nat) : Nat := VIR_HEADER_SIZE + packets * VIR_PACKET_RECORD_SIZE

/-- Total container size: header + packet records + layer table + footer. -/
def containerSize (layers packets : Nat) : Nat :=
  VIR_HEADER_SIZE + packets * VIR_PACKET_RECORD_SIZE + layers * VIR_LAYER_ENTRY_SIZE + 8

/-- The checked size computation never wraps on Nat and matches the layout
    when the table sits right after the packet area. -/
theorem container_size_consistent (layers packets : Nat) :
    containerSizeChecked (layerTableOffset packets) layers packets = some (containerSize layers packets) := by
  unfold containerSizeChecked layerTableOffset containerSize
  simp

/-- Zero layers / zero packets is a valid (empty) container. -/
theorem empty_container_size : containerSizeChecked 0 0 0 = some (VIR_HEADER_SIZE + 8) := by
  decide

/-- Benchy pin: 211 layers × 64 B table + 76 840 packets × 132 B records. -/
theorem benchy_container_layout :
    containerSizeChecked (layerTableOffset 76840) 211 76840 =
      some (64 + 76840 * 132 + 211 * 64 + 8) := by
  decide

/-! ## 3. Magic & version gates -/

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

end TesseraSliceSpec
