// SPDX-License-Identifier: GPL-2.0-only
//! Minimal Tegra210 MC SMMU address space for one 32-bit DMA client.
//!
//! Register layout and bitfields follow Linux drivers/iommu/tegra-smmu.c and
//! drivers/memory/tegra/tegra210.c. On Switch, bl31 owns MC_SMMU_CONFIG,
//! ASID_SECURITY and TRANSLATION_ENABLE (they read as all ones from the
//! non-secure kernel) and leaves translation globally enabled; each SWGROUP's
//! ASID register then selects bypass or an address space. PTB_ASID/PTB_DATA,
//! the flush registers and the SWGROUP ASID registers are non-secure.
//!
//! The space is a fixed linear window: IOVA = PA - DRAM_BASE, covering all
//! 4 GiB of DRAM with 4 KiB pages. That gives the client exactly the reach it
//! had in physical bypass, but through 32-bit addresses, so buffers anywhere
//! in DRAM work. Tables are built once and never change, so no per-buffer
//! map/unmap or TLB maintenance is needed after attach.

use crate::runtime::Mmio;
use core::sync::atomic::{AtomicBool, Ordering};
use scarlet::{mem::page::ContiguousPages, vm::vmem::MemoryAttribute};

pub const DRAM_BASE: u64 = 0x8000_0000;
pub const DRAM_END: u64 = 0x1_8000_0000;

const TLB_FLUSH: usize = 0x30;
const PTC_FLUSH: usize = 0x34;
const PTB_ASID: usize = 0x1c;
const PTB_DATA: usize = 0x20;
const TLB_FLUSH_ASID_MATCH: u32 = 1 << 31;
const PTC_FLUSH_ALL: u32 = 0;
const ASID_ENABLE: u32 = 1 << 31;
const ASID_MASK: u32 = 0x7f;
const READABLE: u32 = 1 << 31;
const WRITABLE: u32 = 1 << 30;
const NONSECURE: u32 = 1 << 29;
const PDE_NEXT: u32 = 1 << 28;
const NUM_PDE: usize = 1024;
const NUM_PTE: usize = 1024;

/// One linear address space, kept for the rest of the boot once attached.
pub struct LinearSpace {
    asid: u32,
    _pd: ContiguousPages,
    _pts: ContiguousPages,
}

fn entry(pages: &mut ContiguousPages, index: usize, value: u32) {
    // SAFETY: index is bounded by the allocation's page count * 1024 by callers.
    unsafe { (pages.as_vaddr() as *mut u32).add(index).write_volatile(value) };
}

impl LinearSpace {
    /// Build page tables mapping all DRAM at IOVA = PA - DRAM_BASE.
    pub fn new(mc: Mmio, asid: u32) -> Result<Self, &'static str> {
        if asid == 0 || asid > ASID_MASK {
            return Err("SMMU ASID out of range");
        }
        let mut pd = ContiguousPages::new(1).ok_or("SMMU page directory allocation failed")?;
        let mut pts =
            ContiguousPages::new(NUM_PDE).ok_or("SMMU page table allocation failed")?;
        let pts_base = pts.as_paddr();
        if pd.as_paddr() >= DRAM_END || pts_base + (NUM_PDE * 4096) as u64 > DRAM_END {
            return Err("SMMU tables outside DRAM");
        }
        for pde in 0..NUM_PDE {
            let table = pts_base + (pde * 4096) as u64;
            entry(&mut pd, pde, (table >> 12) as u32 | READABLE | WRITABLE | NONSECURE | PDE_NEXT);
            for pte in 0..NUM_PTE {
                let pa = DRAM_BASE + (((pde * NUM_PTE + pte) as u64) << 12);
                entry(&mut pts, pde * NUM_PTE + pte, (pa >> 12) as u32 | READABLE | WRITABLE | NONSECURE);
            }
        }
        // The SMMU walks DRAM, not the CPU cache: retagging to NC cleans and
        // invalidates the written tables to the point of coherency.
        pd.retag_memory_attribute(MemoryAttribute::NonCacheable)?;
        pts.retag_memory_attribute(MemoryAttribute::NonCacheable)?;

        let previous = mc.read(PTB_ASID);
        mc.write(PTC_FLUSH, PTC_FLUSH_ALL);
        mc.write(TLB_FLUSH, TLB_FLUSH_ASID_MATCH | (asid << 24));
        mc.write(PTB_ASID, asid);
        let data = (pd.as_paddr() >> 12) as u32 | READABLE | WRITABLE | NONSECURE;
        mc.write(PTB_DATA, data);
        let readback = mc.read(PTB_DATA);
        mc.write(PTB_ASID, previous);
        let _ = mc.read(PTB_ASID); // smmu_flush: drain the posted writes
        if readback != data {
            return Err("SMMU page directory base did not latch");
        }
        scarlet::println!(
            "tegra210-smmu: asid={} pd={:#x} pts={:#x} window={:#x}..{:#x}",
            asid,
            pd.as_paddr(),
            pts_base,
            DRAM_BASE,
            DRAM_END
        );
        Ok(Self {
            asid,
            _pd: pd,
            _pts: pts,
        })
    }

    /// Point a SWGROUP ASID register at this space. The client must be idle
    /// (in reset) so no DMA straddles the switch.
    pub fn attach(&self, mc: Mmio, swgroup_reg: usize) -> Result<(), &'static str> {
        let value = (mc.read(swgroup_reg) & !ASID_MASK) | self.asid | ASID_ENABLE;
        mc.write(swgroup_reg, value);
        mc.write(TLB_FLUSH, TLB_FLUSH_ASID_MATCH | (self.asid << 24));
        mc.write(PTC_FLUSH, PTC_FLUSH_ALL);
        let _ = mc.read(PTB_ASID);
        let readback = mc.read(swgroup_reg);
        if readback != value {
            scarlet::println!(
                "tegra210-smmu: swgroup {:#x} wrote={:#x} readback={:#x}",
                swgroup_reg,
                value,
                readback
            );
            return Err("SMMU SWGROUP ASID did not latch");
        }
        Ok(())
    }
}

static NVDEC_TRANSLATED: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_nvdec_translated() {
    NVDEC_TRANSLATED.store(true, Ordering::Release);
}

/// The bus address NVDEC must use for a physical buffer.
pub fn nvdec_device_address(paddr: u64) -> Result<u64, &'static str> {
    if !NVDEC_TRANSLATED.load(Ordering::Acquire) {
        return if paddr <= u64::from(u32::MAX) {
            Ok(paddr)
        } else {
            Err("NVDEC buffer above 4 GiB without SMMU")
        };
    }
    if !(DRAM_BASE..DRAM_END).contains(&paddr) {
        return Err("NVDEC buffer outside the SMMU DRAM window");
    }
    Ok(paddr - DRAM_BASE)
}
