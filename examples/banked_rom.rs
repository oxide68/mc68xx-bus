// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! A 6809 program switches ROM banks and copies a byte from the selected bank
//! into RAM. Addresses `0x8000..=0x800F` mirror one bank-select latch. A board
//! with a single bank-select address can use `bank_switch_at`.
//! Reset restores the initial bank and clears the latch while preserving RAM.
//!
//! Run with `cargo run -p mc68xx-bus --features mc6809 --example banked_rom`.

use mc68xx_bus::{BankSwitchConfig, BusError, MemoryMapBuilder, RomImage};
use mc6809_core::Cpu;

fn main() -> Result<(), BusError> {
    let mut builder = MemoryMapBuilder::<()>::new();
    let banks = RomImage::from_bytes([0x11, 0x22, 0x33]);
    let bank = builder.banked_rom_with_initial(0x4000..=0x4000, banks, 1, 1)?;
    let program = [
        0x86, 0x02, // LDA #$02
        0xB7, 0x80, 0x00, // STA $8000 (select bank 2)
        0xB6, 0x40, 0x00, // LDA $4000 (read from bank 2)
        0xB7, 0x00, 0x00, // STA $0000 (save the byte in RAM)
    ];
    builder.ram(0x0000..=0x00FF)?;
    builder.bank_switch(0x8000..=0x800F, bank, BankSwitchConfig::read_write(0x03))?;
    builder.fixed_rom(0xC000..=0xC00A, RomImage::from_bytes(program))?;
    builder.fixed_rom(
        0xFFFE..=0xFFFF,
        RomImage::from_bytes(0xC000u16.to_be_bytes()),
    )?;

    let mut bus = builder.build();
    let mut cpu = Cpu::new();
    bus.reset();
    cpu.reset(&mut bus);

    for _ in 0..4 {
        cpu.step(&mut bus);
    }

    let selected = bus.active_bank(bank);
    let copied = bus.peek(0x0000);
    assert_eq!(selected, 2);
    assert_eq!(bus.peek(0x800F), 2); // The mirror exposes the same latch.
    assert_eq!(copied, 0x33);
    println!("CPU selected bank {selected} and copied {copied:#04x} to RAM.");

    bus.reset();
    cpu.reset(&mut bus);
    assert_eq!(bus.active_bank(bank), 1);
    assert_eq!(bus.peek(0x8000), 0);
    assert_eq!(bus.peek(0x0000), copied);
    println!("Reset restored bank 1 and cleared the latch. RAM still holds {copied:#04x}.");
    Ok(())
}
