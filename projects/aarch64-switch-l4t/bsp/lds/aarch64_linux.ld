OUTPUT_ARCH("aarch64")
ENTRY(_switch_head)

PHDRS {
    text PT_LOAD FLAGS(5);
    trampoline PT_LOAD FLAGS(7);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
}

SECTIONS {
    /*
     * The kernel's virtual address. U-Boot loads the Image at 0x80200000; the
     * entry moves it to a 2 MiB boundary if it is not at one, and maps it here.
     */
    . = 0xffffffff80000000;
    __KERNEL_SPACE_START = .;
    .head : {
        KEEP(*(.head.text.switch_header))
        KEEP(*(.head.text.switch_entry))
        *(.head.text.entry .head.text.entry.*)
    } :text
    .init : { *(.init .init.*) } :text
    .text : { *(.text .text.*) } :text
    . = ALIGN(0x1000);
    .trampoline : {
        __TRAMPOLINE_START = .;
        *(.trampoline .trampoline.*)
        . = ALIGN(0x1000);
        __TRAMPOLINE_END = .;
    } :trampoline
    . = ALIGN(0x1000);
    .rodata : { *(.rodata .rodata.*) } :rodata
    . = ALIGN(8);
    .initcall : {
        __INITCALL_START = .;
        __INITCALL_EARLY_START = .;
        KEEP(*(.initcall.early))
        __INITCALL_EARLY_END = .;
        __INITCALL_DRIVER_START = .;
        KEEP(*(.initcall.driver))
        __INITCALL_DRIVER_END = .;
        __INITCALL_LATE_START = .;
        KEEP(*(.initcall.late))
        __INITCALL_END = .;
    } :rodata
    .scarlet_ksyms : {
        __SCARLET_KSYMS_START = .;
        KEEP(*(.scarlet_ksyms))
        __SCARLET_KSYMS_END = .;
    } :rodata
    .lsm_symbols : { KEEP(*(.lsm_symbols)) } :rodata
    . = ALIGN(0x1000);
    .data : { *(.data .data.*) } :data
    .bss (NOLOAD) : {
        __BSS_START = .;
        *(.bss .bss.* COMMON)
        . = ALIGN(0x1000);
        __BSS_END = .;
    } :data
    .fdt_reserved (NOLOAD) : {
        __FDT_RESERVED_START = .;
        . += 2M;
        __FDT_RESERVED_END = .;
    } :data
    /* Page tables the entry uses before it clears .bss. */
    .boot_stub_tables (NOLOAD) : ALIGN(0x1000) { *(.boot_stub_tables) } :data
    __KERNEL_SPACE_END = .;
    __KERNEL_IMAGE_SIZE = __KERNEL_SPACE_END - __KERNEL_SPACE_START;
    ASSERT(_switch_head == __KERNEL_SPACE_START, "Image header must be first")
    ASSERT(__IMAGE_MOVE_END <= __KERNEL_SPACE_START + 0x1000, "The code that moves the image must be in its first page")
    /* From the load address to the DTB buffer at 0x8d000000, with the room for
     * the move. */
    ASSERT(__KERNEL_IMAGE_SIZE + 0x200000 < 0x8d000000 - 0x80200000, "Kernel overlaps the L4T DTB buffer")
    /DISCARD/ : {
        *(.head.text.header)
        *(.eh_frame*)
        *(.note .note.*)
        *(.interp)
    }
}
