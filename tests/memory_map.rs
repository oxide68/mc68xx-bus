// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

use mc68xx_bus::BusSignals;
use mc68xx_bus::{
    BankId, BankSwitchConfig, BusAccess, BusDevice, BusError, BusFault, BusFaultKind, DeviceFault,
    DeviceId, MemoryMap, MemoryMapBuilder, RamId, RomId, RomImage,
};
#[cfg(feature = "mc6809")]
use mc6809_core::{Clocked, Cpu};

#[derive(Clone, Default)]
struct Device {
    active: bool,
    clocked: bool,
    pins: BusSignals,
    pins_on_reset: Option<BusSignals>,
    cycles: u64,
    samples: usize,
    reads: usize,
    resets: usize,
    last_write: Option<(u16, u8)>,
}

impl BusDevice for Device {
    fn read(&mut self, offset: u16) -> u8 {
        self.reads += 1;
        self.peek(offset)
    }

    fn peek(&self, offset: u16) -> u8 {
        match self.last_write {
            Some((register, value)) if register == offset => value,
            _ => offset as u8,
        }
    }

    fn write(&mut self, offset: u16, value: u8) {
        self.last_write = Some((offset, value));
    }

    fn reset(&mut self) {
        self.resets += 1;
        self.cycles = 0;
        self.last_write = None;
        if let Some(pins) = self.pins_on_reset {
            self.pins = pins;
        }
    }

    fn participates_in_tick(&self) -> bool {
        self.active
    }

    fn tick(&mut self, cycles: u64) -> BusSignals {
        self.samples += 1;
        if self.clocked {
            self.cycles += cycles;
        }
        self.pins
    }
}

#[test]
fn full_address_space_ram_zeroes_and_wraps_word_access() {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.ram(0..=u16::MAX).unwrap();
    let mut map = builder.build();
    assert_eq!(map.read_word(u16::MAX), 0);
    map.write_word(u16::MAX, 0x1234);
    assert_eq!(map.peek(u16::MAX), 0x12);
    assert_eq!(map.read(0), 0x34);
    map.reset();
    assert_eq!(map.read_word(u16::MAX), 0x1234);
    map.clear_ram();
    assert_eq!(map.read_word(u16::MAX), 0);
}

#[test]
fn mixed_and_full_pages_preserve_region_offsets() {
    let mut builder = MemoryMapBuilder::<Device>::new();
    builder.open_bus(0xE7);
    builder.ram(0x8001..=0x8001).unwrap();
    builder
        .fixed_rom(0x8002..=0x8003, RomImage::from_bytes([0xAE, 0xFC]))
        .unwrap();
    builder
        .fixed_rom(
            0x90FE..=0x9200,
            RomImage::from_bytes((0..259).map(|offset| offset as u8).collect::<Vec<_>>()),
        )
        .unwrap();
    let dev = builder.device(0x80FE..=0x8101, Device::default()).unwrap();
    let full_dev = builder.device(0xA0FF..=0xA200, Device::default()).unwrap();
    let mut map = builder.build();

    assert_eq!(map.read(0x8000), 0xE7);
    map.write(0x8000, 0);
    assert_eq!(map.peek(0x8000), 0xE7);
    map.write(0x8001, 0xBA);
    assert_eq!(map.read(0x8001), 0xBA);
    map.write(0x8002, 0x99);
    assert_eq!(map.read_word(0x8002), 0xAEFC);
    assert_eq!(map.peek(0x8004), 0xE7);

    for (addr, offset) in (0x80FE..=0x8101).zip(0..4) {
        assert_eq!(map.peek(addr), offset);
    }
    assert_eq!(map.device(dev).reads, 0);
    assert_eq!(map.read(0x8100), 2);
    assert_eq!(map.device(dev).reads, 1);
    map.write(0x8101, 0x42);
    assert_eq!(map.device(dev).last_write, Some((3, 0x42)));
    assert_eq!(map.peek(0x8101), 0x42);
    assert_eq!(map.peek(0x8102), 0xE7);

    for (addr, expected) in [(0x90FE, 0), (0x9100, 2), (0x91FF, 1), (0x9200, 2)] {
        assert_eq!(map.peek(addr), expected);
    }
    map.write(0xA1FF, 0x5C);
    assert_eq!(map.device(full_dev).last_write, Some((0x100, 0x5C)));
    assert_eq!(map.read(0xA1FF), 0x5C);
}

#[test]
fn bank_windows_and_independent_mirrored_latches() {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.open_bus(0xE7);
    let mut image = [vec![0x11; 512], vec![0x22; 512], vec![0x33; 512]].concat();
    image[2 * 512 + 259] = 0xD5;
    image[2 * 512 + 260] = 0xC4;
    let bank = builder
        .banked_rom_with_initial(0x41FE..=0x4301, RomImage::from_bytes(image), 512, 2)
        .unwrap();
    builder
        .bank_switch(
            0x7FFF..=0x8100,
            bank,
            BankSwitchConfig::bitfield(0x2A, 1, true),
        )
        .unwrap()
        .bank_switch_at(0x8101, bank, BankSwitchConfig::write_only(0x07))
        .unwrap()
        .bank_switch_at(0x8102, bank, BankSwitchConfig::read_write(0x07))
        .unwrap();
    let mut map = builder.build();
    assert_eq!(map.bank_count(bank), 3);
    assert_eq!(map.active_bank(bank), 2);
    assert_eq!(map.peek(0x8001), 0);
    for (addr, expected) in [
        (0x41FE, 0x33),
        (0x4200, 0x33),
        (0x42FF, 0x33),
        (0x4301, 0xD5),
    ] {
        assert_eq!(map.read(addr), expected);
        map.write(addr, 0);
        assert_eq!(map.peek(addr), expected);
    }
    assert_eq!(map.peek(0x4302), 0xE7);

    map.write(0x8000, 0xFF); // 0x2A >> 1 = 21, which wraps to bank 0.
    assert_eq!(map.active_bank(bank), 0);
    assert_eq!(map.peek(0x4200), 0x11);
    assert_eq!(map.peek(0x7FFF), 0x2A);
    assert_eq!(map.read(0x8100), 0x2A);
    assert_eq!(map.peek(0x8102), 0);

    map.set_bank(bank, 4);
    assert_eq!(map.active_bank(bank), 1);
    assert_eq!(map.peek(0x8000), 0x2A);
    map.write(0x8102, 6);
    assert_eq!(map.active_bank(bank), 0);
    assert_eq!(map.peek(0x8102), 6);
    map.write(0x8101, 4);
    assert_eq!(map.active_bank(bank), 1);
    assert_eq!(map.read(0x8101), 0xE7);
    assert_eq!(map.peek(0x8101), 0xE7);

    map.reset();
    assert_eq!(map.active_bank(bank), 2);
    assert_eq!(map.peek(0x8000), 0);
    assert_eq!(map.peek(0x8102), 0);
    assert_eq!(map.peek(0x4200), 0x33);
}

#[test]
fn empty_ranges_are_rejected_eagerly_by_every_mapping_method() {
    let mut builder = MemoryMapBuilder::<()>::new();
    let bank = builder
        .banked_rom(0..=0, RomImage::from_bytes([0x77]), 1)
        .unwrap();
    let rom_id = builder.rom(RomImage::from_bytes([0x55]));
    let dev = builder.device(0x10..=0x10, ()).unwrap();
    let ram = builder.ram(0x20..=0x20).unwrap();
    let mut exhausted = u16::MAX..=u16::MAX;
    assert_eq!(exhausted.next(), Some(u16::MAX));

    for range in [std::ops::RangeInclusive::new(1, 0), exhausted] {
        let is_invalid = |error: Option<BusError>| {
            assert!(matches!(
                error,
                Some(BusError::InvalidRange { start, end })
                    if start == *range.start() && end == *range.end()
            ));
        };
        is_invalid(builder.ram(range.clone()).err());
        is_invalid(builder.ram_view(range.clone(), ram, 0).err());
        is_invalid(builder.mirrored_ram(range.clone(), 1).err());
        is_invalid(builder.device_mirrored(range.clone(), (), 3).err());
        is_invalid(builder.map_device_masked(range.clone(), dev, 3).err());
        is_invalid(builder.fixed_rom_view(range.clone(), rom_id, 0).err());
        is_invalid(builder.banked_rom_view(range.clone(), rom_id, 1).err());
        is_invalid(builder.map_device(range.clone(), dev, 0).err());
        is_invalid(
            builder
                .fixed_rom(range.clone(), RomImage::from_bytes([]))
                .err(),
        );
        is_invalid(
            builder
                .banked_rom(range.clone(), RomImage::from_bytes([]), 0)
                .err(),
        );
        is_invalid(
            builder
                .bank_switch(range.clone(), bank, BankSwitchConfig::write_only(0))
                .err(),
        );
        is_invalid(builder.device(range.clone(), ()).err());
    }
}

#[test]
fn eager_validation_leaves_builder_usable_after_errors() {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.ram(0x100..=0x1FF).unwrap();
    builder.device(0x301..=0x301, ()).unwrap();
    assert!(matches!(
        builder
            .fixed_rom(0x100..=0x100, RomImage::from_bytes([0]))
            .err(),
        Some(BusError::Overlap { new_range, existing_range })
            if new_range == (0x100..=0x100) && existing_range == (0x100..=0x1FF)
    ));
    assert!(matches!(
        builder.ram(0x300..=0x302).err(),
        Some(BusError::Overlap { new_range, existing_range })
            if new_range == (0x300..=0x302) && existing_range == (0x301..=0x301)
    ));
    assert!(matches!(
        builder.fixed_rom(0..=1, RomImage::from_bytes([0])).err(),
        Some(BusError::RomSizeMismatch {
            expected: 2,
            actual: 1
        })
    ));

    for (rom_size, bank_size, window_size) in [(0, 1, 1), (4, 0, 1), (5, 2, 1), (4, 2, 3)] {
        let rom = RomImage::from_bytes(vec![0; rom_size]);
        assert!(matches!(
            builder.banked_rom(0..=(window_size as u16 - 1), rom, bank_size),
            Err(BusError::InvalidBankSize { rom_size: r, bank_size: b, window_size: w })
                if (r, b, w) == (rom_size, bank_size, window_size)
        ));
    }
    assert!(matches!(
        builder.banked_rom_with_initial(0..=1, RomImage::from_bytes([0; 4]), 2, 2),
        Err(BusError::InvalidInitialBank {
            initial_bank: 2,
            bank_count: 2
        })
    ));
    let foreign_bank = MemoryMapBuilder::<()>::new()
        .banked_rom(0..=0, RomImage::from_bytes([0]), 1)
        .unwrap();
    assert!(matches!(
        builder.bank_switch_at(2, foreign_bank, BankSwitchConfig::write_only(1)),
        Err(BusError::InvalidBankId(id)) if id == foreign_bank
    ));
    let bank = builder
        .banked_rom(0..=1, RomImage::from_bytes([1, 2, 3, 4]), 2)
        .unwrap();
    for (mask, shift) in [(0, 0), (0xFF, 8), (1, 1)] {
        assert!(matches!(
            builder.bank_switch_at(2, bank, BankSwitchConfig::bitfield(mask, shift, true)),
            Err(BusError::InvalidBankSwitchConfig { mask: m, shift: s })
                if (m, s) == (mask, shift)
        ));
    }
    builder
        .bank_switch_at(2, bank, BankSwitchConfig::write_only(1))
        .unwrap();
    let mut map = builder.build();
    assert_eq!(map.peek(0xFFFF), 0xFF);
    assert_eq!(map.read_word(0), 0x0102);
    map.write(2, 1);
    assert_eq!(map.read_word(0), 0x0304);
}

#[test]
fn tick_filters_devices_and_delivers_chunk_independent_pin_snapshots() {
    fn assert_traits<T: Send + Sync + Clone>() {}
    assert_traits::<MemoryMap<()>>();
    assert_traits::<MemoryMap<Device>>();
    assert_eq!(
        MemoryMapBuilder::<()>::new().build().tick_devices(0),
        BusSignals::EMPTY
    );

    let mut builder = MemoryMapBuilder::new();
    let timer = builder
        .device(
            0..=0,
            Device {
                active: true,
                clocked: true,
                pins: BusSignals::FIRQ,
                ..Device::default()
            },
        )
        .unwrap();
    let irq = builder
        .device(
            1..=1,
            Device {
                active: true,
                pins: BusSignals::IRQ,
                ..Device::default()
            },
        )
        .unwrap();
    let passive = builder
        .device(
            2..=2,
            Device {
                pins: BusSignals::NMI,
                ..Device::default()
            },
        )
        .unwrap();
    let mut map = builder.build();
    let mut batched = map.clone();
    let expected = BusSignals::FIRQ | BusSignals::IRQ;
    assert_eq!(map.tick_devices(0), expected);
    assert_eq!(map.device(timer).cycles, 0);
    assert_eq!(map.device(irq).samples, 1);
    for _ in 0..5 {
        assert_eq!(map.tick_devices(1), expected);
    }
    assert_eq!(batched.tick_devices(5), expected);
    assert_eq!(map.device(timer).cycles, 5);
    assert_eq!(map.device(timer).cycles, batched.device(timer).cycles);
    assert_eq!(map.device(irq).cycles, 0);
    assert_eq!(map.device(passive).samples, 0);

    map.device_mut(irq).pins = BusSignals::EMPTY;
    assert_eq!(map.tick_devices(0), BusSignals::FIRQ);
    map.reset();
    for id in [timer, irq, passive] {
        assert_eq!(map.device(id).resets, 1);
        assert_eq!(map.device(id).cycles, 0);
    }
    assert_eq!(map.tick_devices(0), BusSignals::FIRQ);
}

#[test]
fn boxed_devices_forward_memory_calls_and_timing() {
    let mut builder = MemoryMapBuilder::new();
    let id = builder
        .device_boxed(
            0x1010..=0x1011,
            Device {
                active: true,
                pins: BusSignals::IRQ,
                ..Device::default()
            },
        )
        .unwrap();
    builder.device(0x2000..=0x2000, Box::new(())).unwrap();
    let mut map: MemoryMap = builder.build();
    map.write(0x1011, 0xA7);
    assert_eq!(map.read(0x1011), 0xA7);
    assert_eq!(map.device(id).peek(1), 0xA7);
    assert_eq!(map.tick_devices(0), BusSignals::IRQ);
    assert_eq!(map.read(0x2000), 0xFF);
    map.reset();
    assert_eq!(map.peek(0x1011), 1);
}

#[test]
fn boxed_devices_preserve_send_and_sync_bounds() {
    fn assert_send<T: Send>() {}
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send::<MemoryMap<Box<dyn BusDevice + Send>>>();
    assert_send_sync::<MemoryMap<Box<dyn BusDevice + Send + Sync>>>();
    assert_send_sync::<MemoryMap<Box<Device>>>();
}

#[test]
fn debug_summarizes_maps_and_builders_with_boxed_devices() {
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(0xE7).ram(0..=0xFF).unwrap();
    builder
        .device_boxed(
            0x100..=0x100,
            Device {
                active: true,
                ..Device::default()
            },
        )
        .unwrap();

    let error = builder.ram(0..=0).unwrap_err();
    assert!(matches!(error, BusError::Overlap { .. }));
    let summary = format!("{builder:?}");
    assert!(summary.starts_with("MemoryMapBuilder {"));
    assert!(summary.contains("region_count: 2"));
    assert!(summary.contains("device_count: 1"));
    assert!(summary.contains("open_bus: 0xe7"));

    let map = builder.build();
    let summary = format!("{map:?}");
    assert!(summary.starts_with("MemoryMap {"));
    assert!(summary.contains("ram_regions: 1"));
    assert!(summary.contains("device_count: 1"));
    assert!(summary.contains("active_device_count: 1"));
    assert!(summary.contains("open_bus: 0xe7"));
}

#[test]
#[cfg(feature = "mc6809")]
fn cpu_mmio_write_precedes_the_full_instruction_tick() {
    let mut builder = MemoryMapBuilder::new();
    builder
        .fixed_rom(0x1000..=0x1002, RomImage::from_bytes([0xB7, 0x20, 0x00])) // STA $2000
        .unwrap();
    let timer = builder
        .device(
            0x2000..=0x2000,
            Device {
                active: true,
                clocked: true,
                ..Device::default()
            },
        )
        .unwrap();
    let mut map = builder.build();
    let mut cpu = Cpu::new();
    cpu.registers_mut().pc = 0x1000;
    cpu.registers_mut().set_a(0xAC);

    let cycles = cpu.step(&mut map);
    assert_eq!(cycles, 5);
    assert_eq!(map.device(timer).last_write, Some((0, 0xAC)));
    assert_eq!(map.device(timer).cycles, 0);
    cpu.apply_signals(map.tick(cycles));
    assert_eq!(map.device(timer).cycles, 5);
}

#[test]
#[cfg(feature = "mc6809")]
fn reset_release_fetches_vector_after_the_board_restores_banks() {
    let mut builder = MemoryMapBuilder::new();
    let bank = builder
        .banked_rom_with_initial(
            0xFFFE..=0xFFFF,
            RomImage::from_bytes([0x12, 0x34, 0xAB, 0xCD]),
            2,
            1,
        )
        .unwrap();
    let reset = builder
        .device(
            0..=0,
            Device {
                active: true,
                clocked: true,
                ..Device::default()
            },
        )
        .unwrap();
    let mut map = builder.build();
    let mut cpu = Cpu::new();
    map.set_bank(bank, 0);
    map.reset();
    cpu.apply_signals(map.tick(0));
    cpu.reset(&mut map);
    assert_eq!(cpu.registers().pc, 0xABCD);

    map.device_mut(reset).pins = BusSignals::RESET;
    cpu.apply_signals(map.tick(0));
    assert_eq!(cpu.step(&mut map), 1);
    map.set_bank(bank, 0);
    assert_eq!(map.peek(0xFFFE), 0x12);

    map.device_mut(reset).pins = BusSignals::EMPTY;
    assert_eq!(map.tick_devices(1), BusSignals::EMPTY);
    assert_eq!(map.device(reset).cycles, 1);
    map.device_mut(reset).pins_on_reset = Some(BusSignals::RESET);
    map.reset();
    assert_eq!(map.device(reset).cycles, 0);
    cpu.apply_signals(map.tick(0));
    assert_eq!(cpu.step(&mut map), 1);

    map.device_mut(reset).pins = BusSignals::EMPTY;
    map.device_mut(reset).pins_on_reset = None;
    assert_eq!(map.tick_devices(1), BusSignals::EMPTY);
    map.reset();
    cpu.apply_signals(map.tick(0));
    assert_eq!(cpu.step(&mut map), 6); // MC6809 reset-vector fetch
    assert_eq!(cpu.registers().pc, 0xABCD);
}

#[test]
fn rom_image_converts_and_compares_bytes() {
    let bytes = vec![0x12, 0x34, 0x56];
    let image = RomImage::from(bytes.clone());
    assert_eq!(image.as_ref(), bytes.as_slice());
    assert_eq!(image, RomImage::from_bytes([0x12, 0x34, 0x56]));
    assert_ne!(image, RomImage::from_bytes([0x12, 0x34, 0x57]));
}

#[test]
fn rom_image_loads_bytes_and_preserves_io_errors() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let image = RomImage::from_file(&path).unwrap();
    assert!(!image.is_empty());
    assert_eq!(image.len(), image.as_slice().len());
    assert_eq!(image.as_slice(), std::fs::read(&path).unwrap());
    let error = RomImage::from_file(path.join("not-a-file")).unwrap_err();
    assert!(matches!(error, BusError::Io(_)));
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn ram_handles_expose_backing_slices_for_host_access() {
    let mut builder = MemoryMapBuilder::<()>::new();
    let work = builder.ram(0x0000..=0x0003).unwrap();
    let nvram = builder.ram(0x1000..=0x1002).unwrap();
    let mut map = builder.build();

    assert_eq!(map.ram(work), &[0, 0, 0, 0]);
    assert_eq!(map.ram(nvram), &[0, 0, 0]);

    map.ram_mut(work).copy_from_slice(&[0x10, 0x20, 0x30, 0x40]);
    map.ram_mut(nvram).copy_from_slice(&[0xAA, 0xBB, 0xCC]);
    assert_eq!(map.read_word(0x0000), 0x1020);
    assert_eq!(map.peek(0x1002), 0xCC);

    map.write(0x0002, 0x99);
    map.write(0x1001, 0x55);
    assert_eq!(map.ram(work), &[0x10, 0x20, 0x99, 0x40]);
    assert_eq!(map.ram(nvram), &[0xAA, 0x55, 0xCC]);

    map.reset();
    assert_eq!(map.ram(work), &[0x10, 0x20, 0x99, 0x40]);
    assert_eq!(map.ram(nvram), &[0xAA, 0x55, 0xCC]);

    map.clear_ram();
    assert_eq!(map.ram(work), &[0, 0, 0, 0]);
    assert_eq!(map.ram(nvram), &[0, 0, 0]);
}

fn foreign_ram_id() -> RamId {
    MemoryMapBuilder::<()>::new().ram(0..=0).unwrap()
}

fn foreign_rom_id() -> RomId {
    MemoryMapBuilder::<()>::new().rom(RomImage::from_bytes([0xAB]))
}

#[test]
fn map_device_shares_one_device_across_ranges_with_offsets() {
    let mut builder = MemoryMapBuilder::new();
    let dev = builder
        .device(
            0x3FBC..=0x3FBF,
            Device {
                active: true,
                clocked: true,
                pins: BusSignals::IRQ,
                ..Device::default()
            },
        )
        .unwrap();
    // Mirror the same 4 registers at offset 0.
    builder.map_device(0x3FC0..=0x3FC3, dev, 0).unwrap();
    // Window where base_offset > start (exercises wrapping_sub) and spans a page boundary.
    builder.map_device(0x00FE..=0x0101, dev, 0x1000).unwrap();
    // Full-page aliased window.
    builder.map_device(0x9000..=0x90FF, dev, 0x2000).unwrap();
    // Maximum valid u16 offset on a 1-byte window.
    builder.map_device(0xA000..=0xA000, dev, u16::MAX).unwrap();

    // Reject unknown DeviceId and overflowing offsets without corrupting the builder.
    let foreign_dev = MemoryMapBuilder::<Device>::new()
        .device(0..=0, Device::default())
        .unwrap();
    let mut empty_builder = MemoryMapBuilder::<Device>::new();
    assert!(matches!(
        empty_builder.map_device(0..=0, foreign_dev, 0),
        Err(BusError::InvalidDeviceId(id)) if id == foreign_dev
    ));
    assert!(matches!(
        builder.map_device(0xB000..=0xB001, dev, u16::MAX),
        Err(BusError::InvalidDeviceOffset {
            base_offset: u16::MAX,
            window_size: 2,
        })
    ));

    let mut map = builder.build();

    // Primary and mirrored windows hit the same register offset 2.
    map.write(0x3FBE, 0x77);
    assert_eq!(map.device(dev).last_write, Some((2, 0x77)));
    assert_eq!(map.read(0x3FC2), 0x77);
    assert_eq!(map.device(dev).reads, 1);

    // Cross-page alias with base_offset > start.
    map.write(0x0100, 0x33);
    assert_eq!(map.device(dev).last_write, Some((0x1002, 0x33)));
    assert_eq!(map.peek(0x0100), 0x33);

    // Full-page alias.
    map.write(0x907F, 0x44);
    assert_eq!(map.device(dev).last_write, Some((0x207F, 0x44)));

    // Max u16 offset.
    map.write(0xA000, 0x55);
    assert_eq!(map.device(dev).last_write, Some((u16::MAX, 0x55)));
    assert_eq!(map.peek(0xA000), 0x55);

    // Tick and reset still run once for the shared device.
    assert_eq!(map.tick_devices(7), BusSignals::IRQ);
    assert_eq!(map.device(dev).samples, 1);
    assert_eq!(map.device(dev).cycles, 7);
    map.reset();
    assert_eq!(map.device(dev).resets, 1);
}

#[test]
fn shared_rom_supports_fixed_and_banked_views_without_copying() {
    let mut bytes = Vec::with_capacity(4 * 512);
    for bank in 0u8..4 {
        let mut page = vec![bank * 0x10; 512];
        page[0] = bank;
        page[511] = 0xF0 | bank;
        bytes.extend_from_slice(&page);
    }

    let mut builder = MemoryMapBuilder::<()>::new();
    let rom = builder.rom(RomImage::from_bytes(bytes.clone()));
    // Fixed tail view (last 2 banks = 1024 bytes) + banked view over the same ROM.
    builder.fixed_rom_view(0x8000..=0x83FF, rom, 1024).unwrap();
    let bank = builder
        .banked_rom_view_with_initial(0x4000..=0x41FF, rom, 512, 3)
        .unwrap();
    builder
        .bank_switch_at(0x3FFC, bank, BankSwitchConfig::read_write(0x03))
        .unwrap();

    // Validation on ROM views leaves the builder usable.
    assert!(matches!(
        builder.fixed_rom_view(0x9000..=0x9001, rom, bytes.len() - 1),
        Err(BusError::InvalidRomView {
            rom_size: 2048,
            offset: 2047,
            window_size: 2,
        })
    ));
    assert!(matches!(
        builder.fixed_rom_view(0x9000..=0x9000, rom, usize::MAX),
        Err(BusError::InvalidRomView {
            rom_size: 2048,
            offset: usize::MAX,
            window_size: 1,
        })
    ));
    let mut other = MemoryMapBuilder::<()>::new();
    assert!(matches!(
        other.fixed_rom_view(0..=0, rom, 0),
        Err(BusError::InvalidRomId(id)) if id == rom
    ));
    assert!(matches!(
        other.banked_rom_view(0..=0, rom, 1),
        Err(BusError::InvalidRomId(id)) if id == rom
    ));

    let mut map = builder.build();
    assert_eq!(map.rom(rom), bytes.as_slice());
    assert!(format!("{map:?}").contains("rom_images: 1"));

    // Bank 3 in banked window matches second half of fixed tail view.
    assert_eq!(map.peek(0x4000), 3);
    assert_eq!(map.peek(0x41FF), 0xF3);
    assert_eq!(map.peek(0x8200), 3);
    assert_eq!(map.peek(0x83FF), 0xF3);

    // Switch to bank 0 and verify fixed tail view is unchanged.
    map.write(0x3FFC, 0);
    assert_eq!(map.peek(0x4000), 0);
    assert_eq!(map.peek(0x41FF), 0xF0);
    assert_eq!(map.peek(0x8000), 2);
    assert_eq!(map.peek(0x83FF), 0xF3);
}

#[test]
fn try_access_methods_distinguish_mapped_from_unmapped() {
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(0xFF);
    builder.ram(0x0000..=0x0003).unwrap();
    builder
        .fixed_rom(0x8000..=0x8001, RomImage::from_bytes([0xFF, 0x42]))
        .unwrap();
    let bank = builder
        .banked_rom(0x4000..=0x4000, RomImage::from_bytes([0x11, 0x22]), 1)
        .unwrap();
    builder
        .bank_switch_at(0x3FFC, bank, BankSwitchConfig::write_only(0x01))
        .unwrap();
    let dev = builder.device(0x2000..=0x2000, Device::default()).unwrap();

    let mut map = builder.build();

    // Unmapped address.
    assert_eq!(map.try_peek(0x5000), None);
    assert_eq!(map.try_read(0x5000), None);
    assert!(!map.try_write(0x5000, 0x12));
    assert_eq!(map.peek(0x5000), 0xFF);

    // Mapped RAM holding the open-bus byte 0xFF is still Some(0xFF).
    assert!(map.try_write(0x0000, 0xFF));
    assert_eq!(map.try_peek(0x0000), Some(0xFF));
    assert_eq!(map.try_read(0x0000), Some(0xFF));

    // Mapped ROM writes succeed as mapped no-ops.
    assert_eq!(map.try_peek(0x8000), Some(0xFF));
    assert!(map.try_write(0x8000, 0x00));
    assert_eq!(map.try_read(0x8000), Some(0xFF));
    assert!(map.try_write(0x4000, 0x99));
    assert_eq!(map.try_read(0x4000), Some(0x11));

    // Write-only bank switch register is mapped, so reads return Some(open_bus).
    assert_eq!(map.try_peek(0x3FFC), Some(0xFF));
    assert_eq!(map.try_read(0x3FFC), Some(0xFF));
    assert!(map.try_write(0x3FFC, 1));
    assert_eq!(map.try_peek(0x4000), Some(0x22));

    // Mapped BusDevice: try_peek is side-effect-free, try_read applies side effects.
    assert!(map.try_write(0x2000, 0xAB));
    assert_eq!(map.try_peek(0x2000), Some(0xAB));
    assert_eq!(map.device(dev).reads, 0);
    assert_eq!(map.try_read(0x2000), Some(0xAB));
    assert_eq!(map.device(dev).reads, 1);
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "RomId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "RomId is out of bounds for this MemoryMap")
)]
fn rom_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new().build().rom(foreign_rom_id());
}

fn foreign_bank_id() -> BankId {
    MemoryMapBuilder::<()>::new()
        .banked_rom(0..=0, RomImage::from_bytes([0xAB]), 1)
        .unwrap()
}

fn foreign_device_id() -> DeviceId {
    MemoryMapBuilder::<()>::new().device(0..=0, ()).unwrap()
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "BankId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "BankId is out of bounds for this MemoryMap")
)]
fn active_bank_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .active_bank(foreign_bank_id());
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "BankId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "BankId is out of bounds for this MemoryMap")
)]
fn set_bank_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .set_bank(foreign_bank_id(), 0);
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "BankId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "BankId is out of bounds for this MemoryMap")
)]
fn bank_count_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .bank_count(foreign_bank_id());
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "DeviceId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "DeviceId is out of bounds for this MemoryMap")
)]
fn device_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .device(foreign_device_id());
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "DeviceId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "DeviceId is out of bounds for this MemoryMap")
)]
fn device_mut_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .device_mut(foreign_device_id());
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "RamId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "RamId is out of bounds for this MemoryMap")
)]
fn ram_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new().build().ram(foreign_ram_id());
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "RamId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "RamId is out of bounds for this MemoryMap")
)]
fn ram_mut_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .ram_mut(foreign_ram_id());
}

#[derive(Default)]
struct StrictDevice {
    reads: usize,
    writes: usize,
    value: u8,
    last_rejected_offset: Option<u16>,
}

impl BusDevice for StrictDevice {
    fn read(&mut self, _offset: u16) -> u8 {
        self.reads += 1;
        self.value
    }

    fn peek(&self, _offset: u16) -> u8 {
        self.value
    }

    fn write(&mut self, _offset: u16, value: u8) {
        self.writes += 1;
        self.value = value;
    }

    fn read_checked(&mut self, offset: u16) -> Result<u8, DeviceFault> {
        match offset {
            0 => Ok(self.read(offset)),
            1 => Err(DeviceFault::WriteOnly),
            _ => {
                self.last_rejected_offset = Some(offset);
                Err(DeviceFault::Rejected)
            }
        }
    }

    fn write_checked(&mut self, offset: u16, value: u8) -> Result<(), DeviceFault> {
        match offset {
            0 => Err(DeviceFault::ReadOnly),
            1 => {
                self.write(offset, value);
                Ok(())
            }
            _ => {
                self.last_rejected_offset = Some(offset);
                Err(DeviceFault::Rejected)
            }
        }
    }
}

#[test]
fn fault_guard_latches_first_fault_and_suppresses_later_effects() {
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(0xE7);
    let ram = builder.ram(0x0000..=0x0003).unwrap();
    let bank = builder
        .banked_rom(0x4000..=0x4000, RomImage::from_bytes([0x11, 0x22]), 1)
        .unwrap();
    builder
        .bank_switch_at(0x3FFC, bank, BankSwitchConfig::read_write(0x01))
        .unwrap();
    let dev = builder.device(0x2000..=0x2000, Device::default()).unwrap();
    let mut map = builder.build();

    // Unmapped read latches first fault and suppresses subsequent RAM, bank, and device effects.
    {
        let mut bus = map.fault_guard();
        assert_eq!(bus.fault(), None);
        assert_eq!(bus.read(0x5000), 0xE7);
        let expected = Some(BusFault {
            addr: 0x5000,
            access: BusAccess::Read,
            kind: BusFaultKind::Unmapped,
        });
        assert_eq!(bus.fault(), expected);

        // Subsequent operations are suppressed and do not overwrite the first fault.
        bus.write(0x0000, 0xAA);
        bus.write(0x3FFC, 1);
        bus.write(0x2000, 0xBB);
        assert_eq!(bus.read(0x2000), 0xE7);
        assert_eq!(bus.read(0x5001), 0xE7);
        bus.write(0x5002, 0xCC);
        // Peek remains side-effect-free and still inspects the underlying map.
        assert_eq!(bus.peek(0x4000), 0x11);
        assert_eq!(bus.into_fault(), expected);
    }

    assert_eq!(map.ram(ram), &[0, 0, 0, 0]);
    assert_eq!(map.active_bank(bank), 0);
    assert_eq!(map.device(dev).reads, 0);
    assert_eq!(map.device(dev).last_write, None);

    // Unmapped write captures the attempted write value.
    let mut bus = map.fault_guard();
    bus.write(0x6000, 0x5A);
    bus.write(0x0001, 0xFF);
    assert_eq!(
        bus.into_fault(),
        Some(BusFault {
            addr: 0x6000,
            access: BusAccess::Write(0x5A),
            kind: BusFaultKind::Unmapped,
        })
    );
    assert_eq!(map.ram(ram)[1], 0);
}

#[test]
fn fault_guard_enforces_builtin_permissions_and_preserves_unguarded_contract() {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.open_bus(0xEE);
    builder
        .fixed_rom(0x8000..=0x8000, RomImage::from_bytes([0x42]))
        .unwrap();
    let bank = builder
        .banked_rom(0x4000..=0x4000, RomImage::from_bytes([0x11, 0x22]), 1)
        .unwrap();
    builder
        .bank_switch_at(0x3FFC, bank, BankSwitchConfig::write_only(0x01))
        .unwrap()
        .bank_switch_at(0x3FFD, bank, BankSwitchConfig::read_write(0x01))
        .unwrap();
    let mut map = builder.build();

    // Unguarded read of write-only latch still returns open_bus / Some(open_bus).
    assert_eq!(map.read(0x3FFC), 0xEE);
    assert_eq!(map.try_read(0x3FFC), Some(0xEE));

    // Guarded read of write-only latch faults as WriteOnly.
    {
        let mut bus = map.fault_guard();
        assert_eq!(bus.read(0x3FFC), 0xEE);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x3FFC,
                access: BusAccess::Read,
                kind: BusFaultKind::WriteOnly,
            })
        );
    }

    // Guarded write to bank switch and read of readable latch succeed.
    {
        let mut bus = map.fault_guard();
        bus.write(0x3FFD, 1);
        assert_eq!(bus.read(0x3FFD), 1);
        assert_eq!(bus.read(0x4000), 0x22);
        // ROM writes are ignored by default even in guarded mode.
        bus.write(0x8000, 0x99);
        bus.write(0x4000, 0x99);
        assert_eq!(bus.into_fault(), None);
    }

    // Opting in to fault_on_rom_writes catches both fixed and banked ROM writes.
    {
        let mut bus = map.fault_guard().fault_on_rom_writes(true);
        bus.write(0x8000, 0x77);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x8000,
                access: BusAccess::Write(0x77),
                kind: BusFaultKind::ReadOnly,
            })
        );
    }
    {
        let mut bus = map.fault_guard().fault_on_rom_writes(true);
        bus.write(0x4000, 0x88);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x4000,
                access: BusAccess::Write(0x88),
                kind: BusFaultKind::ReadOnly,
            })
        );
    }
}

#[test]
fn fault_guard_reports_device_faults_and_forwards_through_boxed_devices() {
    // Static dispatch: device faults carry DeviceId and do not apply side effects.
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(0xFF);
    let dev = builder
        .device(0x2000..=0x2002, StrictDevice::default())
        .unwrap();
    let mut map = builder.build();

    {
        let mut bus = map.fault_guard();
        bus.write(0x2001, 0x34);
        assert_eq!(bus.read(0x2000), 0x34);
        assert_eq!(bus.into_fault(), None);
    }
    assert_eq!(map.device(dev).reads, 1);
    assert_eq!(map.device(dev).writes, 1);

    // Reading write-only offset 1 faults without incrementing `reads`.
    {
        let mut bus = map.fault_guard();
        assert_eq!(bus.read(0x2001), 0xFF);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x2001,
                access: BusAccess::Read,
                kind: BusFaultKind::Device {
                    id: dev,
                    fault: DeviceFault::WriteOnly,
                },
            })
        );
    }
    assert_eq!(map.device(dev).reads, 1);

    // Writing read-only offset 0 faults without incrementing `writes`.
    {
        let mut bus = map.fault_guard();
        bus.write(0x2000, 0x99);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x2000,
                access: BusAccess::Write(0x99),
                kind: BusFaultKind::Device {
                    id: dev,
                    fault: DeviceFault::ReadOnly,
                },
            })
        );
    }
    assert_eq!(map.device(dev).writes, 1);

    // Device-specific rejection lets the device record typed state for post-step recovery.
    {
        let mut bus = map.fault_guard();
        assert_eq!(bus.read(0x2002), 0xFF);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x2002,
                access: BusAccess::Read,
                kind: BusFaultKind::Device {
                    id: dev,
                    fault: DeviceFault::Rejected,
                },
            })
        );
    }
    assert_eq!(map.device(dev).last_rejected_offset, Some(2));

    // Boxed dispatch: `BusDevice for Box<T>` must forward both checked hooks.
    let mut boxed_builder = MemoryMapBuilder::new();
    let boxed_id = boxed_builder
        .device_boxed(0x2000..=0x2002, StrictDevice::default())
        .unwrap();
    let mut boxed_map: MemoryMap = boxed_builder.build();
    {
        let mut bus = boxed_map.fault_guard();
        assert_eq!(bus.read(0x2001), 0xFF);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x2001,
                access: BusAccess::Read,
                kind: BusFaultKind::Device {
                    id: boxed_id,
                    fault: DeviceFault::WriteOnly,
                },
            })
        );
    }
    {
        let mut bus = boxed_map.fault_guard();
        bus.write(0x2000, 0x12);
        assert_eq!(
            bus.into_fault(),
            Some(BusFault {
                addr: 0x2000,
                access: BusAccess::Write(0x12),
                kind: BusFaultKind::Device {
                    id: boxed_id,
                    fault: DeviceFault::ReadOnly,
                },
            })
        );
    }
}

#[test]
#[cfg(feature = "mc6809")]
fn fault_guard_suppresses_remaining_bus_effects_mid_cpu_step() {
    let mut builder = MemoryMapBuilder::<()>::new();
    // $0000 is RAM; $FFFF is unmapped. `STD $FFFF` writes A to $FFFF (faults)
    // and then attempts to write B to $0000, which must be suppressed.
    let ram = builder.ram(0x0000..=0x0001).unwrap();
    builder
        .fixed_rom(0x1000..=0x1002, RomImage::from_bytes([0xFD, 0xFF, 0xFF])) // STD $FFFF
        .unwrap();
    let mut map = builder.build();
    let mut cpu = Cpu::new();
    cpu.registers_mut().pc = 0x1000;
    cpu.registers_mut().set_a(0x12);
    cpu.registers_mut().set_b(0x34);

    let mut bus = map.fault_guard();
    let cycles = cpu.step(&mut bus);
    let fault = bus.into_fault();

    assert_eq!(cycles, 6);
    assert_eq!(
        fault,
        Some(BusFault {
            addr: 0xFFFF,
            access: BusAccess::Write(0x12),
            kind: BusFaultKind::Unmapped,
        })
    );
    assert_eq!(map.ram(ram), &[0x00, 0x00]);
}

#[test]
#[cfg(feature = "mc6809")]
fn fault_guard_suppresses_command_latch_read_after_aliased_device_rejects_high_byte() {
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(0xFF);
    builder
        .fixed_rom(0x1000..=0x1002, RomImage::from_bytes([0xFC, 0x2F, 0xFF])) // LDD $2FFF
        .unwrap();
    // Primary mapping at $2000 (offset 0), aliased at $2FFF with offset 1 (write-only).
    let aliased = builder
        .device(0x2000..=0x2000, StrictDevice::default())
        .unwrap();
    builder.map_device(0x2FFF..=0x2FFF, aliased, 1).unwrap();
    // Command latch at $3000 (offset 0, readable with side effect incrementing `reads`).
    let command_latch = builder
        .device(
            0x3000..=0x3000,
            StrictDevice {
                value: 0x5A,
                ..StrictDevice::default()
            },
        )
        .unwrap();
    let mut map = builder.build();
    let mut cpu = Cpu::new();
    cpu.registers_mut().pc = 0x1000;

    let mut bus = map.fault_guard();
    let cycles = cpu.step(&mut bus);
    let fault = bus.into_fault();

    assert_eq!(cycles, 6);
    assert_eq!(
        fault,
        Some(BusFault {
            addr: 0x2FFF,
            access: BusAccess::Read,
            kind: BusFaultKind::Device {
                id: aliased,
                fault: DeviceFault::WriteOnly,
            },
        })
    );
    assert_eq!(map.device(aliased).reads, 0);
    assert_eq!(map.device(command_latch).reads, 0);
}

#[test]
fn devices_disjoint_mut_borrows_distinct_devices_in_requested_order() {
    let mut builder = MemoryMapBuilder::new();
    let first = builder.device(0x2000..=0x2000, Device::default()).unwrap();
    let second = builder.device(0x2001..=0x2001, Device::default()).unwrap();
    let third = builder.device(0x2002..=0x2002, Device::default()).unwrap();
    let mut map = builder.build();

    let [] = map.devices_disjoint_mut([]);

    // Request in non-ascending order to verify the returned borrows match `ids`.
    let [c, a, b] = map.devices_disjoint_mut([third, first, second]);
    a.write(0, 0x11);
    b.write(0, 0x22);
    c.write(0, 0x33);

    assert_eq!(map.peek(0x2000), 0x11);
    assert_eq!(map.peek(0x2001), 0x22);
    assert_eq!(map.peek(0x2002), 0x33);
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "DeviceId belongs to a different MemoryMap")
)]
#[cfg_attr(
    not(debug_assertions),
    should_panic(expected = "DeviceId is out of bounds for this MemoryMap")
)]
fn devices_disjoint_mut_panics_on_out_of_bounds_handle() {
    let mut builder = MemoryMapBuilder::<()>::new();
    let valid = builder.device(0x2000..=0x2000, ()).unwrap();
    let mut map = builder.build();
    let mut other = MemoryMapBuilder::<()>::new();
    other.device(0..=0, ()).unwrap();
    let out_of_bounds = other.device(1..=1, ()).unwrap();
    let _ = map.devices_disjoint_mut([valid, out_of_bounds]);
}

#[test]
#[should_panic(expected = "DeviceId appears more than once in devices_disjoint_mut")]
fn devices_disjoint_mut_panics_on_duplicate_handle() {
    let mut builder = MemoryMapBuilder::<()>::new();
    let dev = builder.device(0x2000..=0x2000, ()).unwrap();
    let mut map = builder.build();
    let _ = map.devices_disjoint_mut([dev, dev]);
}

#[cfg(feature = "mc6801")]
#[test]
fn mc6801_routes_timer_lines_and_ignores_firq() {
    use mc6801_core::{BusSignals as Pins, Clocked, Memory};
    let mut builder = MemoryMapBuilder::new();
    builder.ram(0..=255).unwrap();
    let id = builder.add_device(Device {
        active: true,
        clocked: true,
        ..Device::default()
    });
    let mut map = builder.build();
    for (line, pin) in [
        (BusSignals::NMI, Pins::NMI),
        (BusSignals::IRQ, Pins::IRQ),
        (BusSignals::RESET, Pins::RESET),
        (BusSignals::FIRQ, Pins::default()),
        (BusSignals::TIMER_OC, Pins::TIMER_OC),
        (BusSignals::TIMER_OV, Pins::TIMER_OV),
    ] {
        map.device_mut(id).pins = line;
        assert_eq!(Clocked::tick(&mut map, 0), pin);
    }
    Memory::write(&mut map, 2, 42);
    assert_eq!(Memory::peek(&map, 2), 42);
    let mut guard = map.fault_guard();
    assert_eq!(Memory::read(&mut guard, 2), 42);
    Memory::write(&mut guard, 256, 1);
    assert!(guard.fault().is_some());
}

#[cfg(feature = "mc6809")]
#[test]
fn mc6809_routes_firq_and_ignores_timer_lines() {
    use mc6809_core::BusSignals as Pins;
    for (line, pin) in [
        (BusSignals::NMI, Pins::NMI),
        (BusSignals::IRQ, Pins::IRQ),
        (BusSignals::RESET, Pins::RESET),
        (BusSignals::FIRQ, Pins::FIRQ),
        (BusSignals::TIMER_OC | BusSignals::TIMER_OV, Pins::default()),
    ] {
        assert_eq!(Pins::from(line), pin);
    }
}

#[test]
fn packed_regions_keep_offsets_across_partial_and_full_pages() {
    let mut builder = MemoryMapBuilder::<()>::new();
    // Registration order differs from address order. A word at the top of RAM wraps into a different region.
    let high = builder.ram(0xfffd..=0xffff).unwrap();
    let low = builder.ram(0..=0x100).unwrap();
    builder
        .fixed_rom(0x101..=0x103, vec![1, 2, 3].into())
        .unwrap();
    let bytes: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
    let image = builder.rom(bytes.clone().into());
    builder.fixed_rom_view(0x104..=0x303, image, 17).unwrap();
    let bank = builder
        .banked_rom_view_with_initial(0x304..=0x503, image, 512, 1)
        .unwrap();
    let mut bus = builder.build();

    bus.write_word(0xffff, 0x1234);
    assert_eq!(bus.ram(high), &[0, 0, 0x12]);
    assert_eq!(bus.ram(low)[0], 0x34);
    assert_eq!(bus.rom(image), bytes);
    for selected in [1, 0, 1] {
        if selected == 0 {
            bus.set_bank(bank, 0);
        } else {
            bus.reset();
        }
        let mut guard = bus.fault_guard();
        for offset in 0..512u16 {
            assert_eq!(guard.read(0x104 + offset), bytes[17 + usize::from(offset)]);
            assert_eq!(
                guard.read(0x304 + offset),
                bytes[512 * selected + usize::from(offset)]
            );
        }
        assert_eq!(guard.fault(), None);
    }
}

#[test]
fn registered_resources_are_accessible_on_clones() {
    let mut builder = MemoryMapBuilder::<()>::new();
    let ram: RamId = builder.ram(0..=1).unwrap();
    let rom: RomId = builder.fixed_rom(2..=3, vec![7, 9].into()).unwrap();
    builder.fixed_rom_view(4..=4, rom, 1).unwrap();
    let bank = builder.banked_rom_view(5..=5, rom, 1).unwrap();
    let dev = builder.add_device(());
    let original = builder.build();
    let mut copy = original.clone();
    copy.ram_mut(ram)[0] = 1;
    copy.set_bank(bank, 1);
    assert_eq!(copy.rom(rom), &[7, 9]);
    assert_eq!(copy.read_word(4), 0x0909);
    assert_eq!(copy.device(dev), &());
    assert_eq!(original.ram(ram)[0], 0);
    assert_eq!(original.active_bank(bank), 0);
}

#[cfg(debug_assertions)]
#[test]
fn foreign_handles_are_rejected_even_when_the_indices_exist() {
    use std::panic::catch_unwind;

    let mut builder = MemoryMapBuilder::<()>::new();
    builder.ram(0..=0).unwrap();
    let image = builder.rom(vec![1].into());
    let bank = builder.banked_rom_view(1..=1, image, 1).unwrap();
    let dev = builder.add_device(());
    assert!(matches!(
        builder.ram_view(2..=2, foreign_ram_id(), 0),
        Err(BusError::InvalidRamId(_))
    ));
    assert!(matches!(
        builder.map_device_masked(2..=2, foreign_device_id(), 3),
        Err(BusError::InvalidDeviceId(_))
    ));
    let foreign = foreign_rom_id();
    assert!(
        matches!(builder.fixed_rom_view(2..=2, foreign, 0), Err(BusError::InvalidRomId(id)) if id == foreign)
    );
    assert!(
        matches!(builder.banked_rom_view(2..=2, foreign, 1), Err(BusError::InvalidRomId(id)) if id == foreign)
    );
    assert!(matches!(
        builder.bank_switch_at(2, foreign_bank_id(), BankSwitchConfig::read_write(1)),
        Err(BusError::InvalidBankId(_))
    ));
    assert!(matches!(
        builder.map_device(2..=2, foreign_device_id(), 0),
        Err(BusError::InvalidDeviceId(_))
    ));
    builder.map_device(2..=2, dev, 0).unwrap();
    builder
        .bank_switch_at(3, bank, BankSwitchConfig::read_write(1))
        .unwrap();
    let bus = builder.build();
    assert!(catch_unwind(|| bus.ram(foreign_ram_id())).is_err());
    assert!(catch_unwind(|| bus.rom(foreign)).is_err());
    assert!(catch_unwind(|| bus.active_bank(foreign_bank_id())).is_err());
    assert!(catch_unwind(|| bus.device(foreign_device_id())).is_err());
    assert!(
        catch_unwind(|| {
            bus.clone().devices_disjoint_mut([foreign_device_id()]);
        })
        .is_err()
    );
}

#[test]
fn ticking_is_automatic_and_tracks_boxed_device_replacement() {
    struct Timer(u64);
    impl BusDevice for Timer {
        fn read(&mut self, offset: u16) -> u8 {
            self.peek(offset)
        }
        fn peek(&self, _: u16) -> u8 {
            self.0 as u8
        }
        fn write(&mut self, _: u16, _: u8) {}
        fn tick(&mut self, cycles: u64) -> BusSignals {
            self.0 += cycles;
            BusSignals::IRQ
        }
    }

    let mut builder = MemoryMapBuilder::new();
    let timer = builder.device_boxed(0..=0, Timer(0)).unwrap();
    let passive = builder.device_boxed(1..=1, ()).unwrap();
    let mut map = builder.build();
    assert_eq!(map.tick_devices(2), BusSignals::IRQ);
    assert_eq!(map.peek(0), 2);
    *map.device_mut(timer) = Box::new(Device {
        pins: BusSignals::NMI,
        ..Device::default()
    });
    assert_eq!(map.tick_devices(0), BusSignals::EMPTY);
    let [a, b] = map.devices_disjoint_mut([timer, passive]);
    *a = Box::new(Timer(1));
    *b = Box::new(Timer(2));
    assert_eq!(map.tick_devices(3), BusSignals::IRQ);
    assert_eq!(map.read_word(0), 0x0405);
}

#[test]
fn shared_ram_views_follow_host_writes_and_physical_wraps() {
    let mut builder = MemoryMapBuilder::<()>::new();
    let prefix = builder.ram(0x5000..=0x5002).unwrap();
    let id = builder.mirrored_ram(0x10fe..=0x17ff, 513).unwrap();
    // Offset exceeds the CPU start and the last byte ends exactly at the physical limit.
    builder.ram_view(0..=0x100, id, 256).unwrap();
    builder.ram_view(0xffff..=0xffff, id, 512).unwrap();
    let mut map = builder.build();
    assert_eq!(map.ram(id).len(), 513);
    map.ram_mut(id)[256] = 0x33;
    map.write_word(0x12fe, 0x1234);
    assert_eq!(map.peek(0x100), 0x12);
    assert_eq!(map.peek(0x10fe), 0x34);
    assert_eq!(map.read_word(0xffff), 0x1233);
    let mut guard = map.fault_guard();
    guard.write(0x1500, 0xab);
    assert_eq!(guard.read(0x12ff), 0xab);
    assert_eq!(guard.peek(0x10fe), 0xab);
    assert_eq!(guard.into_fault(), None);
    map.reset();
    assert_eq!(map.ram(id)[0], 0xab);
    assert_eq!(map.ram(prefix), &[0; 3]);
    map.clear_ram();
    assert_eq!(map.peek(0x1500), 0);
    assert_eq!(map.read_word(0xffff), 0);
}

#[test]
fn ram_mirrors_cover_the_entire_address_space_with_one_physical_buffer() {
    for size in [1, 4, 255, 256, 2048, 65535, 65536] {
        let mut builder = MemoryMapBuilder::<()>::new();
        let id = builder.mirrored_ram(0..=u16::MAX, size).unwrap();
        let mut map = builder.build();
        assert_eq!(map.ram(id).len(), size);
        for (i, byte) in map.ram_mut(id).iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }
        let mut guard = map.fault_guard();
        for addr in 0..=u16::MAX {
            assert_eq!(
                guard.read(addr),
                (addr as usize % size % 251) as u8,
                "size {size} at {addr:#06x}"
            );
        }
        assert_eq!(guard.into_fault(), None);
    }
}

#[test]
fn invalid_mirrors_leave_the_builder_usable() {
    let mut builder = MemoryMapBuilder::<()>::new();
    for size in [0, 5, usize::MAX] {
        assert!(matches!(
            builder.mirrored_ram(0..=3, size),
            Err(BusError::InvalidRamSize { .. })
        ));
    }
    assert!(matches!(
        builder.ram_view(0..=3, foreign_ram_id(), 0),
        Err(BusError::InvalidRamId(_))
    ));
    assert!(matches!(
        builder.map_device_masked(0..=3, foreign_device_id(), 3),
        Err(BusError::InvalidDeviceId(_))
    ));
    let ram = builder.mirrored_ram(0..=3, 2).unwrap();
    for offset in [1, usize::MAX] {
        assert!(matches!(
            builder.ram_view(4..=5, ram, offset),
            Err(BusError::InvalidRamView { .. })
        ));
    }
    assert!(matches!(
        builder.device_mirrored(3..=4, (), 1),
        Err(BusError::Overlap { .. })
    ));
    assert!(matches!(
        builder.ram_view(3..=4, ram, 0),
        Err(BusError::Overlap { .. })
    ));
    builder.ram_view(4..=5, ram, 0).unwrap();
    let mut map = builder.build();
    map.write(5, 7);
    assert_eq!(map.read(1), 7);
}

#[test]
fn masked_windows_decode_relative_offsets_and_share_one_device() {
    let mut builder = MemoryMapBuilder::new();
    let id = builder
        .device_mirrored(
            0x10fe..=0x13ff,
            Device {
                active: true,
                ..Device::default()
            },
            3,
        )
        .unwrap();
    builder
        .map_device_masked(0x2000..=0x21ff, id, 0x105)
        .unwrap()
        .map_device_masked(0xff00..=0xffff, id, 0)
        .unwrap();
    let mut bus = builder.build();
    bus.write(0x1201, 0x55);
    assert_eq!(bus.device(id).last_write, Some((3, 0x55)));
    assert_eq!(bus.peek(0x1101), 0x55);
    assert_eq!(bus.device(id).reads, 0);
    assert_eq!(bus.read(0x13fd), 0x55);
    assert_eq!(bus.device(id).reads, 1);
    bus.write(0x21ff, 0xa5);
    assert_eq!(bus.device(id).last_write, Some((0x105, 0xa5)));
    assert_eq!(bus.read(0x2105), 0xa5);
    bus.write(0xffff, 0x77);
    assert_eq!(bus.read(0x10fe), 0x77);
    assert_eq!(bus.tick_devices(1), BusSignals::EMPTY);
    assert_eq!(bus.device(id).samples, 1);
    bus.reset();
    assert_eq!(bus.device(id).resets, 1);
}

#[test]
fn guarded_mirrors_check_register_permissions_and_report_the_cpu_address() {
    let mut builder = MemoryMapBuilder::new();
    let id = builder
        .device_mirrored(0x8000..=0x81ff, StrictDevice::default(), 1)
        .unwrap();
    builder.map_device_masked(0x9001..=0x900f, id, 1).unwrap();
    let mut bus = builder.build();
    let mut guard = bus.fault_guard();
    guard.write(0x81ff, 42);
    assert_eq!(guard.read(0x900f), 42);
    assert_eq!(guard.read(0x900e), 0xff);
    assert_eq!(
        guard.into_fault(),
        Some(BusFault {
            addr: 0x900e,
            access: BusAccess::Read,
            kind: BusFaultKind::Device {
                id,
                fault: DeviceFault::WriteOnly
            }
        })
    );
    let mut guard = bus.fault_guard();
    guard.write(0x8102, 99);
    assert_eq!(
        guard.into_fault(),
        Some(BusFault {
            addr: 0x8102,
            access: BusAccess::Write(99),
            kind: BusFaultKind::Device {
                id,
                fault: DeviceFault::ReadOnly
            }
        })
    );
}
