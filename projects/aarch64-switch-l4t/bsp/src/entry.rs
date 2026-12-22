use core::arch::{asm, naked_asm};
use scarlet_modules::scarlet;
use scarlet::arch::aarch64::boot::linux::{board_image_entry, linux_image_entry};

/// The exception level the firmware entered at, which Scarlet's entry may
/// leave. Initialized data survives the kernel's subsequent BSS clearing.
#[unsafe(link_section = ".data.switch_entry_el")]
static mut SWITCH_ENTRY_EL: usize = 0;

#[unsafe(link_section = ".scarlet_ksyms")]
#[used]
static KSYM_PLACEHOLDER: [u64; 65536] = [0; 65536];

/// arm64 Image header. The flags declare a 4 KiB kernel that may be placed
/// anywhere, and the size includes the 2 MiB in which Scarlet's entry moves
/// the image to a 2 MiB boundary.
#[unsafe(link_section = ".head.text.switch_header")]
#[unsafe(export_name = "_switch_head")]
#[unsafe(naked)]
pub extern "C" fn image_head() -> ! {
    naked_asm!(
        "b {entry}",
        ".word 0",
        ".quad 0x200000",
        ".quad __KERNEL_IMAGE_SIZE + 0x200000",
        ".quad 0xa",
        ".quad 0", ".quad 0", ".quad 0",
        ".word 0x644d5241",
        ".word 0",
        entry = sym image_entry,
    );
}

/// Records the incoming EL and hands over to Scarlet's Linux bootstrap, which
/// moves and maps the image and then enters [`switch_entry`].
///
/// It runs at the physical load address, so it uses only PC-relative
/// addresses. It parks unless the MMU and the data cache are off.
#[unsafe(link_section = ".head.text.switch_entry")]
#[unsafe(naked)]
pub extern "C" fn image_entry() -> ! {
    naked_asm!(
        "msr daifset, #0xf",
        "mrs x1, CurrentEL",
        "lsr x1, x1, #2",
        "cmp x1, #1",
        "b.eq 1f",
        "cmp x1, #2",
        "b.ne 3f",
        "mrs x2, sctlr_el2",
        "b 2f",
        "1:",
        "mrs x2, sctlr_el1",
        "2:",
        "tbnz x2, #0, 3f",
        "tbnz x2, #2, 3f",
        "adrp x2, {entry_el}",
        "add x2, x2, :lo12:{entry_el}",
        "str x1, [x2]",
        // The store bypassed the cache, which is on when this is read.
        "dmb sy",
        "dc ivac, x2",
        "dsb sy",
        "movz x1, #:abs_g3:{rust_entry}",
        "movk x1, #:abs_g2_nc:{rust_entry}",
        "movk x1, #:abs_g1_nc:{rust_entry}",
        "movk x1, #:abs_g0_nc:{rust_entry}",
        "b {scarlet_entry}",
        "3:", "wfe", "b 3b",
        entry_el = sym SWITCH_ENTRY_EL,
        rust_entry = sym switch_entry,
        scarlet_entry = sym board_image_entry,
    );
}

/// Runs at the kernel's virtual address, before Scarlet's own entry.
extern "C" fn switch_entry(dtb_paddr: usize, el2_mode: u64, load_offset: usize) -> ! {
    scarlet::mem::init_bss();
    // SAFETY: only image_entry writes it, before this code runs.
    let entry_el = unsafe { (&raw const SWITCH_ENTRY_EL).read_volatile() };
    if early::report(dtb_paddr, entry_el, load_offset) {
        scarlet_modules::force_link();
        linux_image_entry(dtb_paddr, el2_mode, load_offset);
    }
    loop {
        unsafe {
            asm!("wfe", options(nomem, nostack));
        }
    }
}

/// Use Scarlet's standard PSCI entry without replaying the BSP boot probe.
#[unsafe(export_name = "_entry_ap")]
#[unsafe(naked)]
pub extern "C" fn secondary_entry() -> ! {
    naked_asm!("b {entry}", entry = sym scarlet::arch::aarch64::boot::linux::secondary_image_entry);
}
