/* Allwinner T113-S3 (Dual ARM Cortex-A7, 128 MB SIP DDR3) Bare-Metal Linker Script */
ENTRY(_start)

MEMORY
{
    /* 126 MB Cached Write-Back Write-Allocate Normal Memory (0x4000_0000 .. 0x47E0_0000) */
    DDR3_CACHED_EXEC   (rwx) : ORIGIN = 0x40000000, LENGTH = 4M
    DDR3_CORE_STACKS   (rw)  : ORIGIN = 0x40400000, LENGTH = 256K
    DDR3_MMU_L1_TABLE  (rw)  : ORIGIN = 0x40440000, LENGTH = 16K
    DDR3_SPSC_RING     (rw)  : ORIGIN = 0x40444000, LENGTH = 16K
    DDR3_INGEST_STAGE  (rw)  : ORIGIN = 0x40448000, LENGTH = 77536K
    DDR3_TESSERA_ARENA (rw)  : ORIGIN = 0x45000000, LENGTH = 16M
    DDR3_GENERAL_HEAP  (rw)  : ORIGIN = 0x46000000, LENGTH = 30M

    /* Top 2 MB Uncached Device Coherent DMA Descriptor & Framebuffer Arena (0x47E0_0000 .. 0x4800_0000) */
    DDR3_UNCACHED_DMA  (rw)  : ORIGIN = 0x47E00000, LENGTH = 2M
}

SECTIONS
{
    .vectors 0x40000000 : {
        KEEP(*(.vectors))
    } > DDR3_CACHED_EXEC

    .text : ALIGN(64) {
        KEEP(*(.text.boot))
        *(.text .text.*)
    } > DDR3_CACHED_EXEC

    .rodata : ALIGN(64) {
        *(.rodata .rodata.*)
    } > DDR3_CACHED_EXEC

    .data : ALIGN(64) {
        *(.data .data.*)
    } > DDR3_CACHED_EXEC

    .bss (NOLOAD) : ALIGN(64) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(64);
        __bss_end = .;
    } > DDR3_CACHED_EXEC

    .stacks (NOLOAD) : ALIGN(64) {
        . = ORIGIN(DDR3_CORE_STACKS);
        . += 128K;
        __core0_stack_top = .;
        . += 32K;
        __core0_irq_stack_top = .;
        . += 64K;
        __core1_stack_top = .;
        . += 32K;
        __core1_irq_stack_top = .;
    } > DDR3_CORE_STACKS

    .mmu_table (NOLOAD) : ALIGN(16384) {
        __mmu_l1_table = .;
        . += 16K;
    } > DDR3_MMU_L1_TABLE

    .spsc_ring (NOLOAD) : ALIGN(64) {
        __shared_trajectory_queue = .;
        . += 16K;
    } > DDR3_SPSC_RING

    .uncached_dma (NOLOAD) : ALIGN(4096) {
        __uncached_dma_start = .;
        *(.uncached_dma .uncached_dma.*)
        __uncached_dma_end = .;
    } > DDR3_UNCACHED_DMA
}
