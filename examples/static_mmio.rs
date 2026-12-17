// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! A device enum maps DIP switches and a timer with static dispatch.
//! The CPU reads the switches, ticks the bus after each instruction, and
//! acknowledges the timer IRQ by reading its register in the interrupt handler.
//!
//! Run with `cargo run -p mc68xx-bus --features mc6809 --example static_mmio`.

use mc68xx_bus::BusSignals;
use mc68xx_bus::{BusDevice, BusError, MemoryMap, MemoryMapBuilder, RomImage};
use mc6809_core::Cpu;

enum BoardDevice {
    DipSwitches(u8),
    Timer { remaining: u64, pending: bool },
}

impl BusDevice for BoardDevice {
    fn read(&mut self, offset: u16) -> u8 {
        let value = self.peek(offset);
        if let Self::Timer { pending, .. } = self {
            *pending = false;
        }
        value
    }

    fn peek(&self, _offset: u16) -> u8 {
        match self {
            Self::DipSwitches(settings) => *settings,
            Self::Timer { pending, .. } => u8::from(*pending),
        }
    }

    fn write(&mut self, _offset: u16, value: u8) {
        if let Self::Timer { remaining, pending } = self {
            *remaining = u64::from(value);
            *pending = false;
        }
    }

    fn reset(&mut self) {
        self.write(0, 0);
    }

    fn participates_in_tick(&self) -> bool {
        matches!(self, Self::Timer { .. })
    }

    fn tick(&mut self, cycles: u64) -> BusSignals {
        if let Self::Timer { remaining, pending } = self {
            if *remaining > 0 {
                *remaining = remaining.saturating_sub(cycles);
                *pending = *remaining == 0;
            }
            if *pending {
                return BusSignals::IRQ;
            }
        }
        BusSignals::EMPTY
    }
}

fn step(cpu: &mut Cpu, bus: &mut MemoryMap<BoardDevice>) -> BusSignals {
    let cycles = cpu.step(bus);
    let pins = bus.tick_devices(cycles);
    cpu.apply_signals(pins.into());
    pins
}

fn main() -> Result<(), BusError> {
    let main_program = [
        0x10, 0xCE, 0x02, 0x00, // LDS #$0200 (stack grows down into RAM)
        0x1C, 0xEF, // ANDCC #$EF (enable IRQ)
        0x86, 0x08, // LDA #$08
        0xB7, 0x80, 0x00, // STA $8000 (arm timer for 8 cycles)
        0xB6, 0x80, 0x01, // LDA $8001 (sample DIP switches)
    ];
    let irq_handler = [
        0xB6, 0x80, 0x00, // LDA $8000 (acknowledge timer IRQ)
        0x3B, // RTI
    ];
    let mut builder = MemoryMapBuilder::new();
    builder.ram(0x0100..=0x01FF)?;
    builder.fixed_rom(0xC000..=0xC00D, RomImage::from_bytes(main_program))?;
    builder.fixed_rom(0xC100..=0xC103, RomImage::from_bytes(irq_handler))?;
    builder.fixed_rom(
        0xFFF8..=0xFFF9,
        RomImage::from_bytes(0xC100u16.to_be_bytes()),
    )?;
    builder.fixed_rom(
        0xFFFE..=0xFFFF,
        RomImage::from_bytes(0xC000u16.to_be_bytes()),
    )?;
    builder.device(
        0x8000..=0x8000,
        BoardDevice::Timer {
            remaining: 0,
            pending: false,
        },
    )?;
    builder.device(0x8001..=0x8001, BoardDevice::DipSwitches(0x5A))?;

    let mut bus = builder.build();
    let mut cpu = Cpu::new();
    bus.reset();
    cpu.apply_signals(bus.tick_devices(0).into());
    cpu.reset(&mut bus);

    for _ in 0..4 {
        assert_eq!(step(&mut cpu, &mut bus), BusSignals::EMPTY);
    }
    // The timer counts the full STA instruction, then expires during the LDA.
    assert_eq!(step(&mut cpu, &mut bus), BusSignals::IRQ);
    assert_eq!(cpu.registers().a(), 0x5A);
    assert_eq!(bus.peek(0x8000), 1);
    assert_eq!(bus.tick_devices(0), BusSignals::IRQ); // A debugger peek leaves IRQ asserted.

    assert_eq!(step(&mut cpu, &mut bus), BusSignals::IRQ);
    assert_eq!(cpu.registers().pc, 0xC100);
    assert_eq!(step(&mut cpu, &mut bus), BusSignals::EMPTY);
    assert_eq!(bus.peek(0x8000), 0);
    assert_eq!(step(&mut cpu, &mut bus), BusSignals::EMPTY);
    assert_eq!(cpu.registers().pc, 0xC00E);
    println!(
        "Read DIP switches as {:#04x}, serviced the timer IRQ, and returned.",
        cpu.registers().a()
    );
    Ok(())
}
