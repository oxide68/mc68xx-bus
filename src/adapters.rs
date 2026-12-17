// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

use crate::{BusDevice, BusSignals, FaultGuard, MemoryMap};

macro_rules! memory {
    ($cpu:ident, $map:ty) => {
        impl<D: BusDevice> $cpu::Memory for $map {
            #[inline]
            fn read(&mut self, addr: u16) -> u8 {
                self.read(addr)
            }
            #[inline]
            fn peek(&self, addr: u16) -> u8 {
                self.peek(addr)
            }
            #[inline]
            fn write(&mut self, addr: u16, value: u8) {
                self.write(addr, value)
            }
        }
    };
}

macro_rules! adapter {
    ($cpu:ident, $($line:ident),+) => {
        memory!($cpu, MemoryMap<D>);
        memory!($cpu, FaultGuard<'_, D>);

        impl From<BusSignals> for $cpu::BusSignals {
            fn from(lines: BusSignals) -> Self {
                let mut pins = Self::default();
                $(if lines.contains(BusSignals::$line) { pins |= Self::$line; })+
                pins
            }
        }

        impl<D: BusDevice> $cpu::Clocked for MemoryMap<D> {
            fn tick(&mut self, cycles: u64) -> $cpu::BusSignals {
                self.tick_devices(cycles).into()
            }
        }
    };
}

#[cfg(feature = "mc6801")]
adapter!(mc6801_core, IRQ, NMI, RESET, TIMER_OC, TIMER_OV);
#[cfg(feature = "mc6809")]
adapter!(mc6809_core, IRQ, NMI, RESET, FIRQ);
