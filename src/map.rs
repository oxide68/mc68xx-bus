use std::{fmt, ops::Range};

use crate::{
    BankId, BusDevice, BusSignals, DeviceFault, DeviceId, RomId,
    rom::{BankSwitchState, BankedRom, FixedRomView},
};

#[derive(Clone, Copy)]
enum Page {
    Unmapped,
    // Wrapping bias translates a CPU address into the packed RAM buffer.
    Ram(u16),
    // Byte index at the beginning of a complete ROM page.
    FixedRom(u32),
    // Partial pages and views beyond 4 GiB retain a full-width base.
    RomView { index: u16, start: u16 },
    BankedRom { id: BankId, start: u16 },
    BankSwitch(u16),
    Device { id: DeviceId, start: u16 },
    Mixed(u16),
}

#[derive(Clone, Copy)]
struct SubRegion {
    start: u8,
    end: u8,
    mapping: Page,
}

/// Index of a RAM region in the map built by the originating builder.
///
/// Using this handle with a different map addresses that map's RAM region at the
/// same index, or panics if the index is out of bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RamId(pub(crate) u16);

#[derive(Clone, Copy)]
pub(crate) enum RegionKind {
    Ram(RamId),
    FixedRom(u16),
    BankedRom(BankId),
    BankSwitch(u16),
    Device(DeviceId),
}

/// A page-dispatched 16-bit address space with optional memory-mapped devices.
///
/// The builder classifies each 256-byte page according to the ranges it covers.
/// Reads, peeks and writes use the high address byte to select a page.
///
/// | Page | Coverage | Lookup |
/// | --- | --- | --- |
/// | Unmapped | No ranges | Immediately reports an unmapped address |
/// | Full | One range covers the entire page | Uses the stored mapping directly |
/// | Mixed | A partial range or several ranges | Linearly scans that page's ranges using the low address byte |
///
/// For example, two adjacent windows at `0x3f00..=0x3f7f` and `0x3f80..=0x3fff`
/// make page `0x3f` mixed even though every byte is mapped. Only accesses to
/// that page search those windows. Gaps in a mixed page behave like unmapped
/// addresses.
#[derive(Clone)]
pub struct MemoryMap<D: BusDevice = Box<dyn BusDevice>> {
    pages: [Page; 256],
    sub_pages: Vec<Vec<SubRegion>>,
    pub(crate) ram_data: Box<[u8]>,
    pub(crate) ram_ranges: Vec<Range<usize>>,
    pub(crate) rom_data: Box<[u8]>,
    pub(crate) rom_ranges: Vec<Range<usize>>,
    pub(crate) fixed_roms: Vec<FixedRomView>,
    pub(crate) banked_roms: Vec<BankedRom>,
    pub(crate) bank_switches: Vec<BankSwitchState>,
    pub(crate) devices: Vec<D>,
    active_devices: Vec<usize>,
    pub(crate) open_bus: u8,
}

impl<D: BusDevice> fmt::Debug for MemoryMap<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryMap")
            .field("ram_regions", &self.ram_ranges.len())
            .field("rom_images", &self.rom_ranges.len())
            .field("fixed_rom_regions", &self.fixed_roms.len())
            .field("banked_rom_regions", &self.banked_roms.len())
            .field("bank_switch_registers", &self.bank_switches.len())
            .field("device_count", &self.devices.len())
            .field("active_device_count", &self.active_devices.len())
            .field("open_bus", &format_args!("{:#04x}", self.open_bus))
            .finish_non_exhaustive()
    }
}

impl<D: BusDevice> MemoryMap<D> {
    pub(crate) fn empty() -> Self {
        Self {
            pages: [Page::Unmapped; 256],
            sub_pages: Vec::new(),
            ram_data: Box::new([]),
            ram_ranges: Vec::new(),
            rom_data: Box::new([]),
            rom_ranges: Vec::new(),
            fixed_roms: Vec::new(),
            banked_roms: Vec::new(),
            bank_switches: Vec::new(),
            devices: Vec::new(),
            active_devices: Vec::new(),
            open_bus: 0xFF,
        }
    }

    pub(crate) fn install_region(
        &mut self,
        range_start: u16,
        end: u16,
        start: u16,
        kind: RegionKind,
    ) {
        for page in (range_start >> 8)..=(end >> 8) {
            let page_start = page << 8;
            let lo = range_start.max(page_start) as u8;
            let hi = end.min(page_start | 0xFF) as u8;
            let full = lo == 0 && hi == u8::MAX;
            let mapping = match kind {
                RegionKind::Ram(id) => {
                    // Non-overlapping RAM ranges occupy at most 64 KiB in total.
                    let base = self.ram_ranges[usize::from(id.0)].start as u16;
                    Page::Ram(base.wrapping_sub(start))
                }
                RegionKind::FixedRom(index) if full => {
                    let base = self.fixed_roms[usize::from(index)].base_offset
                        + usize::from(page_start - start);
                    u32::try_from(base).map_or(Page::RomView { index, start }, Page::FixedRom)
                }
                RegionKind::FixedRom(index) => Page::RomView { index, start },
                RegionKind::BankedRom(id) => Page::BankedRom { id, start },
                RegionKind::BankSwitch(index) => Page::BankSwitch(index),
                RegionKind::Device(id) => Page::Device { id, start },
            };
            let entry = &mut self.pages[usize::from(page)];
            if full {
                *entry = mapping;
                continue;
            }
            let index = match *entry {
                Page::Mixed(index) => usize::from(index),
                Page::Unmapped => {
                    let index = self.sub_pages.len();
                    *entry = Page::Mixed(index as u16);
                    self.sub_pages.push(Vec::new());
                    index
                }
                _ => unreachable!("builder validated that regions do not overlap"),
            };
            self.sub_pages[index].push(SubRegion {
                start: lo,
                end: hi,
                mapping,
            });
        }
    }

    pub(crate) fn cache_active_devices(&mut self) {
        self.active_devices = self
            .devices
            .iter()
            .enumerate()
            .filter_map(|(index, device)| device.participates_in_tick().then_some(index))
            .collect();
    }

    /// Borrow a mapped RAM region's backing slice directly.
    ///
    /// Useful for saving NVRAM or dumping a known RAM region. For ranges that
    /// may cross into ROM, MMIO, or unmapped space, use [`MemoryMap::peek`].
    ///
    /// Panics if the handle index is out of bounds.
    pub fn ram(&self, id: RamId) -> &[u8] {
        let range = self
            .ram_ranges
            .get(usize::from(id.0))
            .expect("RamId is out of bounds for this MemoryMap")
            .clone();
        &self.ram_data[range]
    }

    /// Mutably borrow a mapped RAM region's backing slice directly.
    ///
    /// Useful for loading programs or restoring battery-backed NVRAM; persistence
    /// itself remains a host responsibility. [`MemoryMap::reset`] preserves RAM
    /// contents, while [`MemoryMap::clear_ram`] zeroes every RAM region.
    ///
    /// Panics if the handle index is out of bounds.
    pub fn ram_mut(&mut self, id: RamId) -> &mut [u8] {
        let range = self
            .ram_ranges
            .get(usize::from(id.0))
            .expect("RamId is out of bounds for this MemoryMap")
            .clone();
        &mut self.ram_data[range]
    }

    /// Borrow a registered ROM image's full byte slice directly.
    ///
    /// Useful for tools that inspect physical ROM offsets (such as checksums or
    /// disassemblers). For CPU-mapped addresses that may cross regions, use
    /// [`MemoryMap::peek`].
    ///
    /// Panics if the handle index is out of bounds.
    pub fn rom(&self, id: RomId) -> &[u8] {
        let range = self
            .rom_ranges
            .get(id.0)
            .expect("RomId is out of bounds for this MemoryMap")
            .clone();
        &self.rom_data[range]
    }

    /// Return the currently selected bank.
    ///
    /// Panics if the handle index is out of bounds.
    pub fn active_bank(&self, id: BankId) -> usize {
        self.banked_roms
            .get(usize::from(id.0))
            .expect("BankId is out of bounds for this MemoryMap")
            .active_bank
    }

    /// Select a bank modulo the bank count, leaving all switch latches unchanged.
    ///
    /// Panics if the handle index is out of bounds.
    pub fn set_bank(&mut self, id: BankId, bank: usize) {
        self.banked_roms
            .get_mut(usize::from(id.0))
            .expect("BankId is out of bounds for this MemoryMap")
            .set_bank(bank);
    }

    /// Return the number of banks in a banked ROM.
    ///
    /// Panics if the handle index is out of bounds.
    pub fn bank_count(&self, id: BankId) -> usize {
        self.banked_roms
            .get(usize::from(id.0))
            .expect("BankId is out of bounds for this MemoryMap")
            .bank_count
    }

    /// Access a mapped device.
    ///
    /// Panics if the handle index is out of bounds.
    #[inline]
    pub fn device(&self, id: DeviceId) -> &D {
        self.devices
            .get(usize::from(id.0))
            .expect("DeviceId is out of bounds for this MemoryMap")
    }

    /// Mutate a mapped device while preserving its build-time tick participation.
    ///
    /// Panics if the handle index is out of bounds.
    #[inline]
    pub fn device_mut(&mut self, id: DeviceId) -> &mut D {
        self.devices
            .get_mut(usize::from(id.0))
            .expect("DeviceId is out of bounds for this MemoryMap")
    }

    /// Mutably borrow multiple distinct mapped devices in the requested order
    /// while preserving each device's build-time tick participation.
    ///
    /// Panics if any handle index is out of bounds or appears more than once.
    #[inline]
    pub fn devices_disjoint_mut<const N: usize>(&mut self, ids: [DeviceId; N]) -> [&mut D; N] {
        let indices = ids.map(|id| usize::from(id.0));
        match self.devices.get_disjoint_mut(indices) {
            Ok(devices) => devices,
            Err(std::slice::GetDisjointMutError::IndexOutOfBounds) => {
                panic!("DeviceId is out of bounds for this MemoryMap")
            }
            Err(std::slice::GetDisjointMutError::OverlappingIndices) => {
                panic!("DeviceId appears more than once in devices_disjoint_mut")
            }
        }
    }

    /// Restore initial banks, clear switch latches, and reset every device.
    ///
    /// RAM contents are preserved.
    pub fn reset(&mut self) {
        for rom in &mut self.banked_roms {
            rom.reset();
        }
        for switch in &mut self.bank_switches {
            switch.latch = 0;
        }
        for device in &mut self.devices {
            device.reset();
        }
    }

    /// Zero-fill all mapped RAM for a cold boot.
    pub fn clear_ram(&mut self) {
        self.ram_data.fill(0);
    }

    /// Wrap this map in a step-scoped [`FaultGuard`] that latches the first bus
    /// fault and suppresses all remaining bus effects until the guard is consumed.
    ///
    /// Guarded accesses invoke [`BusDevice::read_checked`] and
    /// [`BusDevice::write_checked`], classify unmapped addresses, and reject
    /// reads from write-only bank-switch latches. Writes to built-in ROM regions
    /// remain ignored no-ops unless [`FaultGuard::fault_on_rom_writes`] is
    /// enabled.
    #[inline]
    pub fn fault_guard(&mut self) -> FaultGuard<'_, D> {
        FaultGuard {
            map: self,
            fault: None,
            fault_on_rom_writes: false,
        }
    }

    /// Read a byte from `addr`, returning `None` if `addr` is unmapped.
    ///
    /// Mapped reads apply device side effects. Reading a write-only bank-switch
    /// register returns `Some(open_bus)` because the address is mapped.
    #[inline]
    pub fn try_read(&mut self, addr: u16) -> Option<u8> {
        match self.mapping(addr) {
            Page::Device { id, start } => {
                Some(self.devices[usize::from(id.0)].read(addr.wrapping_sub(start)))
            }
            page => self.peek_mapped(page, addr),
        }
    }

    /// Inspect a byte at `addr` without side effects, returning `None` if `addr` is unmapped.
    ///
    /// Peeking a write-only bank-switch register returns `Some(open_bus)`
    /// because the address is mapped.
    #[inline]
    pub fn try_peek(&self, addr: u16) -> Option<u8> {
        self.peek_mapped(self.mapping(addr), addr)
    }

    /// Write `value` to `addr`, returning `true` if `addr` is mapped or `false` if unmapped.
    ///
    /// Writes to mapped read-only ROM regions return `true` even though they
    /// have no effect.
    #[inline]
    pub fn try_write(&mut self, addr: u16, value: u8) -> bool {
        match self.mapping(addr) {
            Page::Unmapped => return false,
            Page::Ram(bias) => self.ram_data[usize::from(addr.wrapping_add(bias))] = value,
            Page::BankSwitch(index) => self.write_bank_switch(index, value),
            Page::Device { id, start } => {
                self.devices[usize::from(id.0)].write(addr.wrapping_sub(start), value)
            }
            Page::Mixed(_) => unreachable!(),
            Page::FixedRom(_) | Page::RomView { .. } | Page::BankedRom { .. } => {}
        }
        true
    }

    #[inline]
    fn write_bank_switch(&mut self, index: u16, value: u8) {
        let switch = &mut self.bank_switches[usize::from(index)];
        switch.latch = value & switch.config.mask;
        let bank = usize::from(switch.latch >> switch.config.shift);
        self.banked_roms[usize::from(switch.bank.0)].set_bank(bank);
    }

    #[inline]
    fn mapping(&self, addr: u16) -> Page {
        match self.pages[usize::from(addr >> 8)] {
            Page::Mixed(index) => self.lookup_mixed(addr, index),
            page => page,
        }
    }

    fn lookup_mixed(&self, addr: u16, index: u16) -> Page {
        let lo = addr as u8;
        self.sub_pages[usize::from(index)]
            .iter()
            .find(|region| region.start <= lo && lo <= region.end)
            .map_or(Page::Unmapped, |region| region.mapping)
    }

    #[inline]
    fn read_rom_view(&self, index: u16, offset: u16) -> u8 {
        self.rom_data[self.fixed_roms[usize::from(index)].base_offset + usize::from(offset)]
    }

    #[inline]
    fn read_banked_rom(&self, id: BankId, offset: u16) -> u8 {
        self.rom_data[self.banked_roms[usize::from(id.0)].active_base + usize::from(offset)]
    }

    #[inline]
    fn peek_mapped(&self, page: Page, addr: u16) -> Option<u8> {
        Some(match page {
            Page::Unmapped => return None,
            Page::Mixed(_) => unreachable!(),
            Page::Ram(bias) => self.ram_data[usize::from(addr.wrapping_add(bias))],
            Page::FixedRom(base) => self.rom_data[base as usize + usize::from(addr as u8)],
            Page::RomView { index, start } => self.read_rom_view(index, addr - start),
            Page::BankedRom { id, start } => self.read_banked_rom(id, addr - start),
            Page::BankSwitch(index) => {
                let switch = self.bank_switches[usize::from(index)];
                if switch.config.readable {
                    switch.latch
                } else {
                    self.open_bus
                }
            }
            Page::Device { id, start } => {
                self.devices[usize::from(id.0)].peek(addr.wrapping_sub(start))
            }
        })
    }

    #[inline]
    pub fn read(&mut self, addr: u16) -> u8 {
        self.try_read(addr).unwrap_or(self.open_bus)
    }

    #[inline]
    pub fn peek(&self, addr: u16) -> u8 {
        self.try_peek(addr).unwrap_or(self.open_bus)
    }

    #[inline]
    pub fn write(&mut self, addr: u16, value: u8) {
        let _ = self.try_write(addr, value);
    }
}

impl<D: BusDevice> MemoryMap<D> {
    /// Read a big-endian word, wrapping at the end of the address space.
    pub fn read_word(&mut self, addr: u16) -> u16 {
        u16::from_be_bytes([self.read(addr), self.read(addr.wrapping_add(1))])
    }
    /// Write a big-endian word, wrapping at the end of the address space.
    pub fn write_word(&mut self, addr: u16, value: u16) {
        let [hi, lo] = value.to_be_bytes();
        self.write(addr, hi);
        self.write(addr.wrapping_add(1), lo);
    }
    /// Advance participating devices once and combine their asserted signals.
    pub fn tick_devices(&mut self, cycles: u64) -> BusSignals {
        let mut signals = BusSignals::EMPTY;
        for &index in &self.active_devices {
            signals |= self.devices[index].tick(cycles);
        }
        signals
    }
}

/// Direction and write payload of a bus access that triggered a fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusAccess {
    Read,
    Write(u8),
}

/// Classification of a fault latched by [`FaultGuard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusFaultKind {
    /// The CPU accessed an unmapped address.
    Unmapped,
    /// A read targeted a write-only built-in region (such as a write-only bank-switch latch).
    WriteOnly,
    /// A write targeted a read-only built-in ROM region with `fault_on_rom_writes` enabled.
    ReadOnly,
    /// A mapped bus device rejected the access.
    Device { id: DeviceId, fault: DeviceFault },
}

/// First bus fault latched during a guarded execution scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusFault {
    pub addr: u16,
    pub access: BusAccess,
    pub kind: BusFaultKind,
}

/// Step-scoped memory wrapper that latches the first bus fault and suppresses
/// all subsequent bus effects until consumed via [`FaultGuard::into_fault`].
pub struct FaultGuard<'a, D: BusDevice = Box<dyn BusDevice>> {
    map: &'a mut MemoryMap<D>,
    fault: Option<BusFault>,
    fault_on_rom_writes: bool,
}

impl<D: BusDevice> fmt::Debug for FaultGuard<'_, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FaultGuard")
            .field("fault", &self.fault)
            .field("fault_on_rom_writes", &self.fault_on_rom_writes)
            .finish_non_exhaustive()
    }
}

impl<D: BusDevice> FaultGuard<'_, D> {
    /// Configure whether writes to built-in fixed and banked ROM regions latch
    /// [`BusFaultKind::ReadOnly`].
    ///
    /// Defaults to `false` (ROM writes are ignored no-ops).
    pub fn fault_on_rom_writes(mut self, enabled: bool) -> Self {
        self.fault_on_rom_writes = enabled;
        self
    }

    /// Inspect the first latched fault, if any, without ending the guard.
    pub fn fault(&self) -> Option<BusFault> {
        self.fault
    }

    /// Consume the guard and return the first latched fault, if any.
    pub fn into_fault(self) -> Option<BusFault> {
        self.fault
    }

    #[cold]
    fn latch(&mut self, addr: u16, access: BusAccess, kind: BusFaultKind) {
        if self.fault.is_none() {
            self.fault = Some(BusFault { addr, access, kind });
        }
    }
}

impl<D: BusDevice> FaultGuard<'_, D> {
    #[inline]
    pub fn read(&mut self, addr: u16) -> u8 {
        if self.fault.is_some() {
            return self.map.open_bus;
        }
        self.read_page(self.map.pages[usize::from(addr >> 8)], addr)
    }

    // Keep the full-page path to one dispatch. A mixed page resolves once
    // to a leaf entry and then uses the same access and fault rules.
    #[inline]
    fn read_page(&mut self, page: Page, addr: u16) -> u8 {
        match page {
            Page::Mixed(index) => self.read_mixed(index, addr),
            Page::Unmapped => {
                self.latch(addr, BusAccess::Read, BusFaultKind::Unmapped);
                self.map.open_bus
            }
            Page::BankSwitch(index) => {
                let switch = self.map.bank_switches[usize::from(index)];
                if switch.config.readable {
                    switch.latch
                } else {
                    self.latch(addr, BusAccess::Read, BusFaultKind::WriteOnly);
                    self.map.open_bus
                }
            }
            Page::Device { id, start } => {
                match self.map.devices[usize::from(id.0)].read_checked(addr.wrapping_sub(start)) {
                    Ok(value) => value,
                    Err(fault) => {
                        self.latch(addr, BusAccess::Read, BusFaultKind::Device { id, fault });
                        self.map.open_bus
                    }
                }
            }
            Page::Ram(bias) => self.map.ram_data[usize::from(addr.wrapping_add(bias))],
            Page::FixedRom(base) => self.map.rom_data[base as usize + usize::from(addr as u8)],
            Page::RomView { index, start } => self.map.read_rom_view(index, addr - start),
            Page::BankedRom { id, start } => self.map.read_banked_rom(id, addr - start),
        }
    }

    #[inline(never)]
    fn read_mixed(&mut self, index: u16, addr: u16) -> u8 {
        self.read_page(self.map.lookup_mixed(addr, index), addr)
    }

    #[inline]
    pub fn peek(&self, addr: u16) -> u8 {
        self.map.peek(addr)
    }

    #[inline]
    pub fn write(&mut self, addr: u16, value: u8) {
        if self.fault.is_some() {
            return;
        }
        match self.map.mapping(addr) {
            Page::Unmapped => self.latch(addr, BusAccess::Write(value), BusFaultKind::Unmapped),
            Page::Mixed(_) => unreachable!(),
            Page::Ram(bias) => self.map.ram_data[usize::from(addr.wrapping_add(bias))] = value,
            Page::BankSwitch(index) => self.map.write_bank_switch(index, value),
            Page::Device { id, start } => {
                if let Err(fault) = self.map.devices[usize::from(id.0)]
                    .write_checked(addr.wrapping_sub(start), value)
                {
                    self.latch(
                        addr,
                        BusAccess::Write(value),
                        BusFaultKind::Device { id, fault },
                    );
                }
            }
            Page::FixedRom(_) | Page::RomView { .. } | Page::BankedRom { .. } => {
                if self.fault_on_rom_writes {
                    self.latch(addr, BusAccess::Write(value), BusFaultKind::ReadOnly);
                }
            }
        }
    }
}
