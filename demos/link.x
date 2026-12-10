ENTRY(_start)

MEMORY {
  ROM   (rx)  : ORIGIN = 0x08000000, LENGTH = 16M
  EWRAM (rwx) : ORIGIN = 0x02000000, LENGTH = 256K
  IWRAM (rwx) : ORIGIN = 0x03000000, LENGTH = 31K
}

SECTIONS {
  .text ORIGIN(ROM) : {
    KEEP(*(.header))
    KEEP(*(.boot))
    *(.text .text.*)
    *(.rodata .rodata.*)
    . = ALIGN(4);
  } > ROM

  __sidata = LOADADDR(.data);
  .data : ALIGN(4) {
    __sdata = .;
    *(.iwram .iwram.*)
    *(.data .data.*)
    . = ALIGN(4);
    __edata = .;
  } > IWRAM AT > ROM

  .bss (NOLOAD) : ALIGN(4) {
    __sbss = .;
    *(.bss .bss.* COMMON)
    . = ALIGN(4);
    __ebss = .;
  } > EWRAM

  /DISCARD/ : { *(.ARM.exidx*) *(.note*) *(.comment*) }
}
