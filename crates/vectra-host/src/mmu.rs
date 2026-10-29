//! ARMv7 VMSA Short-Descriptor L1 Page Table & Uncached DMA Carve-Out (`mmu.rs`).
//!
//! Configures the 4,096-entry ($1\text{ MB}$ section) L1 Translation Table:
//! - Default 4 GB address space: Mapped as Device Memory (`ATTR_DEVICE`: `TEX=000, C=0, B=1`).
//! - `0x4000_0000 .. 0x47E0_0000` (126 MB DDR3): Mapped as Normal Memory, Inner/Outer
//!   Write-Back Write-Allocate, Shareable (`ATTR_NORMAL_WBWA`: `TEX=001, C=1, B=1, S=1`).
//! - `0x47E0_0000 .. 0x4800_0000` (Top 2 MB DDR3): Carved out as Uncached Device Coherent
//!   Memory (`ATTR_DEVICE`) for EMAC, USB EHCI, SMHC2 eMMC, DE2.0 framebuffers, and UART DMA rings.

pub const SECTION_TYPE: u32 = 0b10;
pub const BUFFERABLE: u32 = 1 << 2; // B=1
pub const CACHEABLE: u32 = 1 << 3; // C=1
pub const DOMAIN_0: u32 = 0 << 5;
pub const AP_RW_ALL: u32 = 0b011 << 10;
pub const TEX_001: u32 = 1 << 12;
pub const SHAREABLE: u32 = 1 << 16;

/// Device Memory (`nGnRE`): `TEX=000, C=0, B=1`, Shareable, Read/Write (`0x0001_0C06`).
pub const ATTR_DEVICE: u32 = SECTION_TYPE | BUFFERABLE | AP_RW_ALL | DOMAIN_0 | SHAREABLE;

/// Normal Memory Write-Back Write-Allocate (`WBWA`): `TEX=001, C=1, B=1`, Shareable (`0x0001_1C0E`).
pub const ATTR_NORMAL_WBWA: u32 =
    SECTION_TYPE | CACHEABLE | BUFFERABLE | AP_RW_ALL | DOMAIN_0 | SHAREABLE | TEX_001;

/// Populates a 4,096-entry ARMv7 VMSA Short-Descriptor L1 Translation Table with the
/// audited 126 MB Cached WBWA + 2 MB Uncached DMA Carve-Out layout.
pub fn populate_l1_page_table(table: &mut [u32; 4096]) {
    // 1. Default all 4096 1-MB sections across the 4 GB space to Uncached Device Memory (nGnRE)
    for (i, entry) in table.iter_mut().enumerate() {
        *entry = ((i as u32) << 20) | ATTR_DEVICE;
    }

    // 2. Map 126 MB DDR3 (0x4000_0000 .. 0x47E0_0000, MB indices 0x400..0x47E) as Cached Normal WBWA
    for (mb, entry) in table.iter_mut().enumerate().take(0x47E).skip(0x400) {
        *entry = ((mb as u32) << 20) | ATTR_NORMAL_WBWA;
    }

    // 3. Carve-out top 2 MB DDR3 (0x47E0_0000 .. 0x4800_0000, MB indices 0x47E..0x480) as Uncached Device Memory
    for (mb, entry) in table.iter_mut().enumerate().take(0x480).skip(0x47E) {
        *entry = ((mb as u32) << 20) | ATTR_DEVICE;
    }
}

/// Initializes the ARMv7-A MMU, invalidates TLBs/I-Cache/Branch Predictor, sets `TTBR0`,
/// and enables MMU, D-Cache, I-Cache, and Branch Prediction in `SCTLR`.
///
/// # Safety
/// Must be called on ARMv7-A Cortex-A7 silicon with a 16-KB aligned `l1_table`.
pub unsafe fn init_mmu(l1_table: &mut [u32; 4096]) {
    populate_l1_page_table(l1_table);
    let _tbl_ptr = l1_table.as_ptr() as usize as u32;

    #[cfg(target_arch = "arm")]
    {
        core::arch::asm!(
            "mcr p15, 0, {zero}, c8, c7, 0", // Invalidate TLB
            "mcr p15, 0, {zero}, c7, c5, 0", // Invalidate I-Cache
            "mcr p15, 0, {zero}, c7, c5, 6", // Invalidate Branch Predictor
            "dsb",
            "isb",
            "mcr p15, 0, {tbl}, c2, c0, 0",  // Set TTBR0
            "mov {val}, #0x01",
            "mcr p15, 0, {val}, c3, c0, 0",  // Set DACR (Domain 0 Client Mode)
            "mrc p15, 0, {val}, c1, c0, 0",  // Read SCTLR
            "orr {val}, {val}, #0x0001",     // Enable MMU (Bit 0)
            "orr {val}, {val}, #0x0004",     // Enable D-Cache (Bit 2)
            "orr {val}, {val}, #0x0800",     // Enable Branch Prediction (Bit 11)
            "orr {val}, {val}, #0x1000",     // Enable I-Cache (Bit 12)
            "mcr p15, 0, {val}, c1, c0, 0",  // Write SCTLR
            "dsb",
            "isb",
            zero = in(reg) 0u32,
            tbl = in(reg) _tbl_ptr,
            val = out(reg) _,
        );
    }
}
