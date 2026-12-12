use std::fmt;

use mc6809_core::{BusSignals, Clocked, Memory};

use crate::{
    BankId, DeviceId, IoDevice, RomId, RomImage,
    rom::{BankSwitchState, BankedRom, FixedRomView},
};

#[derive(Clone, Copy)]
enum Page {
    Unmapped,
    Full(Mapping),
    Mixed(u16),
}

#[derive(Clone, Copy)]
struct SubRegion {
    start: u8,
    end: u8,
    mapping: Mapping,
}

#[derive(Clone, Copy)]
struct Mapping {
    // Store `start.wrapping_sub(base_offset)` in every page a region spans so
    // `addr.wrapping_sub(start)` produces the region- or device-relative offset
    // across unaligned boundaries and aliased device windows.
    start: u16,
    kind: RegionKind,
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
    Io(DeviceId),
}

/// A page-dispatched 6809 address space with optional memory-mapped peripherals.
#[derive(Clone)]
pub struct MemoryMap<D: IoDevice = Box<dyn IoDevice>> {
    pages: [Page; 256],
    sub_pages: Vec<Vec<SubRegion>>,
    pub(crate) rams: Vec<Vec<u8>>,
    pub(crate) roms: Vec<RomImage>,
    pub(crate) fixed_roms: Vec<FixedRomView>,
    pub(crate) banked_roms: Vec<BankedRom>,
    pub(crate) bank_switches: Vec<BankSwitchState>,
    pub(crate) devices: Vec<D>,
    active_devices: Vec<usize>,
    pub(crate) open_bus: u8,
}

impl<D: IoDevice> fmt::Debug for MemoryMap<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryMap")
            .field("ram_regions", &self.rams.len())
            .field("rom_images", &self.roms.len())
            .field("fixed_rom_regions", &self.fixed_roms.len())
            .field("banked_rom_regions", &self.banked_roms.len())
            .field("bank_switch_registers", &self.bank_switches.len())
            .field("device_count", &self.devices.len())
            .field("active_device_count", &self.active_devices.len())
            .field("open_bus", &format_args!("{:#04x}", self.open_bus))
            .finish_non_exhaustive()
    }
}

impl<D: IoDevice> MemoryMap<D> {
    pub(crate) fn empty() -> Self {
        Self {
            pages: [Page::Unmapped; 256],
            sub_pages: Vec::new(),
            rams: Vec::new(),
            roms: Vec::new(),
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
        start: u16,
        end: u16,
        effective_start: u16,
        kind: RegionKind,
    ) {
        let mapping = Mapping {
            start: effective_start,
            kind,
        };
        for page in (start >> 8)..=(end >> 8) {
            let page_start = page << 8;
            let lo = start.max(page_start) as u8;
            let hi = end.min(page_start | 0xFF) as u8;
            let entry = &mut self.pages[usize::from(page)];
            if lo == 0 && hi == 0xFF {
                *entry = Page::Full(mapping);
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
                Page::Full(_) => unreachable!("builder validated that regions do not overlap"),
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
    /// may cross into ROM, MMIO, or unmapped space, use [`Memory::peek`].
    ///
    /// Panics if the handle index is out of bounds.
    pub fn ram(&self, id: RamId) -> &[u8] {
        self.rams
            .get(usize::from(id.0))
            .expect("RamId is out of bounds for this MemoryMap")
    }

    /// Mutably borrow a mapped RAM region's backing slice directly.
    ///
    /// Useful for loading programs or restoring battery-backed NVRAM; persistence
    /// itself remains a host responsibility. [`MemoryMap::reset`] preserves RAM
    /// contents, while [`MemoryMap::clear_ram`] zeroes every RAM region.
    ///
    /// Panics if the handle index is out of bounds.
    pub fn ram_mut(&mut self, id: RamId) -> &mut [u8] {
        self.rams
            .get_mut(usize::from(id.0))
            .expect("RamId is out of bounds for this MemoryMap")
    }

    /// Borrow a registered ROM image's full byte slice directly.
    ///
    /// Useful for tools that inspect physical ROM offsets (such as checksums or
    /// disassemblers). For CPU-mapped addresses that may cross regions, use
    /// [`Memory::peek`].
    ///
    /// Panics if the handle index is out of bounds.
    pub fn rom(&self, id: RomId) -> &[u8] {
        self.roms
            .get(id.0)
            .expect("RomId is out of bounds for this MemoryMap")
            .as_slice()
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
    pub fn device(&self, id: DeviceId) -> &D {
        self.devices
            .get(usize::from(id.0))
            .expect("DeviceId is out of bounds for this MemoryMap")
    }

    /// Mutate a mapped device while preserving its build-time tick participation.
    ///
    /// Panics if the handle index is out of bounds.
    pub fn device_mut(&mut self, id: DeviceId) -> &mut D {
        self.devices
            .get_mut(usize::from(id.0))
            .expect("DeviceId is out of bounds for this MemoryMap")
    }

    /// Restore initial banks, clear switch latches, and reset every device.
    ///
    /// RAM contents are preserved.
    pub fn reset(&mut self) {
        for rom in &mut self.banked_roms {
            rom.active_bank = rom.initial_bank;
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
        for ram in &mut self.rams {
            ram.fill(0);
        }
    }

    /// Read a byte from `addr`, returning `None` if `addr` is unmapped.
    ///
    /// Mapped reads apply device side effects. Reading a write-only bank-switch
    /// register returns `Some(open_bus)` because the address is mapped.
    #[inline]
    pub fn try_read(&mut self, addr: u16) -> Option<u8> {
        let mapping = self.mapping(addr)?;
        let offset = addr.wrapping_sub(mapping.start);
        Some(match mapping.kind {
            RegionKind::Io(id) => self.devices[usize::from(id.0)].read(offset),
            kind => self.peek_mapped(kind, offset),
        })
    }

    /// Inspect a byte at `addr` without side effects, returning `None` if `addr` is unmapped.
    ///
    /// Peeking a write-only bank-switch register returns `Some(open_bus)`
    /// because the address is mapped.
    #[inline]
    pub fn try_peek(&self, addr: u16) -> Option<u8> {
        let mapping = self.mapping(addr)?;
        Some(self.peek_mapped(mapping.kind, addr.wrapping_sub(mapping.start)))
    }

    /// Write `value` to `addr`, returning `true` if `addr` is mapped or `false` if unmapped.
    ///
    /// Writes to mapped read-only ROM regions return `true` even though they
    /// have no effect.
    #[inline]
    pub fn try_write(&mut self, addr: u16, value: u8) -> bool {
        let Some(mapping) = self.mapping(addr) else {
            return false;
        };
        let offset = addr.wrapping_sub(mapping.start);
        match mapping.kind {
            RegionKind::Ram(id) => {
                self.rams[usize::from(id.0)][usize::from(offset)] = value;
            }
            RegionKind::BankSwitch(index) => {
                let switch = &mut self.bank_switches[usize::from(index)];
                switch.latch = value & switch.config.mask;
                let bank = usize::from(switch.latch >> switch.config.shift);
                self.banked_roms[usize::from(switch.bank.0)].set_bank(bank);
            }
            RegionKind::Io(id) => {
                self.devices[usize::from(id.0)].write(offset, value);
            }
            RegionKind::FixedRom(_) | RegionKind::BankedRom(_) => {}
        }
        true
    }

    #[inline]
    fn mapping(&self, addr: u16) -> Option<Mapping> {
        match self.pages[usize::from(addr >> 8)] {
            Page::Unmapped => None,
            Page::Full(mapping) => Some(mapping),
            Page::Mixed(index) => {
                let lo = addr as u8;
                self.sub_pages[usize::from(index)]
                    .iter()
                    .find(|region| region.start <= lo && lo <= region.end)
                    .map(|region| region.mapping)
            }
        }
    }

    #[inline]
    fn peek_mapped(&self, kind: RegionKind, offset: u16) -> u8 {
        match kind {
            RegionKind::Ram(id) => self.rams[usize::from(id.0)][usize::from(offset)],
            RegionKind::FixedRom(index) => {
                let view = self.fixed_roms[usize::from(index)];
                self.roms[view.rom.0].as_slice()[view.base_offset + usize::from(offset)]
            }
            RegionKind::BankedRom(id) => {
                let banked = self.banked_roms[usize::from(id.0)];
                self.roms[banked.rom.0].as_slice()[banked.byte_offset(offset)]
            }
            RegionKind::BankSwitch(index) => {
                let switch = self.bank_switches[usize::from(index)];
                if switch.config.readable {
                    switch.latch
                } else {
                    self.open_bus
                }
            }
            RegionKind::Io(id) => self.devices[usize::from(id.0)].peek(offset),
        }
    }
}

impl<D: IoDevice> Memory for MemoryMap<D> {
    #[inline]
    fn read(&mut self, addr: u16) -> u8 {
        self.try_read(addr).unwrap_or(self.open_bus)
    }

    #[inline]
    fn peek(&self, addr: u16) -> u8 {
        self.try_peek(addr).unwrap_or(self.open_bus)
    }

    #[inline]
    fn write(&mut self, addr: u16, value: u8) {
        let _ = self.try_write(addr, value);
    }
}

impl<D: IoDevice> Clocked for MemoryMap<D> {
    fn tick(&mut self, cycles: u64) -> BusSignals {
        let mut signals = BusSignals::EMPTY;
        for &index in &self.active_devices {
            signals |= self.devices[index].tick(cycles);
        }
        signals
    }
}
