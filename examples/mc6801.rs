// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! Run with `cargo run --features mc6801 --example mc6801`.

use mc68xx_bus::{BusError, MemoryMapBuilder, RomImage};
use mc6801_core::{Clocked, Cpu, VEC_RESET};

fn main() -> Result<(), BusError> {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.ram(0x0080..=0x00ff)?;
    let program = [
        0xcc, 0x68, 0x01, // LDD #$6801
        0xdd, 0x80, // STD $80
    ];
    builder.fixed_rom(0xc000..=0xc004, RomImage::from_bytes(program))?;
    builder.fixed_rom(
        VEC_RESET..=0xffff,
        RomImage::from_bytes(0xc000u16.to_be_bytes()),
    )?;

    let mut bus = builder.build();
    let mut cpu = Cpu::new();
    bus.reset();
    cpu.reset(&mut bus);
    cpu.apply_signals(bus.tick(0));
    for _ in 0..2 {
        let cycles = cpu.step(&mut bus);
        cpu.apply_signals(bus.tick(cycles));
    }

    let value = u16::from_be_bytes([bus.peek(0x80), bus.peek(0x81)]);
    assert_eq!(value, 0x6801);
    println!("MC6801 stored {value:#06x} at $0080.");
    Ok(())
}
