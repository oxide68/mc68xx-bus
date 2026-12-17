// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! A 64 KiB memory map for 8-bit MC68xx boards with RAM, ROM, banking, and MMIO.
//!
//! No CPU is required. Enable `mc6801`, `mc6809`, or both for the corresponding
//! core Memory and Clocked implementations. Use [`MemoryMap::tick_devices`]
//! for raw bus signals or the chosen core’s Clocked::tick for CPU signals.
//!
//! Use [`MemoryMapBuilder`] to register address ranges before running the CPU.
//! Choose `MemoryMap<()>` for a board without devices, a concrete device type
//! or enum for static dispatch, or the default boxed devices for heterogeneous
//! devices. RAM, ROM, and bank-switch registers always use static dispatch.
//!
//! After each CPU step, tick the bus with the instruction's cycle count and
//! apply the resulting pin snapshot to the CPU. At startup and on release of
//! RESET, reset the bus before the CPU fetches its reset vector. Sample the bus
//! with zero cycles after resetting it and apply the snapshot so the CPU sees
//! any reasserted RESET before the vector fetch.
//!
//! - `cargo run -p mc68xx-bus --features mc6801 --example mc6801` copies a 16-bit constant to RAM.
//! - `cargo run -p mc68xx-bus --features mc6809 --example banked_rom` switches ROM banks from CPU code.
//! - `cargo run -p mc68xx-bus --features mc6809 --example static_mmio` runs an IRQ timer and DIP switches with enum dispatch.
//! - `cargo run -p mc68xx-bus --example boxed_mmio` maps different device types with `device_boxed`.
//!
//! # Address decoding
//!
//! [`MemoryMap`] uses the high byte of each address to index a table of 256
//! pages, each covering 256 bytes. **Mappings can start and end at any byte.**
//! Pages only guide address lookup. They leave alignment and ROM bank size
//! up to the board and are independent of the MC6809 direct page
//! register.
//!
//! A single window at `0x4000..=0xbfff` spans 128 full pages. All 128 entries
//! refer to the same mapping without copying its contents. With a base offset
//! of zero, an access at `0x8234` selects page `0x82` and reaches offset
//! `0x4234` within the window. Offsets continue across page boundaries.
//!
//! # Mirrored RAM and registers
//!
//! [`MemoryMapBuilder::mirrored_ram`] repeats a physical buffer and
//! [`MemoryMapBuilder::ram_view`] exposes any slice of it at another address.
//! For devices, specify the address bits decoded within each window.
//!
//! ```
//! use mc68xx_bus::{BusDevice, MemoryMapBuilder};
//!
//! struct Ports([u8; 4]);
//! impl BusDevice for Ports {
//!     fn read(&mut self, offset: u16) -> u8 { self.peek(offset) }
//!     fn peek(&self, offset: u16) -> u8 { self.0[offset as usize] }
//!     fn write(&mut self, offset: u16, value: u8) { self.0[offset as usize] = value; }
//! }
//!
//! let mut builder = MemoryMapBuilder::new();
//! let ports = builder.device_mirrored(0x2000..=0x20ff, Ports([0; 4]), 3)?;
//! builder.map_device_masked(0x3000..=0x30ff, ports, 1)?;
//! let mut bus = builder.build();
//! bus.write(0x20fd, 42);
//! assert_eq!(bus.peek(0x2001), 42);
//! assert_eq!(bus.read(0x3003), 42);
//! # Ok::<(), mc68xx_bus::BusError>(())
//! ```
//!
//! # Custom memory controllers
//!
//! Use [`MemoryMapBuilder::device`] for a single window. For a controller
//! with several windows, register it once and map each range separately.
//! Here a simplified three-socket ROM board keeps its selector, switchable
//! window and fixed ROM in one device. Each socket holds one 32 KiB page.
//!
//! ```
//! use mc68xx_bus::{BusDevice, MemoryMapBuilder};
//!
//! struct Controller {
//!     sockets: [Vec<u8>; 3],
//!     selected: u8,
//! }
//!
//! impl BusDevice for Controller {
//!     fn read(&mut self, address: u16) -> u8 {
//!         self.peek(address)
//!     }
//!
//!     fn peek(&self, address: u16) -> u8 {
//!         match address {
//!             0x4000..=0xbfff => self.sockets.get(usize::from(self.selected))
//!                 .map_or(0xff, |rom| rom[usize::from(address - 0x4000)]),
//!             // The final 16 KiB of socket 2 always supplies the vectors.
//!             0xc000..=0xffff => self.sockets[2][usize::from(address - 0x8000)],
//!             _ => 0xff,
//!         }
//!     }
//!
//!     fn write(&mut self, address: u16, value: u8) {
//!         if (0x2000..=0x23ff).contains(&address) {
//!             self.selected = value;
//!         }
//!     }
//!
//!     fn reset(&mut self) {
//!         self.selected = 0;
//!     }
//! }
//!
//! let mut builder = MemoryMapBuilder::new();
//! let id = builder.add_device(Controller {
//!     sockets: [0x14, 0x15, 0x18].map(|byte| vec![byte; 0x8000]),
//!     selected: 0,
//! });
//! // Matching the base offset to the range start preserves CPU addresses.
//! builder.map_device(0x2000..=0x23ff, id, 0x2000)?;
//! builder.map_device(0x4000..=0xbfff, id, 0x4000)?;
//! builder.map_device(0xc000..=0xffff, id, 0xc000)?;
//! let mut bus = builder.build();
//! assert_eq!(bus.read(0x4000), 0x14);
//! bus.write(0x23ff, 1);
//! assert_eq!(bus.peek(0xbfff), 0x15);
//! assert_eq!(bus.read(0xffff), 0x18);
//! # Ok::<(), mc68xx_bus::BusError>(())
//! ```

#[cfg(any(feature = "mc6801", feature = "mc6809"))]
mod adapters;
mod signals;
pub use signals::BusSignals;
mod handles;
pub use handles::{BankId, DeviceId, RamId, RomId};
mod builder;
mod device;
mod error;
mod map;
mod rom;

pub use builder::MemoryMapBuilder;
pub use device::{BusDevice, DeviceFault};
pub use error::BusError;
pub use map::{BusAccess, BusFault, BusFaultKind, FaultGuard, MemoryMap};
pub use rom::{BankSwitchConfig, RomImage};
