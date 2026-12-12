use std::{collections::BTreeMap, fmt, ops::RangeInclusive};

use crate::{
    BankId, BankSwitchConfig, BusError, DeviceId, IoDevice, MemoryMap, RamId, RomImage,
    map::RegionKind,
    rom::{BankSwitchState, BankedRom},
};

/// Registers address ranges and validates their configuration before building a map.
pub struct MemoryMapBuilder<D: IoDevice = Box<dyn IoDevice>> {
    map: MemoryMap<D>,
    regions: BTreeMap<u16, (u16, RegionKind)>,
}

impl<D: IoDevice> fmt::Debug for MemoryMapBuilder<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryMapBuilder")
            .field("region_count", &self.regions.len())
            .field("device_count", &self.map.devices.len())
            .field("open_bus", &format_args!("{:#04x}", self.map.open_bus))
            .finish_non_exhaustive()
    }
}

impl<D: IoDevice> Default for MemoryMapBuilder<D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: IoDevice> MemoryMapBuilder<D> {
    /// Create an empty builder with an open bus value of `0xFF`.
    pub fn new() -> Self {
        Self {
            map: MemoryMap::empty(),
            regions: BTreeMap::new(),
        }
    }

    pub fn open_bus(&mut self, value: u8) -> &mut Self {
        self.map.open_bus = value;
        self
    }

    pub fn ram(&mut self, range: RangeInclusive<u16>) -> Result<&mut Self, BusError> {
        self.ram_with_id(range)?;
        Ok(self)
    }

    /// Map a zero-initialized RAM region and return a handle for direct slice access.
    pub fn ram_with_id(&mut self, range: RangeInclusive<u16>) -> Result<RamId, BusError> {
        let len = self.validate_range(&range)?;
        let id = RamId(self.map.rams.len() as u16);
        self.map.rams.push(vec![0; len]);
        self.register(range, RegionKind::Ram(id));
        Ok(id)
    }

    pub fn fixed_rom(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomImage,
    ) -> Result<&mut Self, BusError> {
        let expected = self.validate_range(&range)?;
        if rom.len() != expected {
            return Err(BusError::RomSizeMismatch {
                expected,
                actual: rom.len(),
            });
        }
        let index = self.map.fixed_roms.len() as u16;
        self.map.fixed_roms.push(rom);
        self.register(range, RegionKind::FixedRom(index));
        Ok(self)
    }

    /// Map a banked ROM with bank zero initially selected.
    pub fn banked_rom(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomImage,
        bank_size: usize,
    ) -> Result<BankId, BusError> {
        self.banked_rom_with_initial(range, rom, bank_size, 0)
    }

    /// Map the first bytes of each bank into the window and select `initial_bank`.
    pub fn banked_rom_with_initial(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomImage,
        bank_size: usize,
        initial_bank: usize,
    ) -> Result<BankId, BusError> {
        let window_size = self.validate_range(&range)?;
        let rom_size = rom.len();
        if rom.is_empty() || window_size > bank_size || !rom_size.is_multiple_of(bank_size) {
            return Err(BusError::InvalidBankSize {
                rom_size,
                bank_size,
                window_size,
            });
        }
        let bank_count = rom_size / bank_size;
        if initial_bank >= bank_count {
            return Err(BusError::InvalidInitialBank {
                initial_bank,
                bank_count,
            });
        }
        let id = BankId(self.map.banked_roms.len() as u16);
        self.map.banked_roms.push(BankedRom {
            image: rom,
            bank_size,
            initial_bank,
            active_bank: initial_bank,
        });
        self.register(range, RegionKind::BankedRom(id));
        Ok(id)
    }

    /// Map a single latch mirrored across an inclusive address range.
    pub fn bank_switch(
        &mut self,
        range: RangeInclusive<u16>,
        bank: BankId,
        cfg: BankSwitchConfig,
    ) -> Result<&mut Self, BusError> {
        self.validate_range(&range)?;
        if usize::from(bank.0) >= self.map.banked_roms.len() {
            return Err(BusError::InvalidBankId(bank));
        }
        if cfg.shift >= 8 || cfg.mask >> cfg.shift == 0 {
            return Err(BusError::InvalidBankSwitchConfig {
                mask: cfg.mask,
                shift: cfg.shift,
            });
        }
        let index = self.map.bank_switches.len() as u16;
        self.map.bank_switches.push(BankSwitchState {
            bank,
            config: cfg,
            latch: 0,
        });
        self.register(range, RegionKind::BankSwitch(index));
        Ok(self)
    }

    /// Map a bank-switch latch at one address.
    pub fn bank_switch_at(
        &mut self,
        addr: u16,
        bank: BankId,
        cfg: BankSwitchConfig,
    ) -> Result<&mut Self, BusError> {
        self.bank_switch(addr..=addr, bank, cfg)
    }

    pub fn io(&mut self, range: RangeInclusive<u16>, device: D) -> Result<DeviceId, BusError> {
        self.validate_range(&range)?;
        let id = DeviceId(self.map.devices.len() as u16);
        self.map.devices.push(device);
        self.register(range, RegionKind::Io(id));
        Ok(id)
    }

    /// Finalize the page table and sample device tick participation.
    pub fn build(mut self) -> MemoryMap<D> {
        for (start, (end, kind)) in self.regions {
            self.map.install_region(start, end, kind);
        }
        self.map.cache_active_devices();
        self.map
    }

    fn validate_range(&self, range: &RangeInclusive<u16>) -> Result<usize, BusError> {
        if range.is_empty() {
            return Err(BusError::InvalidRange {
                start: *range.start(),
                end: *range.end(),
            });
        }

        let (start, end) = (*range.start(), *range.end());
        // Existing regions are sorted and disjoint, so the last region that
        // starts at or before `end` also has the latest end among candidates.
        if let Some((&existing_start, &(existing_end, _))) = self.regions.range(..=end).next_back()
            && existing_end >= start
        {
            return Err(BusError::Overlap {
                new_range: range.clone(),
                existing_range: existing_start..=existing_end,
            });
        }
        Ok(usize::from(end) - usize::from(start) + 1)
    }

    fn register(&mut self, range: RangeInclusive<u16>, kind: RegionKind) {
        // Each validated region reserves at least one of the 65536 addresses.
        // Before registering it, its storage index therefore fits in a u16.
        self.regions.insert(*range.start(), (*range.end(), kind));
    }
}

impl MemoryMapBuilder<Box<dyn IoDevice>> {
    /// Box a peripheral for use in a heterogeneous memory map.
    pub fn io_boxed(
        &mut self,
        range: RangeInclusive<u16>,
        device: impl IoDevice + 'static,
    ) -> Result<DeviceId, BusError> {
        self.io(range, Box::new(device))
    }
}
