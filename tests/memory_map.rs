use mc6809_bus::{
    BankId, BankSwitchConfig, BusError, DeviceId, IoDevice, MemoryMap, MemoryMapBuilder, RamId,
    RomImage,
};
use mc6809_core::{BusSignals, Clocked, Cpu, Memory};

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

impl IoDevice for Device {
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
    let dev = builder.io(0x80FE..=0x8101, Device::default()).unwrap();
    let full_dev = builder.io(0xA0FF..=0xA200, Device::default()).unwrap();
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
        is_invalid(builder.ram_with_id(range.clone()).err());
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
        is_invalid(builder.io(range.clone(), ()).err());
    }
}

#[test]
fn eager_validation_leaves_builder_usable_after_errors() {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.ram(0x100..=0x1FF).unwrap();
    builder.io(0x301..=0x301, ()).unwrap();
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
        MemoryMapBuilder::<()>::new().build().tick(0),
        BusSignals::EMPTY
    );

    let mut builder = MemoryMapBuilder::new();
    let timer = builder
        .io(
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
        .io(
            1..=1,
            Device {
                active: true,
                pins: BusSignals::IRQ,
                ..Device::default()
            },
        )
        .unwrap();
    let passive = builder
        .io(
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
    assert_eq!(map.tick(0), expected);
    assert_eq!(map.device(timer).cycles, 0);
    assert_eq!(map.device(irq).samples, 1);
    for _ in 0..5 {
        assert_eq!(map.tick(1), expected);
    }
    assert_eq!(batched.tick(5), expected);
    assert_eq!(map.device(timer).cycles, 5);
    assert_eq!(map.device(timer).cycles, batched.device(timer).cycles);
    assert_eq!(map.device(irq).cycles, 0);
    assert_eq!(map.device(passive).samples, 0);

    map.device_mut(irq).pins = BusSignals::EMPTY;
    assert_eq!(map.tick(0), BusSignals::FIRQ);
    map.reset();
    for id in [timer, irq, passive] {
        assert_eq!(map.device(id).resets, 1);
        assert_eq!(map.device(id).cycles, 0);
    }
    assert_eq!(map.tick(0), BusSignals::FIRQ);
}

#[test]
fn boxed_devices_forward_memory_calls_and_timing() {
    let mut builder = MemoryMapBuilder::new();
    let id = builder
        .io_boxed(
            0x1010..=0x1011,
            Device {
                active: true,
                pins: BusSignals::IRQ,
                ..Device::default()
            },
        )
        .unwrap();
    builder.io(0x2000..=0x2000, Box::new(())).unwrap();
    let mut map: MemoryMap = builder.build();
    map.write(0x1011, 0xA7);
    assert_eq!(map.read(0x1011), 0xA7);
    assert_eq!(map.device(id).peek(1), 0xA7);
    assert_eq!(map.tick(0), BusSignals::IRQ);
    assert_eq!(map.read(0x2000), 0xFF);
    map.reset();
    assert_eq!(map.peek(0x1011), 1);
}

#[test]
fn boxed_devices_preserve_send_and_sync_bounds() {
    fn assert_send<T: Send>() {}
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send::<MemoryMap<Box<dyn IoDevice + Send>>>();
    assert_send_sync::<MemoryMap<Box<dyn IoDevice + Send + Sync>>>();
    assert_send_sync::<MemoryMap<Box<Device>>>();
}

#[test]
fn debug_summarizes_maps_and_builders_with_boxed_devices() {
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(0xE7).ram(0..=0xFF).unwrap();
    builder
        .io_boxed(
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
fn cpu_mmio_write_precedes_the_full_instruction_tick() {
    let mut builder = MemoryMapBuilder::new();
    builder
        .fixed_rom(0x1000..=0x1002, RomImage::from_bytes([0xB7, 0x20, 0x00])) // STA $2000
        .unwrap();
    let timer = builder
        .io(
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
        .io(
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
    assert_eq!(map.tick(1), BusSignals::EMPTY);
    assert_eq!(map.device(reset).cycles, 1);
    map.device_mut(reset).pins_on_reset = Some(BusSignals::RESET);
    map.reset();
    assert_eq!(map.device(reset).cycles, 0);
    cpu.apply_signals(map.tick(0));
    assert_eq!(cpu.step(&mut map), 1);

    map.device_mut(reset).pins = BusSignals::EMPTY;
    map.device_mut(reset).pins_on_reset = None;
    assert_eq!(map.tick(1), BusSignals::EMPTY);
    map.reset();
    cpu.apply_signals(map.tick(0));
    assert_eq!(cpu.step(&mut map), 4);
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
    let work = builder.ram_with_id(0x0000..=0x0003).unwrap();
    let nvram = builder.ram_with_id(0x1000..=0x1002).unwrap();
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
    MemoryMapBuilder::<()>::new().ram_with_id(0..=0).unwrap()
}

fn foreign_bank_id() -> BankId {
    MemoryMapBuilder::<()>::new()
        .banked_rom(0..=0, RomImage::from_bytes([0xAB]), 1)
        .unwrap()
}

fn foreign_device_id() -> DeviceId {
    MemoryMapBuilder::<()>::new().io(0..=0, ()).unwrap()
}

#[test]
#[should_panic(expected = "BankId is out of bounds for this MemoryMap")]
fn active_bank_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .active_bank(foreign_bank_id());
}

#[test]
#[should_panic(expected = "BankId is out of bounds for this MemoryMap")]
fn set_bank_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .set_bank(foreign_bank_id(), 0);
}

#[test]
#[should_panic(expected = "BankId is out of bounds for this MemoryMap")]
fn bank_count_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .bank_count(foreign_bank_id());
}

#[test]
#[should_panic(expected = "DeviceId is out of bounds for this MemoryMap")]
fn device_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .device(foreign_device_id());
}

#[test]
#[should_panic(expected = "DeviceId is out of bounds for this MemoryMap")]
fn device_mut_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .device_mut(foreign_device_id());
}

#[test]
#[should_panic(expected = "RamId is out of bounds for this MemoryMap")]
fn ram_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new().build().ram(foreign_ram_id());
}

#[test]
#[should_panic(expected = "RamId is out of bounds for this MemoryMap")]
fn ram_mut_panics_on_out_of_bounds_handle() {
    MemoryMapBuilder::<()>::new()
        .build()
        .ram_mut(foreign_ram_id());
}
