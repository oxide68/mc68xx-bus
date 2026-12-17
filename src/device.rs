// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

use crate::BusSignals;

/// Reason a device rejected a guarded bus access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFault {
    /// A read targeted a write-only register or port.
    WriteOnly,
    /// A write targeted a read-only register or port.
    ReadOnly,
    /// The device rejected the access for a device-specific reason.
    Rejected,
}

/// A memory-mapped device such as a peripheral, ASIC, or ROM controller.
///
/// Each window can translate offsets with [`crate::MemoryMapBuilder::map_device`]
/// or mask address bits with [`crate::MemoryMapBuilder::map_device_masked`].
/// Normal, checked and side-effect-free accesses use the same offsets.
/// Implement checked accesses to report device-specific failures to [`crate::FaultGuard`].
pub trait BusDevice {
    /// Read a byte, applying any device side effects.
    fn read(&mut self, offset: u16) -> u8;

    /// Inspect a byte without side effects.
    fn peek(&self, offset: u16) -> u8;

    /// Write a byte.
    fn write(&mut self, offset: u16, value: u8);

    /// Read a byte during a guarded bus access.
    ///
    /// Implementations that reject an access should return `Err(...)` before
    /// applying normal read side effects. By default this delegates to
    /// [`BusDevice::read`] and succeeds.
    fn read_checked(&mut self, offset: u16) -> Result<u8, DeviceFault> {
        Ok(self.read(offset))
    }

    /// Write a byte during a guarded bus access.
    ///
    /// Implementations that reject an access should return `Err(...)` before
    /// applying normal write side effects. By default this delegates to
    /// [`BusDevice::write`] and succeeds.
    fn write_checked(&mut self, offset: u16, value: u8) -> Result<(), DeviceFault> {
        self.write(offset, value);
        Ok(())
    }

    /// Reset the device during a board reset.
    fn reset(&mut self) {}

    /// Whether this device advances with cycles or can drive CPU pins.
    ///
    /// Defaults to true. Passive devices can return false to skip all ticks,
    /// including zero-cycle pin samples. Treat this as a device capability,
    /// independent of whether a timer is armed or an interrupt is pending.
    /// The map caches it at build time and refreshes it after mutable host access.
    fn participates_in_tick(&self) -> bool {
        true
    }

    /// Advance by `cycles` CPU cycles and return the complete pin snapshot.
    ///
    /// Zero cycles sample the current pins without advancing time. Timing must
    /// behave consistently whether cycles are delivered individually or in batches.
    fn tick(&mut self, _cycles: u64) -> BusSignals {
        BusSignals::EMPTY
    }
}

impl BusDevice for () {
    fn participates_in_tick(&self) -> bool {
        false
    }

    fn read(&mut self, _offset: u16) -> u8 {
        0xFF
    }

    fn peek(&self, _offset: u16) -> u8 {
        0xFF
    }

    fn write(&mut self, _offset: u16, _value: u8) {}
}

impl<T: BusDevice + ?Sized> BusDevice for Box<T> {
    fn read(&mut self, offset: u16) -> u8 {
        (**self).read(offset)
    }

    fn peek(&self, offset: u16) -> u8 {
        (**self).peek(offset)
    }

    fn write(&mut self, offset: u16, value: u8) {
        (**self).write(offset, value)
    }

    fn read_checked(&mut self, offset: u16) -> Result<u8, DeviceFault> {
        (**self).read_checked(offset)
    }

    fn write_checked(&mut self, offset: u16, value: u8) -> Result<(), DeviceFault> {
        (**self).write_checked(offset, value)
    }

    fn reset(&mut self) {
        (**self).reset()
    }

    fn participates_in_tick(&self) -> bool {
        (**self).participates_in_tick()
    }

    fn tick(&mut self, cycles: u64) -> BusSignals {
        (**self).tick(cycles)
    }
}
