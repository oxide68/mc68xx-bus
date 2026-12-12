//! A 64 KiB memory map for [`mc6809_core`] with RAM, ROM, banking, and MMIO.
//!
//! Use [`MemoryMapBuilder`] to register address ranges before running the CPU.
//! Choose `MemoryMap<()>` for a board without devices, a concrete device type
//! or enum for static dispatch, or the default boxed devices for heterogeneous
//! MMIO. RAM, ROM, and bank-switch registers always use static dispatch.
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
//! - `cargo run -p mc6809-bus --example boxed_mmio` maps different device types with `io_boxed`.

mod builder;
mod device;
mod error;
mod map;
mod rom;

pub use builder::MemoryMapBuilder;
pub use device::{DeviceFault, DeviceId, IoDevice};
pub use error::BusError;
pub use map::{BusAccess, BusFault, BusFaultKind, FaultGuard, MemoryMap, RamId};
pub use rom::{BankId, BankSwitchConfig, RomId, RomImage};
