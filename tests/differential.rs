// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! Compare the public bus API with a flat, byte-by-byte model. Run with
//! `cargo test --test differential -- --nocapture` to see the layout seeds.

use mc68xx_bus::{BankId, BankSwitchConfig, BusDevice, MemoryMap, MemoryMapBuilder};

const SPACE: usize = 1 << 16;
const BANK_SIZE: usize = 4093;
const BANKS: usize = 5;
const INITIAL: usize = 3;

// Fixed-width xorshift keeps failing traces reproducible across platforms.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        self.next() as usize % limit
    }
}

// Read-to-clear registers make an extra read (including during peek) observable.
struct Registers(Vec<u8>);

impl BusDevice for Registers {
    fn read(&mut self, offset: u16) -> u8 {
        std::mem::take(&mut self.0[offset as usize])
    }

    fn peek(&self, offset: u16) -> u8 {
        self.0[offset as usize]
    }

    fn write(&mut self, offset: u16, value: u8) {
        self.0[offset as usize] = value;
    }

    fn reset(&mut self) {
        self.0.fill(0);
    }
}

#[derive(Clone, Copy)]
enum Cell {
    Gap,
    Ram(usize),
    Fixed(u8),
    Banked(usize),
    Latch { readable: bool },
    Register(usize),
}

struct Reference {
    cells: Vec<Cell>,
    ram: Vec<u8>,
    banks: Vec<[u8; BANK_SIZE]>,
    bank: usize,
    latch: u8,
    registers: Vec<u8>,
    open: u8,
}

impl Reference {
    fn peek(&self, addr: u16) -> Option<u8> {
        Some(match self.cells[addr as usize] {
            Cell::Gap => return None,
            Cell::Ram(index) => self.ram[index],
            Cell::Fixed(byte) => byte,
            Cell::Banked(offset) => self.banks[self.bank][offset],
            Cell::Latch { readable: true } => self.latch,
            Cell::Latch { readable: false } => self.open,
            Cell::Register(index) => self.registers[index],
        })
    }

    fn read(&mut self, addr: u16) -> Option<u8> {
        let value = self.peek(addr);
        if let Cell::Register(index) = self.cells[addr as usize] {
            self.registers[index] = 0;
        }
        value
    }

    fn write(&mut self, addr: u16, value: u8) -> bool {
        match &mut self.cells[addr as usize] {
            Cell::Gap => return false,
            Cell::Ram(index) => self.ram[*index] = value,
            Cell::Fixed(_) | Cell::Banked(_) => {}
            Cell::Latch { readable } => {
                if *readable {
                    self.latch = value & 0x38;
                    self.bank = usize::from(self.latch / 8) % BANKS;
                } else {
                    self.bank = usize::from(value & 7) % BANKS;
                }
            }
            Cell::Register(index) => self.registers[*index] = value,
        }
        true
    }

    fn reset(&mut self) {
        self.bank = INITIAL;
        self.latch = 0;
        self.registers.fill(0);
    }
}

struct Probes {
    // Always check bank and latch endpoints, register aliases and wraparound.
    controls: Vec<u16>,
    boundaries: Vec<u16>,
}

// Partition the address space into disjoint windows before shuffling registration
// order. Each layout includes adjacent and partial pages, gaps and both endpoints.
fn layout(rng: &mut Rng) -> (MemoryMap<Registers>, BankId, Reference, Probes) {
    let image: Vec<u8> = (0..BANK_SIZE * BANKS).map(|_| rng.next() as u8).collect();
    let mut model = Reference {
        cells: vec![Cell::Gap; SPACE],
        ram: vec![0; SPACE],
        banks: image.as_chunks::<BANK_SIZE>().0.to_vec(),
        bank: INITIAL,
        latch: 0,
        registers: vec![0; SPACE],
        open: rng.next() as u8,
    };
    let mut builder = MemoryMapBuilder::new();
    builder.open_bus(model.open);
    // A preceding image makes physical offsets differ from image-relative ones.
    builder.rom(vec![0xaa; 19].into());
    let rom = builder.rom(image.clone().into());
    let device = builder.add_device(Registers(vec![0; SPACE]));

    let mut windows = Vec::new();
    let mut start = 0;
    while start < SPACE {
        let len = match windows.len() % 6 {
            0 => 1,
            1 => 1 + rng.below(16),
            2 => 256,
            _ => 257 + rng.below(3000),
        };
        let end = (start + len).min(SPACE);
        windows.push((start, end));
        start = end;
    }
    for i in (1..windows.len()).rev() {
        let j = rng.below(i + 1);
        windows.swap(i, j);
    }

    // Reserve a large bank window, a mirrored latch, a write-only latch, and
    // two aliases addressing the same registers on every board.
    let mut take = |min_len| {
        let i = windows
            .iter()
            .position(|&(a, b)| a > 0 && b < SPACE && b - a >= min_len)
            .unwrap();
        windows.swap_remove(i)
    };
    let range = |a: usize, b: usize| a as u16..=(b - 1) as u16;
    let (a, b) = take(512);
    let bank = builder
        .banked_rom_view_with_initial(range(a, b), rom, BANK_SIZE, INITIAL)
        .unwrap();
    for (offset, cell) in model.cells[a..b].iter_mut().enumerate() {
        *cell = Cell::Banked(offset);
    }
    let mut probes = vec![0, u16::MAX, a as u16, (b - 1) as u16];
    for readable in [true, false] {
        let (a, b) = take(2);
        let config = if readable {
            BankSwitchConfig::bitfield(0x38, 3, true)
        } else {
            BankSwitchConfig::write_only(7)
        };
        builder.bank_switch(range(a, b), bank, config).unwrap();
        model.cells[a..b].fill(Cell::Latch { readable });
        probes.extend([a as u16, (b - 1) as u16]);
    }
    for _ in 0..2 {
        let (a, b) = take(256);
        builder.map_device(range(a, b), device, 0xf000).unwrap();
        for (offset, cell) in model.cells[a..b].iter_mut().enumerate() {
            *cell = Cell::Register(0xf000 + offset);
        }
        probes.extend([a as u16, (b - 1) as u16]);
    }

    // Give each physical byte the address of its first appearance. Aliases
    // use that same slot regardless of the builder's packed RAM layout.
    let (a, b) = take(1024);
    let size = 1 + rng.below((b - a) / 2);
    let ram = builder.mirrored_ram(range(a, b), size).unwrap();
    for (cell, index) in model.cells[a..b].iter_mut().zip((a..a + size).cycle()) {
        *cell = Cell::Ram(index);
    }
    let (c, d) = take(1);
    let offset = rng.below(size);
    let end = d.min(c + size - offset);
    builder.ram_view(range(c, end), ram, offset).unwrap();
    model
        .cells
        .copy_within(a + offset..a + offset + (end - c), c);
    probes.extend([a as u16, (a + size) as u16, (a + offset) as u16, c as u16]);

    let (a, b) = take(512);
    let mask = rng.next() as u16 & 0x155;
    builder
        .map_device_masked(range(a, b), device, mask)
        .unwrap();
    for (offset, cell) in model.cells[a..b].iter_mut().enumerate() {
        *cell = Cell::Register(offset & usize::from(mask));
    }
    probes.extend([a as u16, (b - 1) as u16]);

    let controls = probes.clone();
    for (a, b) in windows {
        probes.extend([a as u16, (b - 1) as u16]);
        let kind = if a == 0 || b == SPACE {
            0
        } else {
            rng.below(4)
        };
        match kind {
            0 => {
                builder.ram(range(a, b)).unwrap();
                for (index, cell) in (a..b).zip(&mut model.cells[a..b]) {
                    *cell = Cell::Ram(index);
                }
            }
            1 => {
                let base = rng.below(image.len() - (b - a) + 1);
                builder.fixed_rom_view(range(a, b), rom, base).unwrap();
                for (offset, cell) in model.cells[a..b].iter_mut().enumerate() {
                    *cell = Cell::Fixed(image[base + offset]);
                }
            }
            2 => {
                let base = rng.below(SPACE - (b - a) + 1);
                builder
                    .map_device(range(a, b), device, base as u16)
                    .unwrap();
                for (offset, cell) in model.cells[a..b].iter_mut().enumerate() {
                    *cell = Cell::Register(base + offset);
                }
            }
            _ => {} // Leave a gap.
        }
    }
    (
        builder.build(),
        bank,
        model,
        Probes {
            controls,
            boundaries: probes,
        },
    )
}

fn sweep(bus: &mut MemoryMap<Registers>, model: &mut Reference, seed: u32) {
    for addr in 0..=u16::MAX {
        let expected = model.peek(addr);
        assert_eq!(
            bus.try_peek(addr),
            expected,
            "try_peek {seed:#x} {addr:#06x}"
        );
        assert_eq!(
            bus.peek(addr),
            expected.unwrap_or(model.open),
            "peek {seed:#x} {addr:#06x}"
        );
        assert_eq!(
            bus.try_read(addr),
            model.read(addr),
            "try_read {seed:#x} {addr:#06x}"
        );
        assert_eq!(
            bus.read(addr),
            model.read(addr).unwrap_or(model.open),
            "read {seed:#x} {addr:#06x}"
        );
    }
}

#[test]
fn randomized_boards_match_flat_reference() {
    for seed in [1, 0x6801, 0x6809, 0xdead_beef, 0x3141_5926, 0xffff_ffff] {
        eprintln!("layout seed {seed:#010x}");
        let mut rng = Rng(seed);
        let (
            mut bus,
            bank,
            mut model,
            Probes {
                controls,
                boundaries,
            },
        ) = layout(&mut rng);
        sweep(&mut bus, &mut model, seed);

        // Write every byte, including gaps and ROM. Check immediately, then
        // sweep again to catch corruption of other addresses and alias errors.
        for addr in 0..=u16::MAX {
            let value = rng.next() as u8;
            assert_eq!(
                bus.try_write(addr, value),
                model.write(addr, value),
                "write {seed:#x} {addr:#06x}"
            );
            assert_eq!(
                bus.try_peek(addr),
                model.peek(addr),
                "readback {seed:#x} {addr:#06x}"
            );
            assert_eq!(
                bus.active_bank(bank),
                model.bank,
                "bank {seed:#x} {addr:#06x}"
            );
        }
        sweep(&mut bus, &mut model, seed);

        // Preserve the populated RAM through reset, even at the wrap boundary.
        bus.write_word(u16::MAX, 0x1234);
        model.write(u16::MAX, 0x12);
        model.write(0, 0x34);
        bus.reset();
        model.reset();
        assert_eq!(bus.read_word(u16::MAX), 0x1234, "wrap {seed:#x}");
        assert_eq!(bus.active_bank(bank), INITIAL, "reset {seed:#x}");
        sweep(&mut bus, &mut model, seed);

        for step in 0..4096 {
            let addr = match step % 4 {
                0 => boundaries[rng.below(boundaries.len())],
                1 => controls[rng.below(controls.len())],
                _ => rng.next() as u16,
            };
            let next = addr.wrapping_add(1);
            let value = rng.next() as u16;
            match rng.below(64) {
                0 => {
                    bus.reset();
                    model.reset();
                }
                1 => {
                    bus.clear_ram();
                    model.ram.fill(0);
                }
                2..=7 => {
                    bus.set_bank(bank, value as usize);
                    model.bank = value as usize % BANKS;
                }
                8..=23 => {
                    bus.write_word(addr, value);
                    model.write(addr, (value >> 8) as u8);
                    model.write(next, value as u8);
                }
                24..=39 => {
                    let hi = model.read(addr).unwrap_or(model.open);
                    let lo = model.read(next).unwrap_or(model.open);
                    assert_eq!(
                        bus.read_word(addr),
                        u16::from_be_bytes([hi, lo]),
                        "word {seed:#x} step {step} {addr:#06x}"
                    );
                }
                _ => {
                    bus.write(addr, value as u8);
                    model.write(addr, value as u8);
                }
            }
            assert_eq!(
                bus.active_bank(bank),
                model.bank,
                "bank {seed:#x} step {step}"
            );
            for probe in [addr, next].into_iter().chain(controls.iter().copied()) {
                assert_eq!(
                    bus.try_peek(probe),
                    model.peek(probe),
                    "peek {seed:#x} step {step} {probe:#06x}"
                );
            }
        }
        sweep(&mut bus, &mut model, seed);
    }
}
