//! A 64 KiB memory map for [`mc6809_core`] with RAM, ROM, banking, and MMIO.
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
//! Run the examples from the oxide68 workspace to use its local core patch.
//!
//! - `cargo run -p mc6809-bus --example banked_rom` switches ROM banks from CPU code.
//! - `cargo run -p mc6809-bus --example static_mmio` runs an IRQ timer and DIP switches with enum dispatch.
//! - `cargo run -p mc6809-bus --example boxed_mmio` maps different device types with `device_boxed`.
//!
//! # Custom memory controllers
//!
//! Use [`MemoryMapBuilder::device`] for a single window. For a controller
//! with several windows, register it once and map each range separately.
//! Here a simplified three-socket ROM board keeps its selector, switchable
//! window and fixed ROM in one device. Each socket holds one 32 KiB page.
//!
//! ```
//! use mc6809_bus::{BusDevice, MemoryMapBuilder};
//! use mc6809_core::Memory;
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
//! # Ok::<(), mc6809_bus::BusError>(())
//! ```

mod builder;
mod device;
mod error;
mod map;
mod rom;

pub use builder::MemoryMapBuilder;
pub use device::{BusDevice, DeviceFault, DeviceId};
pub use error::BusError;
pub use map::{BusAccess, BusFault, BusFaultKind, FaultGuard, MemoryMap, RamId};
pub use rom::{BankId, BankSwitchConfig, RomId, RomImage};
