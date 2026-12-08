// SPDX-License-Identifier: GPL-2.0-only
//! Private BAR1 address space used before enabling channels or SGFX execution.
//! Formats and ordering follow Linux Nouveau v6.12 vmmgk104/vmmgf100 and
//! Switchroot nvgpu 1ae0167d360287ca78f5a2572f0de42594140312 mm_gk20a,
//! fb_gm20b and bus_gm20b. Tegra's video aperture addresses ordinary DRAM;
//! it does not provide CPU cache coherency. See nvgpu_aperture_mask_raw and
//! the Tegra platform's honors_aperture=false, not the PCI platform defaults.
//! GPU addresses with bit 34 set select Tegra SMMU translation. This private
//! address space only publishes PMM physical backing below that selector.

use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use scarlet::{arch, mem::page::ContiguousPages, time};
use scarlet_driver_tegra210::delay_us;

use crate::fifo::{Fifo, Proof};
use crate::{firmware::Firmware, gr::Gr};

const PAGE: usize = 4096;
const IOMMU_SELECTOR: u64 = 1 << 34;
const VA_A: usize = PAGE;
const VA_B: usize = 2 * PAGE;
// gk20a_mm_levels_64k: PDE index starts at bit 26; the small-page
// index uses bits 25:12 and each PTE occupies eight bytes. Runtime SWS
// and ScarletUI allocations share this serialized channel's address space.
const PDE_SPAN: usize = 1 << 26;
const PTE_TABLE_PAGES: usize = PDE_SPAN / PAGE * 8 / PAGE;
const PDE_COUNT: usize = 16;
pub const VA_LIMIT: u32 = (PDE_COUNT * PDE_SPAN) as u32;
const MC_ELPG_ENABLE: usize = 0x20c;
const ELPG_MEMORY_UNITS: u32 = 0x20100004; // HUB, PFB and XBAR, GM20B hw_mc.
const BAR1_BLOCK: usize = 0x1704;
const BIND_STATUS: usize = 0x1710;
const MMU_CTRL: usize = 0x100c80;
const INVALIDATE_PDB: usize = 0x100cb8;
const INVALIDATE: usize = 0x100cbc;
const FLUSH: usize = 0x70000;
const LTC_INVALIDATE: usize = 0x70004;
const LTC_FLUSH: usize = 0x70010;
// Encodings are field-specific: VIDMEM is 1 in a valid PDE, but 0 in
// PDB/PTE/CCSR/invalidate targets. VOL bypasses LTC for control structures;
// it does not make the CPU's cached direct mapping DMA coherent.
const PDE_VIDEO_VOLATILE: u32 = 1 | 4;
const PDB_VIDEO_VOLATILE_64K: u32 = 4 | (1 << 11);
const PTE_VOLATILE: u32 = 1 << 3;

pub struct Gmmu {
    pub mc_base: usize,
    pub(super) retained: BTreeMap<usize, Arc<crate::executor::Memory>>,
    pub(super) objects: BTreeMap<u64, Arc<crate::executor::Memory>>,
    base: usize,
    bar1: usize,
    directory: ContiguousPages,
    // Each 64-MiB PDE points at its own 16384-entry small-page table.
    // The tables are contiguous here, so a global VA/PAGE index still
    // addresses the correct PTE. Unused PTEs, including VA zero, stay invalid.
    table: ContiguousPages,
    instance: ContiguousPages,
    scratch: ContiguousPages,
    flush: ContiguousPages,
    debug_read: ContiguousPages,
    debug_write: ContiguousPages,
    fifo: Fifo,
    gr: Option<Gr>,
    graphics: Option<crate::graphics::Graphics>,
}

pub(super) fn pages(count: usize) -> Result<ContiguousPages, &'static str> {
    let memory = ContiguousPages::new(count).ok_or("GMMU allocation failed")?;
    if memory
        .as_paddr()
        .checked_add((count * PAGE) as u64)
        .is_none_or(|end| end > IOMMU_SELECTOR)
    {
        return Err("GMMU physical allocation overlaps Tegra IOMMU selector");
    }
    Ok(memory)
}

pub(super) fn pages_aligned(
    count: usize,
    alignment: usize,
) -> Result<ContiguousPages, &'static str> {
    let memory =
        ContiguousPages::new_aligned(count, alignment).ok_or("GMMU aligned allocation failed")?;
    if memory
        .as_paddr()
        .checked_add((count * PAGE) as u64)
        .is_none_or(|end| end > IOMMU_SELECTOR)
    {
        return Err("GMMU aligned allocation overlaps Tegra IOMMU selector");
    }
    Ok(memory)
}

/// Physical extents behind one GPU object, mapped as one contiguous GPU VA
/// range. The GMMU translates every 4 KiB page, so only DC scanout (which
/// has no MMU) needs one physical extent. Linux nvgpu likewise backs GPU
/// buffers with scatter-gather pages. Extents are bounded so a large object
/// never depends on one large free buddy block.
pub(super) struct GpuPages {
    extents: Vec<ContiguousPages>,
    /// Byte offset of each extent inside the object, for offset lookups.
    starts: Vec<usize>,
    bytes: usize,
}

impl GpuPages {
    /// Preferred extent size: one 2 MiB buddy block, as the generic kernel
    /// image backing uses.
    const EXTENT_PAGES: usize = 512;

    /// Allocate `count` pages whose extents all start on `alignment`.
    ///
    /// # Arguments
    ///
    /// * `count` - Non-zero number of 4 KiB pages.
    /// * `alignment` - Power-of-two physical alignment, at least one page.
    ///   Every extent but the last is a multiple of it, so GPU VA and physical
    ///   addresses stay congruent modulo the alignment across extents.
    /// * `contiguous` - Require one physical extent (DC scanout surfaces).
    pub(super) fn allocate(
        count: usize,
        alignment: usize,
        contiguous: bool,
    ) -> Result<Self, &'static str> {
        let alignment = alignment.max(PAGE);
        let unit = alignment / PAGE;
        if count == 0 || !alignment.is_power_of_two() {
            return Err("invalid GMMU allocation geometry");
        }
        let mut pages = Self {
            extents: Vec::new(),
            starts: Vec::new(),
            bytes: 0,
        };
        if contiguous {
            pages.push(pages_aligned(count, alignment)?)?;
            return Ok(pages);
        }
        let maximum = (Self::EXTENT_PAGES / unit).max(1) * unit;
        let mut remaining = count;
        while remaining != 0 {
            let mut extent = remaining.min(maximum);
            let memory = loop {
                match pages_aligned(extent, alignment) {
                    Ok(memory) => break memory,
                    Err(error) if extent <= unit => return Err(error),
                    // Fragmented memory: retry with a smaller buddy block.
                    Err(_) => extent = (extent / 2 / unit).max(1) * unit,
                }
            };
            remaining -= memory.len();
            pages.push(memory)?;
        }
        Ok(pages)
    }

    fn push(&mut self, memory: ContiguousPages) -> Result<(), &'static str> {
        self.extents
            .try_reserve(1)
            .and_then(|()| self.starts.try_reserve(1))
            .map_err(|_| "GMMU extent metadata allocation failed")?;
        self.starts.push(self.bytes);
        self.bytes += memory.len() * PAGE;
        self.extents.push(memory);
        Ok(())
    }

    /// Physical address when the object is one extent, as DC scanout needs.
    pub(super) fn contiguous_paddr(&self) -> Option<u64> {
        match self.extents.as_slice() {
            [only] => Some(only.as_paddr()),
            _ => None,
        }
    }

    pub(super) fn extents(&self) -> &[ContiguousPages] {
        &self.extents
    }

    /// Kernel virtual address of `offset` and the bytes left in its extent.
    pub(super) fn locate(&self, offset: usize) -> Option<(usize, usize)> {
        if offset >= self.bytes {
            return None;
        }
        let index = self.starts.partition_point(|&start| start <= offset) - 1;
        let within = offset - self.starts[index];
        let extent = &self.extents[index];
        Some((extent.as_vaddr() + within, extent.len() * PAGE - within))
    }

    /// Visit the CPU-mapped runs covering `[offset, offset + len)` in order.
    ///
    /// # Arguments
    ///
    /// * `offset` - Byte offset inside the object.
    /// * `len` - Number of bytes; the range must lie inside the object.
    /// * `visit` - Called with each run's kernel virtual address and length.
    pub(super) fn for_each_run(
        &self,
        offset: usize,
        len: usize,
        mut visit: impl FnMut(usize, usize),
    ) -> Result<(), &'static str> {
        if offset.checked_add(len).is_none_or(|end| end > self.bytes) {
            return Err("GPU object access outside its allocation");
        }
        let mut index = self.starts.partition_point(|&start| start <= offset) - 1;
        let (mut offset, mut remaining) = (offset, len);
        while remaining != 0 {
            let extent = &self.extents[index];
            let within = offset - self.starts[index];
            let run = (extent.len() * PAGE - within).min(remaining);
            visit(extent.as_vaddr() + within, run);
            offset += run;
            remaining -= run;
            index += 1;
        }
        Ok(())
    }

    /// Copy CPU bytes into the object and clean them to the point of coherency.
    pub(super) fn write(&self, offset: usize, bytes: &[u8]) -> Result<(), &'static str> {
        let mut copied = 0;
        self.for_each_run(offset, bytes.len(), |address, run| {
            // SAFETY: for_each_run bounds the run inside this owned extent.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    bytes.as_ptr().add(copied),
                    address as *mut u8,
                    run,
                )
            };
            arch::clean_dcache_to_poc_range(address, run);
            copied += run;
        })
    }

    /// Invalidate stale CPU lines, then copy object bytes out.
    pub(super) fn read(&self, offset: usize, bytes: &mut [u8]) -> Result<(), &'static str> {
        let mut copied = 0;
        let destination = bytes.as_mut_ptr();
        self.for_each_run(offset, bytes.len(), |address, run| {
            arch::invalidate_dcache_to_poc_range(address, run);
            // SAFETY: for_each_run bounds the run inside this owned extent and
            // the destination slice has room for every visited byte.
            unsafe {
                core::ptr::copy_nonoverlapping(address as *const u8, destination.add(copied), run)
            };
            copied += run;
        })
    }

    /// Clean the whole object to the point of coherency.
    pub(super) fn clean_all(&self) {
        for extent in &self.extents {
            clean(extent);
        }
    }

    /// Invalidate the whole object from the CPU caches.
    pub(super) fn invalidate_all(&self) {
        for extent in &self.extents {
            arch::invalidate_dcache_to_poc_range(extent.as_vaddr(), extent.len() * PAGE);
        }
    }
}

pub(super) fn store(memory: &ContiguousPages, word: usize, value: u32) {
    // All offsets are fixed private structure fields or checked PTE indices.
    unsafe { core::ptr::write_volatile((memory.as_vaddr() as *mut u32).add(word), value) };
}

pub(super) fn clean(memory: &ContiguousPages) {
    arch::clean_dcache_to_poc_range(memory.as_vaddr(), memory.len() * PAGE);
}

/// Retire GPU L2 writes before a different engine or DC reads tiled storage.
pub(super) fn flush_ltc_at(base: usize) -> Result<(), &'static str> {
    unsafe { arch::mmio::write32(base + LTC_FLUSH, 1) };
    arch::io_mb();
    let deadline = time::current_time_ns().saturating_add(100_000_000);
    loop {
        let status = unsafe { arch::mmio::read32(base + LTC_FLUSH) };
        if status & 3 == 0 {
            return Ok(());
        }
        if status == u32::MAX || time::current_time_ns() >= deadline {
            return Err("GM20B LTC flush timeout");
        }
        delay_us(2);
    }
}

impl Gmmu {
    pub fn allocate(base: usize, bar1: usize, mc_base: usize) -> Result<Self, &'static str> {
        Ok(Self {
            mc_base,
            retained: BTreeMap::new(),
            objects: BTreeMap::new(),
            base,
            bar1,
            directory: pages(1)?,
            table: pages(PDE_COUNT * PTE_TABLE_PAGES)?,
            instance: pages(1)?,
            scratch: pages(2)?,
            flush: pages(1)?,
            debug_read: pages(1)?,
            debug_write: pages(1)?,
            fifo: Fifo::allocate(base, bar1)?,
            gr: None,
            graphics: None,
        })
    }

    fn read(&self, offset: usize) -> u32 {
        unsafe { arch::mmio::read32(self.base + offset) }
    }

    fn write(&self, offset: usize, value: u32) {
        unsafe { arch::mmio::write32(self.base + offset, value) };
        arch::io_mb();
    }

    fn wait(&self, offset: usize, ready: impl Fn(u32) -> bool) -> Result<u32, &'static str> {
        let deadline = time::current_time_ns().saturating_add(100_000_000);
        loop {
            let value = self.read(offset);
            if value == u32::MAX {
                scarlet::println!("gm20b: GMMU unreadable reg={:#x}", offset);
                return Err("GMMU register read returned all ones");
            }
            if ready(value) {
                return Ok(value);
            }
            if time::current_time_ns() >= deadline {
                scarlet::println!(
                    "gm20b: GMMU timeout reg={:#x} value={:#010x}",
                    offset,
                    value
                );
                return Err("GMMU hardware completion timeout");
            }
            delay_us(2);
        }
    }

    fn map_page(&self, va: usize, paddr: u64, cacheable: bool, kind: u8) {
        debug_assert!(va < VA_LIMIT as usize && va.is_multiple_of(PAGE));
        let word = (va / PAGE) * 2;
        store(&self.table, word, ((paddr >> 12) as u32) << 4 | 1);
        // The Tegra nvgpu aperture helper selects VIDEO (0), even when the
        // allocation is system DRAM. USERD uses a volatile BAR1 mapping.
        store(
            &self.table,
            word + 1,
            ((kind as u32) << 4) | if cacheable { 0 } else { PTE_VOLATILE },
        );
    }

    fn instance_pdb(&self, instance: &ContiguousPages) {
        let pdb = self.directory.as_paddr();
        store(
            instance,
            128,
            (pdb as u32 & 0xfffff000) | PDB_VIDEO_VOLATILE_64K,
        );
        store(instance, 129, (pdb >> 32) as u32);
        store(instance, 130, (VA_LIMIT - 1) & !0xfff);
        store(instance, 131, 0);
    }

    pub fn reset_fifo(&self, reference_hz: u32) -> Result<(), &'static str> {
        self.fifo.reset_enable(reference_hz)
    }

    pub fn initialize_fifo_hardware(&self) -> Result<(), &'static str> {
        for (va, memory) in self.fifo.mappings() {
            // nvgpu_dma_alloc_map_sys maps FIFO control backing without
            // NVGPU_VM_MAP_CACHEABLE. In particular, BAR1 USERD must not
            // retain stale copies of PBDMA's physical-memory updates.
            self.map_private_with_cache(va, memory, false, 0)?;
        }
        self.instance_pdb(self.fifo.instance());
        self.invalidate()?;
        self.fifo.prepare_hardware()
    }

    pub fn prove_fifo_host(&self) -> Result<Proof, &'static str> {
        self.fifo.prove_host()
    }

    pub fn enable_completion_irq(
        &mut self,
        resource: &scarlet::device::platform::resource::PlatformDeviceResource,
    ) -> Result<(), &'static str> {
        self.fifo.enable_completion_irq(resource)
    }

    pub fn disable_completion_irq(&self) {
        self.fifo.disable_completion_irq();
    }

    pub fn report_completion(&self) {
        self.fifo.report_completion();
    }

    // Power calls this only after GPU isolation and a successful MC drain.
    pub fn report_retired_fifo_failure(&self) {
        self.fifo.report_retired_failure();
    }

    pub(super) fn map_private(
        &self,
        va: usize,
        memory: &ContiguousPages,
    ) -> Result<(), &'static str> {
        self.map_private_with_cache(va, memory, true, 0)
    }

    /// Map a GPU image with the page kind required by its storage modifier.
    pub(super) fn map_private_kind(
        &self,
        va: usize,
        memory: &GpuPages,
        kind: u8,
    ) -> Result<(), &'static str> {
        // Extents follow each other in GPU VA; the caller publishes the whole
        // range (or faults the device) only after every extent is mapped.
        let mut offset = 0;
        for extent in memory.extents() {
            self.map_private_with_cache(va + offset, extent, true, kind)?;
            offset += extent.len() * PAGE;
        }
        Ok(())
    }

    /// Map producer-owned pages. The caller retains their immutable lease in
    /// `retained` before this call and through TLB retirement or failed recovery.
    pub(super) fn map_shared(
        &self,
        va: usize,
        size: usize,
        segments: &[scarlet::device::graphics::GpuBackingSegment],
        kind: u8,
    ) -> Result<(), &'static str> {
        if size == 0
            || size % PAGE != 0
            || va % PAGE != 0
            || va < 3 * PAGE
            || va
                .checked_add(size)
                .is_none_or(|end| end > VA_LIMIT as usize)
        {
            return Err("invalid shared GPU mapping range");
        }
        let mut mapped = 0usize;
        for segment in segments {
            if mapped == size {
                break;
            }
            let count = segment.length().min(size - mapped);
            if segment.physical_addr() % PAGE as u64 != 0
                || count % PAGE != 0
                || segment
                    .physical_addr()
                    .checked_add(count as u64)
                    .is_none_or(|end| end > IOMMU_SELECTOR)
            {
                return Err("invalid shared GPU physical extent");
            }
            for offset in (0..count).step_by(PAGE) {
                let address = va + mapped + offset;
                let word = address / PAGE * 2;
                if unsafe {
                    core::ptr::read_volatile((self.table.as_vaddr() as *const u32).add(word))
                } & 1
                    != 0
                {
                    return Err("shared GPU mapping would replace a valid PTE");
                }
                // Producer DMA bypasses LTC; volatile mappings prevent stale cross-engine reads.
                self.map_page(
                    address,
                    segment.physical_addr() + offset as u64,
                    false,
                    kind,
                );
            }
            mapped += count;
        }
        if mapped != size {
            return Err("shared GPU backing is truncated");
        }
        Ok(())
    }

    fn map_private_with_cache(
        &self,
        va: usize,
        memory: &ContiguousPages,
        cacheable: bool,
        kind: u8,
    ) -> Result<(), &'static str> {
        let size = memory
            .len()
            .checked_mul(PAGE)
            .ok_or("private GPU mapping size overflow")?;
        if va < 3 * PAGE
            || !va.is_multiple_of(PAGE)
            || va
                .checked_add(size)
                .is_none_or(|end| end > VA_LIMIT as usize)
            || memory
                .as_paddr()
                .checked_add(size as u64)
                .is_none_or(|end| end > IOMMU_SELECTOR)
        {
            return Err("private GPU mapping outside retained address space");
        }
        for page in 0..memory.len() {
            let address = va + page * PAGE;
            let word = address / PAGE * 2;
            if unsafe { core::ptr::read_volatile((self.table.as_vaddr() as *const u32).add(word)) }
                & 1
                != 0
            {
                return Err("private GPU mapping would replace a valid PTE");
            }
            self.map_page(
                address,
                memory.as_paddr() + (page * PAGE) as u64,
                cacheable,
                kind,
            );
        }
        Ok(())
    }

    pub fn initialize_gr(&mut self, firmware: Firmware) -> Result<crate::gr::Proof, &'static str> {
        self.gr = Some(Gr::allocate(self.base, self.bar1, firmware)?);
        let gr = self.gr.as_ref().unwrap();
        for (va, memory) in gr.mappings() {
            self.map_private(va, memory)?;
        }
        for instance in gr.instances() {
            self.instance_pdb(instance);
            clean(instance);
        }
        // PMU Falcon DMA consumes the newly mapped HS image; HUB_ONLY would
        // invalidate BAR1 but leave non-BAR engine translations untouched.
        self.invalidate_all()?;
        gr.initialize()
    }

    pub fn initialize_graphics(&mut self, context_size: u32) -> Result<u32, &'static str> {
        self.graphics = Some(crate::graphics::Graphics::allocate(self.base)?);
        for (va, mem) in self.graphics.as_ref().unwrap().mappings() {
            self.map_private(va, mem)?;
        }
        let (tile_va, tile_memory) = self.graphics.as_ref().unwrap().tile_mapping();
        self.map_private_with_cache(tile_va, tile_memory, true, 0xfe)?;
        scarlet::println!(
            "gm20b: tiled proof VA={:#x} PTE={:#010x}/{:#010x}",
            tile_va,
            unsafe {
                core::ptr::read_volatile(
                    (self.table.as_vaddr() as *const u32).add(tile_va / PAGE * 2),
                )
            },
            unsafe {
                core::ptr::read_volatile(
                    (self.table.as_vaddr() as *const u32).add(tile_va / PAGE * 2 + 1),
                )
            }
        );
        self.invalidate_all()?;
        let gr = self.gr.as_ref().ok_or("GR missing")?;
        self.graphics.as_ref().unwrap().prepare(gr, context_size)?;
        self.graphics.as_mut().unwrap().verify(&self.fifo, gr)
    }
    pub fn execute_graphics(
        &mut self,
        operations: &[[u32; 96]],
    ) -> Result<(), scarlet::device::gpu::GpuBackendSubmitError> {
        use scarlet::device::gpu::GpuBackendSubmitError;
        self.graphics
            .as_mut()
            .ok_or(GpuBackendSubmitError::DeviceLost("graphics engine missing"))?
            .execute(
                &self.fifo,
                self.gr
                    .as_ref()
                    .ok_or(GpuBackendSubmitError::DeviceLost("GR missing"))?,
                operations,
            )
    }

    pub fn execute_graphics_with_programs(
        &mut self,
        operations: &[[u32; 96]],
        programs: &[crate::programmable_graphics::PublishedDraw],
    ) -> Result<(), scarlet::device::gpu::GpuBackendSubmitError> {
        use scarlet::device::gpu::GpuBackendSubmitError;
        self.graphics
            .as_mut()
            .ok_or(GpuBackendSubmitError::DeviceLost("graphics engine missing"))?
            .execute_with_programs(
                &self.fifo,
                self.gr
                    .as_ref()
                    .ok_or(GpuBackendSubmitError::DeviceLost("GR missing"))?,
                operations,
                programs,
            )
    }

    pub fn idle(&self) -> Result<(), &'static str> {
        self.fifo.idle()?;
        self.gr.as_ref().ok_or("GR missing")?.idle()
    }
    fn invalidate_all(&self) -> Result<(), &'static str> {
        clean(&self.table);
        self.invalidate_engines()
    }

    /// Publish the changed PTEs before invalidating all engines' translations.
    /// The caller serializes edits, and each 4 KiB mapping has one 8-byte PTE.
    pub(super) fn publish_mapping(&self, va: usize, pages: usize) -> Result<(), &'static str> {
        arch::clean_dcache_to_poc_range(self.table.as_vaddr() + (va / PAGE) * 8, pages * 8);
        self.invalidate_engines()
    }

    fn invalidate_engines(&self) -> Result<(), &'static str> {
        self.invalidate_ltc()?;
        self.wait(MMU_CTRL, |v| v & 0x00ff0000 != 0)?;
        self.write(
            INVALIDATE_PDB,
            ((self.directory.as_paddr() >> 12) as u32) << 4,
        );
        self.write(INVALIDATE, 0x80000001); // PAGE_ALL, every engine; caller serializes/retire DMA
        self.wait(MMU_CTRL, |v| v & (1 << 15) != 0)?;
        Ok(())
    }
    pub fn unmap(&self, va: usize, count: usize) -> Result<(), &'static str> {
        if va < 0x500000
            || !va.is_multiple_of(PAGE)
            || va
                .checked_add(count * PAGE)
                .is_none_or(|end| end > VA_LIMIT as usize)
        {
            return Err("public GPU unmap range invalid");
        }
        for page in 0..count {
            let word = (va / PAGE + page) * 2;
            store(&self.table, word, 0);
            store(&self.table, word + 1, 0);
        }
        self.publish_mapping(va, count)
    }

    fn invalidate(&self) -> Result<(), &'static str> {
        clean(&self.table);
        self.invalidate_ltc()?;
        self.wait(MMU_CTRL, |value| value & 0x00ff0000 != 0)?;
        self.write(
            INVALIDATE_PDB,
            ((self.directory.as_paddr() >> 12) as u32) << 4,
        );
        // PAGE_ALL | HUB_ONLY; no GPC/GR clock or channel exists yet.
        self.write(INVALIDATE, 0x80000005);
        self.wait(MMU_CTRL, |value| value & (1 << 15) != 0)?;
        Ok(())
    }

    fn invalidate_ltc(&self) -> Result<(), &'static str> {
        // The CPU mapping is not coherent with the GPU's L2.  Nouveau's
        // gk20a instance-memory release invalidates LTC after CPU writes;
        // a GMMU TLB invalidate alone can still reuse a cached old PTE.
        self.write(LTC_INVALIDATE, 1);
        self.wait(LTC_INVALIDATE, |value| value & 3 == 0)?;
        Ok(())
    }

    fn flush_bar(&self) -> Result<(), &'static str> {
        self.write(FLUSH, 1);
        self.wait(FLUSH, |value| value & 3 == 0)?;
        Ok(())
    }

    fn flush_ltc(&self) -> Result<(), &'static str> {
        flush_ltc_at(self.base)
    }

    pub fn initialize(&self) -> Result<(), &'static str> {
        // Linux Nouveau instmem/gk20a.c sets bit 34 only on IOMMU addresses;
        // NVIDIA nvgpu_mem.c does the same. All our allocations are physical
        // and checked below that bit. MC_SMMU_CONFIG is TrustZone-owned, and
        // GPU ASID reads can return all ones: neither is a physical-DMA guard.
        // No MC translation, ASID, security or carveout register is changed.
        scarlet::println!("gm20b: GMMU physical backing; IOMMU selector bit 34 clear");
        if self.read(BAR1_BLOCK) & (1 << 31) != 0 {
            return Err("GPU BAR1 already has a virtual address space");
        }
        // NVIDIA gm20b_mc_fb_reset enables XBAR/PFB/HUB through ELPG.
        // Header-defined MC_ENABLE memory bits do not all latch on the
        // installed GM20B (IMG_9095); that register is not the framebuffer
        // reset used by nvgpu. Do not turn those bits into a memory gate.
        // BAR1 backing/remap and both PFIFO fences still prove actual DMA.
        let before = self.read(MC_ELPG_ENABLE);
        if before == u32::MAX {
            return Err("GPU memory ELPG register returned all ones");
        }
        self.write(MC_ELPG_ENABLE, before | ELPG_MEMORY_UNITS);
        let after = self.read(MC_ELPG_ENABLE);
        scarlet::println!(
            "gm20b: memory elpg={:#010x}->{:#010x} missing={:#010x}",
            before,
            after,
            ELPG_MEMORY_UNITS & !after
        );
        if after == u32::MAX || after & ELPG_MEMORY_UNITS != ELPG_MEMORY_UNITS {
            return Err("GPU memory ELPG enable readback mismatch");
        }
        delay_us(20);
        crate::hardware::initialize_memory(self.base)?;
        self.write(MMU_CTRL, self.read(MMU_CTRL) | (1 << 11));

        // update_gmmu_pde_locked places the small-page table in the high
        // word of each 8-byte PDE. Big-page entries remain invalid.
        for index in 0..PDE_COUNT {
            let table = self.table.as_paddr() + (index * PTE_TABLE_PAGES * PAGE) as u64;
            store(
                &self.directory,
                index * 2 + 1,
                ((table >> 12) as u32) << 4 | PDE_VIDEO_VOLATILE,
            );
        }
        scarlet::println!(
            "gm20b: GMMU address space={} MiB small-page tables={}",
            VA_LIMIT / (1024 * 1024),
            PDE_COUNT
        );
        self.map_page(VA_A, self.scratch.as_paddr(), true, 0);
        self.map_page(VA_B, self.scratch.as_paddr() + PAGE as u64, true, 0);
        let pdb = self.directory.as_paddr();
        self.instance_pdb(&self.instance);
        store(&self.scratch, 0, 0x53474131);
        store(&self.scratch, PAGE / 4, 0x53474232);
        for memory in [
            &self.directory,
            &self.table,
            &self.instance,
            &self.scratch,
            &self.flush,
            &self.debug_read,
            &self.debug_write,
        ] {
            clean(memory);
        }
        if self.flush.as_paddr() >> 8 > u32::MAX as u64 {
            return Err("GMMU sysmem flush address exceeds register range");
        }
        self.write(0x100c10, (self.flush.as_paddr() >> 8) as u32);
        self.write(0x100cc8, ((self.debug_write.as_paddr() >> 12) as u32) << 4);
        self.write(0x100ccc, ((self.debug_read.as_paddr() >> 12) as u32) << 4);
        self.invalidate()?;
        scarlet::println!(
            "gm20b: binding BAR1 inst={:#x} pdb={:#x} scratch={:#x}",
            self.instance.as_paddr(),
            pdb,
            self.scratch.as_paddr()
        );
        self.write(
            BAR1_BLOCK,
            0x80000000 | (self.instance.as_paddr() >> 12) as u32,
        );
        self.wait(BIND_STATUS, |value| value & 3 == 0)?;
        // NVIDIA/Nouveau flush the BAR twice after binding.
        self.flush_bar()?;
        self.flush_bar()?;

        scarlet::println!("gm20b: GMMU reading BAR1 VA=0x1000/0x2000");
        let a = unsafe { arch::mmio::read32(self.bar1 + VA_A) };
        let b = unsafe { arch::mmio::read32(self.bar1 + VA_B) };
        scarlet::println!("gm20b: GMMU BAR1 read A={:#010x} B={:#010x}", a, b);
        if a != 0x53474131 || b != 0x53474232 {
            return Err("GMMU BAR1 physical backing read mismatch");
        }
        // This store traverses the GPU MMU and MC, rather than the CPU's
        // direct mapping. Retire it before invalidating the CPU cache alias.
        unsafe { arch::mmio::write32(self.bar1 + VA_A, 0x53475733) };
        arch::io_mb();
        self.flush_bar()?;
        self.flush_ltc()?;
        arch::invalidate_dcache_to_poc_range(self.scratch.as_vaddr(), PAGE);
        let written = unsafe { core::ptr::read_volatile(self.scratch.as_vaddr() as *const u32) };
        if written != 0x53475733 {
            scarlet::println!("gm20b: GMMU BAR1 write readback={:#010x}", written);
            return Err("GMMU BAR1 write did not reach physical backing");
        }
        self.map_page(VA_A, self.scratch.as_paddr() + PAGE as u64, true, 0);
        self.invalidate()?;
        let remapped = unsafe { arch::mmio::read32(self.bar1 + VA_A) };
        scarlet::println!(
            "gm20b: GMMU BAR1 write={:#010x} remap={:#010x}",
            written,
            remapped
        );
        if remapped != 0x53474232 {
            return Err("GMMU TLB invalidation retained the old mapping");
        }
        self.map_page(VA_A, self.scratch.as_paddr(), true, 0);
        self.invalidate()?;
        scarlet::println!("gm20b: GMMU BAR1 read/write/remap passed; channels pending");
        Ok(())
    }
}
