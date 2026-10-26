#!/usr/bin/env bash
set -euo pipefail

# Bare-metal build script for Vectra microcontrollers:
# - Nations Tech N32G455VEL7 Mainboard Motion MCU (`crates/vectra-mcu-main`, `firmware/mainboard`)
# - Toolhead E-Board Breakout MCU (`crates/vectra-mcu-tool`, `firmware/toolhead`)
# Targets: `thumbv7em-none-eabihf` (ARM Cortex-M4F @ 144 MHz)

echo "=== Vectra Bare-Metal Firmware Build (ARM Cortex-M4F) ==="

# 1. Enable unstable cargo features (-Zbuild-std) on stable toolchain
export RUSTC_BOOTSTRAP=1

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

TARGET="thumbv7em-none-eabihf"
echo "Target architecture: $TARGET"

# 2. Build Core MCU Libraries
echo "--- Building Mainboard Library (N32G455VEL7) ---"
cargo build-mainboard

echo "--- Building Toolhead Library (E-Board MCU) ---"
cargo build-toolhead

# 3. Build Standalone Firmware Binary ELFs
echo "--- Building Mainboard Release Firmware ELF ---"
(cd "$REPO_ROOT/firmware/mainboard" && cargo build --release)

echo "--- Building Toolhead Release Firmware ELF ---"
(cd "$REPO_ROOT/firmware/toolhead" && cargo build --release)

echo "--- Building Host Bare-Metal Release Firmware ELF (armv7a-none-eabihf) ---"
(cd "$REPO_ROOT/firmware/host" && cargo build --release)

# 4. Locate output ELF binaries
HOST_TARGET="armv7a-none-eabihf"
MAIN_ELF="$REPO_ROOT/firmware/mainboard/target/$TARGET/release/mainboard-firmware"
TOOL_ELF="$REPO_ROOT/firmware/toolhead/target/$TARGET/release/toolhead-firmware"
HOST_ELF="$REPO_ROOT/firmware/host/target/$HOST_TARGET/release/host-firmware"
MAIN_BIN="$REPO_ROOT/firmware/mainboard/target/$TARGET/release/mainboard-firmware.bin"
TOOL_BIN="$REPO_ROOT/firmware/toolhead/target/$TARGET/release/toolhead-firmware.bin"
HOST_BIN="$REPO_ROOT/firmware/host/target/$HOST_TARGET/release/host-firmware.bin"

# 5. Locate objcopy tool for raw .bin extraction
OBJCOPY=""
SYSROOT=$(rustc --print sysroot 2>/dev/null || echo "")
SYSROOT_BIN=$(ls "$SYSROOT"/lib/rustlib/*/bin 2>/dev/null || echo "")

for candidate in llvm-objcopy rust-objcopy arm-none-eabi-objcopy objcopy; do
    if command -v "$candidate" >/dev/null 2>&1; then
        OBJCOPY="$candidate"
        break
    elif [ -n "$SYSROOT_BIN" ] && [ -x "$SYSROOT_BIN/$candidate" ]; then
        OBJCOPY="$SYSROOT_BIN/$candidate"
        break
    fi
done

if [ -n "$OBJCOPY" ]; then
    echo "--- Extracting Raw Flash Binary Images using $OBJCOPY ---"
    "$OBJCOPY" -O binary "$MAIN_ELF" "$MAIN_BIN"
    "$OBJCOPY" -O binary "$TOOL_ELF" "$TOOL_BIN"
    "$OBJCOPY" -O binary "$HOST_ELF" "$HOST_BIN"
else
    echo "Notice: External objcopy not found. Using python ELF section extractor..."
    python3 -c "
import struct

def elf_to_bin(elf_path, bin_path):
    with open(elf_path, 'rb') as f:
        data = f.read()
    # Read e_phoff, e_phentsize, e_phnum from 32-bit ELF header
    e_phoff = struct.unpack('<I', data[28:32])[0]
    e_phentsize = struct.unpack('<H', data[42:44])[0]
    e_phnum = struct.unpack('<H', data[44:46])[0]
    segments = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        p_type, p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, p_flags, p_align = struct.unpack('<IIIIIIII', data[off:off+32])
        if p_type == 1 and p_filesz > 0: # PT_LOAD
            segments.append((p_paddr, p_offset, p_filesz))
    segments.sort(key=lambda s: s[0])
    base_addr = segments[0][0]
    total_size = segments[-1][0] + segments[-1][2] - base_addr
    out = bytearray(b'\xFF' * total_size)
    for paddr, offset, filesz in segments:
        out_off = paddr - base_addr
        out[out_off:out_off + filesz] = data[offset:offset + filesz]
    with open(bin_path, 'wb') as f:
        f.write(out)

elf_to_bin('$MAIN_ELF', '$MAIN_BIN')
elf_to_bin('$TOOL_ELF', '$TOOL_BIN')
elf_to_bin('$HOST_ELF', '$HOST_BIN')
"
fi

# Copy release ROM binaries to viewer directory for download/inspection
cp "$MAIN_BIN" "$REPO_ROOT/viewer/mainboard-firmware.bin"
cp "$TOOL_BIN" "$REPO_ROOT/viewer/toolhead-firmware.bin"
cp "$HOST_BIN" "$REPO_ROOT/viewer/host-firmware.bin"

# 6. Verify vector table initial SP and reset vector in flat binaries
echo "--- Validating Flash Vector Tables (First 8 Bytes) ---"
python3 -c "
import struct, sys

def verify_bin(name, path, max_flash_bytes):
    with open(path, 'rb') as f:
        raw = f.read()
    size = len(raw)
    sp, reset = struct.unpack('<II', raw[:8])
    print(f'[{name}]')
    print(f'  Binary size:       {size} bytes ({size / 1024:.2f} KB / {max_flash_bytes / 1024:.0f} KB flash limit: {size * 100.0 / max_flash_bytes:.2f}%)')
    print(f'  Initial SP:        0x{sp:08X} (target: 0x20024000)')
    print(f'  Reset Vector:      0x{reset:08X} (Thumb bit: {reset & 1})')
    
    assert sp == 0x20024000, f'Invalid initial SP: 0x{sp:08X}'
    assert (reset & 1) == 1, f'Reset vector must have Thumb bit set: 0x{reset:08X}'
    assert 0x0800A000 <= (reset & ~1) < 0x08080000, f'Reset handler outside app flash: 0x{reset:08X}'
    assert size <= max_flash_bytes, f'Flash footprint exceeds limit: {size} > {max_flash_bytes}'
    print('  [VERIFIED OK] Vector table & memory bounds valid.')

def verify_armv7a_bin(name, path, max_dram_bytes):
    with open(path, 'rb') as f:
        raw = f.read()
    size = len(raw)
    vecs = struct.unpack('<8I', raw[:32])
    print(f'[{name}]')
    print(f'  Binary size:       {size} bytes ({size / 1024:.2f} KB / {max_dram_bytes / 1024:.0f} KB DRAM exec limit: {size * 100.0 / max_dram_bytes:.2f}%)')
    print(f'  Reset Branch:      0x{vecs[0]:08X} (ARM unconditional branch 0xEA......)')
    print(f'  IRQ Branch:        0x{vecs[6]:08X} (ARM unconditional branch 0xEA......)')
    for idx, instr in enumerate(vecs):
        assert (instr >> 24) == 0xEA, f'Vector {idx} is not an ARM unconditional branch: 0x{instr:08X}'
    assert size <= max_dram_bytes, f'DRAM exec footprint exceeds limit: {size} > {max_dram_bytes}'
    print('  [VERIFIED OK] ARMv7-A exception vector table & memory bounds valid.')

verify_bin('Mainboard Firmware (N32G455)', '$MAIN_BIN', 472 * 1024)
verify_bin('Toolhead Firmware (E-Board)',  '$TOOL_BIN', 472 * 1024)
verify_armv7a_bin('Host Firmware (T113-S3 ARMv7-A)', '$HOST_BIN', 4096 * 1024)
"

# 7. Print section sizes using llvm-size or size if available
if command -v llvm-size >/dev/null 2>&1; then
    echo "--- Section Sizes (llvm-size) ---"
    llvm-size "$MAIN_ELF" "$TOOL_ELF" "$HOST_ELF"
elif command -v size >/dev/null 2>&1; then
    echo "--- Section Sizes (size) ---"
    size "$MAIN_ELF" "$TOOL_ELF" "$HOST_ELF"
fi

echo "=== Bare-Metal Build & Image Generation Complete ==="
