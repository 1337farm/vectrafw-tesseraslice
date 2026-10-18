/* Linker script for Nations Tech N32G455VEL7 Mainboard MCU Application Slot */
/* Flashforge AD5M Mainboard: 40 KB Bootloader (0x0800_0000..0x0800_A000) */
/* Application Flash: 0x0800_A000 .. 0x0808_0000 (472 KB) */
/* SRAM: 0x2000_0000 .. 0x2002_4000 (144 KB) */

MEMORY
{
  FLASH (rx)  : ORIGIN = 0x0800A000, LENGTH = 472K
  RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 144K
}

ENTRY(Reset_Handler);

/* Stack top at the very end of 144 KB SRAM (0x2002_4000) */
_stack_start = ORIGIN(RAM) + LENGTH(RAM);

SECTIONS
{
  .vector_table ORIGIN(FLASH) :
  {
    KEEP(*(.vector_table));
    . = ALIGN(4);
  } > FLASH

  .text :
  {
    . = ALIGN(4);
    *(.text .text.*);
    . = ALIGN(4);
  } > FLASH

  .rodata :
  {
    . = ALIGN(4);
    *(.rodata .rodata.*);
    . = ALIGN(4);
  } > FLASH

  __sidata = LOADADDR(.data);

  .data :
  {
    . = ALIGN(4);
    __sdata = .;
    *(.data .data.*);
    . = ALIGN(4);
    __edata = .;
  } > RAM AT > FLASH

  .bss (NOLOAD) :
  {
    . = ALIGN(4);
    __sbss = .;
    *(.bss .bss.*);
    *(COMMON);
    . = ALIGN(4);
    __ebss = .;
  } > RAM

  .uninit (NOLOAD) :
  {
    . = ALIGN(4);
    *(.uninit .uninit.*);
    . = ALIGN(4);
  } > RAM

  /DISCARD/ :
  {
    *(.ARM.exidx .ARM.exidx.*);
  }
}
