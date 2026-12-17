// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

use std::{collections::BTreeMap, fmt, ops::RangeInclusive};

use crate::{
    BankId, BankSwitchConfig, BusDevice, BusError, DeviceId, MemoryMap, RamId, RomId, RomImage,
    map::RegionKind,
    rom::{BankSwitchState, BankedRom, FixedRomView},
};

struct PendingRegion {
    end: u16,
    effective_start: u16,
    kind: RegionKind,
}

/// Registers address ranges and validates their configuration before building a map.
///
/// Ranges are inclusive. Empty or overlapping ranges return [`BusError`].
/// Failed registrations leave the builder unchanged. Creating RAM, ROM, a
/// banked window or a device returns a handle. Configuring existing resources
/// returns the builder for chaining. With debug assertions, foreign handles
/// return the corresponding invalid-handle error even if their index exists.
pub struct MemoryMapBuilder<D: BusDevice = Box<dyn BusDevice>> {
    map: MemoryMap<D>,
    regions: BTreeMap<u16, PendingRegion>,
    ram_data: Vec<u8>,
    rom_data: Vec<u8>,
}

impl<D: BusDevice> fmt::Debug for MemoryMapBuilder<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryMapBuilder")
            .field("region_count", &self.regions.len())
            .field("device_count", &self.map.devices.len())
            .field("open_bus", &format_args!("{:#04x}", self.map.open_bus))
            .finish_non_exhaustive()
    }
}

impl<D: BusDevice> Default for MemoryMapBuilder<D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: BusDevice> MemoryMapBuilder<D> {
    /// Create an empty builder with an open bus value of `0xFF`.
    pub fn new() -> Self {
        Self {
            map: MemoryMap::empty(),
            regions: BTreeMap::new(),
            ram_data: Vec::new(),
            rom_data: Vec::new(),
        }
    }

    /// Set the byte returned by unmapped reads and write-only latches.
    pub fn open_bus(&mut self, value: u8) -> &mut Self {
        self.map.open_bus = value;
        self
    }

    /// Map a zero-initialized RAM region and return a handle for direct slice access.
    pub fn ram(&mut self, range: RangeInclusive<u16>) -> Result<RamId, BusError> {
        let len = self.validate_range(&range)?;
        Ok(self.allocate_ram(range, len))
    }

    /// Repeat a zeroed physical RAM buffer across a CPU window.
    ///
    /// The first byte maps to offset zero. Any size from one through the
    /// window length is valid, including non-powers of two. The last copy
    /// can be partial. The returned handle exposes only the physical bytes.
    ///
    /// ```
    /// use mc68xx_bus::MemoryMapBuilder;
    /// let mut builder = MemoryMapBuilder::<()>::new();
    /// let ram = builder.mirrored_ram(0..=0x1fff, 0x800)?;
    /// builder.ram_view(0x8000..=0x80ff, ram, 0x700)?;
    /// let mut bus = builder.build();
    /// bus.write(0x1fff, 42);
    /// assert_eq!(bus.read(0x07ff), 42);
    /// assert_eq!(bus.peek(0x80ff), 42);
    /// assert_eq!(bus.ram(ram).len(), 0x800);
    /// # Ok::<(), mc68xx_bus::BusError>(())
    /// ```
    pub fn mirrored_ram(
        &mut self,
        range: RangeInclusive<u16>,
        size: usize,
    ) -> Result<RamId, BusError> {
        let window_size = self.validate_range(&range)?;
        if size == 0 || size > window_size {
            return Err(BusError::InvalidRamSize { size, window_size });
        }
        Ok(self.allocate_ram(range, size))
    }

    fn allocate_ram(&mut self, range: RangeInclusive<u16>, size: usize) -> RamId {
        let id = RamId(self.map.ram_ranges.len() as u16, self.map.id);
        let start = self.ram_data.len();
        self.ram_data.resize(start + size, 0);
        self.map.ram_ranges.push(start..start + size);
        self.register(range, RegionKind::Ram(id));
        id
    }

    /// Map another window into existing RAM, starting at physical byte `offset`.
    /// The whole view must fit without wrapping, even for mirrored RAM.
    pub fn ram_view(
        &mut self,
        range: RangeInclusive<u16>,
        ram: RamId,
        offset: usize,
    ) -> Result<&mut Self, BusError> {
        let window_size = self.validate_range(&range)?;
        let physical = ram
            .index(self.map.id)
            .and_then(|i| self.map.ram_ranges.get(i))
            .ok_or(BusError::InvalidRamId(ram))?;
        let ram_size = physical.len();
        if offset
            .checked_add(window_size)
            .is_none_or(|end| end > ram_size)
        {
            return Err(BusError::InvalidRamView {
                ram_size,
                offset,
                window_size,
            });
        }
        // Every validated view has at least one byte, so offset fits in u16.
        let start = range.start().wrapping_sub(offset as u16);
        self.register_with_effective_start(range, start, RegionKind::Ram(ram));
        Ok(self)
    }

    /// Register a ROM image once so it can be shared by fixed and banked views.
    pub fn rom(&mut self, rom: RomImage) -> RomId {
        let id = RomId(self.map.rom_ranges.len(), self.map.id);
        let start = self.rom_data.len();
        if self.rom_data.is_empty() {
            self.rom_data = rom.into_bytes();
        } else {
            self.rom_data.extend_from_slice(rom.as_slice());
        }
        self.map.rom_ranges.push(start..self.rom_data.len());
        id
    }

    /// Register and map an image exactly as long as the range.
    /// Returns its handle for inspection or additional views.
    pub fn fixed_rom(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomImage,
    ) -> Result<RomId, BusError> {
        let expected = self.validate_range(&range)?;
        if rom.len() != expected {
            return Err(BusError::RomSizeMismatch {
                expected,
                actual: rom.len(),
            });
        }
        let rom_id = self.rom(rom);
        let rom_base = self.map.rom_ranges[rom_id.0].start;
        let index = self.map.fixed_roms.len() as u16;
        self.map.fixed_roms.push(FixedRomView {
            base_offset: rom_base,
        });
        self.register(range, RegionKind::FixedRom(index));
        Ok(rom_id)
    }

    /// Map a fixed window starting at byte `offset` inside a registered ROM image.
    pub fn fixed_rom_view(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomId,
        offset: usize,
    ) -> Result<&mut Self, BusError> {
        let window_size = self.validate_range(&range)?;
        let Some(rom_range) = rom
            .index(self.map.id)
            .and_then(|i| self.map.rom_ranges.get(i))
            .cloned()
        else {
            return Err(BusError::InvalidRomId(rom));
        };
        let rom_len = rom_range.len();
        if offset
            .checked_add(window_size)
            .is_none_or(|end| end > rom_len)
        {
            return Err(BusError::InvalidRomView {
                rom_size: rom_len,
                offset,
                window_size,
            });
        }
        let index = self.map.fixed_roms.len() as u16;
        self.map.fixed_roms.push(FixedRomView {
            base_offset: rom_range.start + offset,
        });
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
        let bank_count = validate_bank_params(rom.len(), bank_size, window_size, initial_bank)?;
        let rom_id = self.rom(rom);
        let rom_base = self.map.rom_ranges[rom_id.0].start;
        let id = BankId(self.map.banked_roms.len() as u16, self.map.id);
        self.map.banked_roms.push(BankedRom {
            rom_base,
            bank_size,
            bank_count,
            initial_bank,
            active_bank: initial_bank,
            active_base: rom_base + initial_bank * bank_size,
        });
        self.register(range, RegionKind::BankedRom(id));
        Ok(id)
    }

    /// Map a banked window over a registered ROM image with bank zero selected.
    pub fn banked_rom_view(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomId,
        bank_size: usize,
    ) -> Result<BankId, BusError> {
        self.banked_rom_view_with_initial(range, rom, bank_size, 0)
    }

    /// Map a banked window over a registered ROM image and select `initial_bank`.
    pub fn banked_rom_view_with_initial(
        &mut self,
        range: RangeInclusive<u16>,
        rom: RomId,
        bank_size: usize,
        initial_bank: usize,
    ) -> Result<BankId, BusError> {
        let window_size = self.validate_range(&range)?;
        let Some(rom_range) = rom
            .index(self.map.id)
            .and_then(|i| self.map.rom_ranges.get(i))
            .cloned()
        else {
            return Err(BusError::InvalidRomId(rom));
        };
        let bank_count =
            validate_bank_params(rom_range.len(), bank_size, window_size, initial_bank)?;
        let id = BankId(self.map.banked_roms.len() as u16, self.map.id);
        self.map.banked_roms.push(BankedRom {
            rom_base: rom_range.start,
            bank_size,
            bank_count,
            initial_bank,
            active_bank: initial_bank,
            active_base: rom_range.start + initial_bank * bank_size,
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
        if bank
            .index(self.map.id)
            .is_none_or(|i| i >= self.map.banked_roms.len())
        {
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

    /// Register a device without assigning an address range.
    ///
    /// Use [`Self::map_device`] for each window. Even unmapped devices
    /// receive resets and tick unless they opt out.
    ///
    /// # Panics
    /// Panics if the builder already holds 65,536 devices.
    pub fn add_device(&mut self, device: D) -> DeviceId {
        let id = DeviceId(
            u16::try_from(self.map.devices.len()).expect("too many bus devices"),
            self.map.id,
        );
        self.map.devices.push(device);
        id
    }

    /// Register a device and map it with offset zero at the start of the range.
    /// The device is registered only if the range is valid.
    ///
    /// # Panics
    /// Panics at the same device limit as [`Self::add_device`].
    pub fn device(&mut self, range: RangeInclusive<u16>, device: D) -> Result<DeviceId, BusError> {
        self.device_mirrored(range, device, u16::MAX)
    }

    /// Register a device and mask its window-relative offsets.
    /// For example, mask `3` repeats four registers throughout the window.
    /// See [`Self::map_device_masked`] to reuse a registered device.
    ///
    /// # Panics
    /// Panics at the same device limit as [`Self::add_device`].
    pub fn device_mirrored(
        &mut self,
        range: RangeInclusive<u16>,
        device: D,
        mask: u16,
    ) -> Result<DeviceId, BusError> {
        self.validate_range(&range)?;
        let id = self.add_device(device);
        self.register(range, RegionKind::Device { id, mask });
        Ok(id)
    }

    /// Map a registered device, passing `base_offset + (address - range.start())`
    /// to its access methods. Use zero for relative offsets or the range start
    /// to preserve CPU addresses across multiple windows.
    ///
    /// Regardless of how many ranges reference the device, `reset()` runs once
    /// per device, and `tick()` runs once per call unless the device opts out via
    /// [`BusDevice::participates_in_tick`].
    pub fn map_device(
        &mut self,
        range: RangeInclusive<u16>,
        device: DeviceId,
        base_offset: u16,
    ) -> Result<&mut Self, BusError> {
        self.device_window(range, device, base_offset, u16::MAX)
    }

    /// Map a registered device at offset `(address - range.start()) & mask`.
    ///
    /// Zero selects a single register throughout the window. Sparse masks
    /// preserve the selected bits in place. Each window can decode different
    /// address lines without duplicating device state, resets or ticks.
    pub fn map_device_masked(
        &mut self,
        range: RangeInclusive<u16>,
        device: DeviceId,
        mask: u16,
    ) -> Result<&mut Self, BusError> {
        self.device_window(range, device, 0, mask)
    }

    fn device_window(
        &mut self,
        range: RangeInclusive<u16>,
        device: DeviceId,
        base_offset: u16,
        mask: u16,
    ) -> Result<&mut Self, BusError> {
        let window_size = self.validate_range(&range)?;
        if device
            .index(self.map.id)
            .is_none_or(|i| i >= self.map.devices.len())
        {
            return Err(BusError::InvalidDeviceId(device));
        }
        if usize::from(base_offset) + window_size > usize::from(u16::MAX) + 1 {
            return Err(BusError::InvalidDeviceOffset {
                base_offset,
                window_size,
            });
        }
        let effective_start = (*range.start()).wrapping_sub(base_offset);
        self.register_with_effective_start(
            range,
            effective_start,
            RegionKind::Device { id: device, mask },
        );
        Ok(self)
    }

    /// Finalize the page table and sample device tick participation.
    pub fn build(mut self) -> MemoryMap<D> {
        self.map.ram_data = self.ram_data.into_boxed_slice();
        self.map.rom_data = self.rom_data.into_boxed_slice();
        for (start, region) in self.regions {
            self.map
                .install_region(start, region.end, region.effective_start, region.kind);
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
        if let Some((&existing_start, existing)) = self.regions.range(..=end).next_back()
            && existing.end >= start
        {
            return Err(BusError::Overlap {
                new_range: range.clone(),
                existing_range: existing_start..=existing.end,
            });
        }
        Ok(usize::from(end) - usize::from(start) + 1)
    }

    fn register(&mut self, range: RangeInclusive<u16>, kind: RegionKind) {
        let start = *range.start();
        self.register_with_effective_start(range, start, kind);
    }

    fn register_with_effective_start(
        &mut self,
        range: RangeInclusive<u16>,
        effective_start: u16,
        kind: RegionKind,
    ) {
        // Each validated region reserves at least one of the 65536 addresses.
        // Before registering it, its storage index therefore fits in a u16.
        self.regions.insert(
            *range.start(),
            PendingRegion {
                end: *range.end(),
                effective_start,
                kind,
            },
        );
    }
}

fn validate_bank_params(
    rom_size: usize,
    bank_size: usize,
    window_size: usize,
    initial_bank: usize,
) -> Result<usize, BusError> {
    if rom_size == 0
        || bank_size == 0
        || window_size > bank_size
        || !rom_size.is_multiple_of(bank_size)
    {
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
    Ok(bank_count)
}

impl MemoryMapBuilder<Box<dyn BusDevice>> {
    /// Box a bus device for use in a heterogeneous memory map.
    pub fn device_boxed(
        &mut self,
        range: RangeInclusive<u16>,
        device: impl BusDevice + 'static,
    ) -> Result<DeviceId, BusError> {
        self.device(range, Box::new(device))
    }
}
