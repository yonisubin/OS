/* Rux32 kernel linker script.
 *
 * The kernel runs in the higher half: it is linked at virtual 0xC0200000
 * and loaded at physical 0x80200000, where OpenSBI jumps (with the MMU
 * off). `_start` enables a boot page table and jumps to the virtual
 * addresses. Physical RAM is mapped at KERNEL_VBASE + (pa - RAM_PBASE). */
OUTPUT_ARCH(riscv)
ENTRY(__entry_phys)

KERNEL_VBASE = 0xC0000000;
RAM_PBASE = 0x80000000;
PV_OFFSET = KERNEL_VBASE - RAM_PBASE;
KERNEL_START = 0xC0200000;
KERNEL_STACK_SIZE = 64K;

SECTIONS
{
    . = KERNEL_START;
    __kernel_start = .;

    .text : AT(ADDR(.text) - PV_OFFSET) {
        __text_start = .;
        KEEP(*(.text.entry))
        *(.text .text.*)
        . = ALIGN(4K);
        __text_end = .;
    }

    .rodata : AT(ADDR(.rodata) - PV_OFFSET) {
        __rodata_start = .;
        *(.rodata .rodata.*)
        *(.srodata .srodata.*)
        . = ALIGN(4K);
        __rodata_end = .;
    }

    .data : AT(ADDR(.data) - PV_OFFSET) {
        __data_start = .;
        *(.data .data.*)
        *(.sdata .sdata.*)
    }

    . = ALIGN(4K);
    .bss (NOLOAD) : AT(ADDR(.bss) - PV_OFFSET) {
        __bss_start = .;
        *(.sbss .sbss.*)
        *(.bss .bss.*)
        . = ALIGN(16);
        __bss_end = .;
    }

    . = ALIGN(4K);
    /* One unmapped guard page below the boot stack. */
    .stack (NOLOAD) : AT(ADDR(.stack) - PV_OFFSET) {
        __stack_guard = .;
        . += 4K;
        __stack_bottom = .;
        . += KERNEL_STACK_SIZE;
        __stack_top = .;
    }

    . = ALIGN(4K);
    __kernel_end = .;

    __entry_phys = _start - PV_OFFSET;

    /DISCARD/ : {
        *(.eh_frame .eh_frame_hdr)
    }
}
