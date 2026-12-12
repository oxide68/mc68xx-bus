use mc6809_core::BusSignals;

/// Index of an I/O device in the map built by the originating builder.
///
/// Using this handle with a different map addresses that map's device at the
/// same index, or panics if the index is out of bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceId(pub(crate) u16);

/// Reason a peripheral rejected a guarded bus access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFault {
    /// A read targeted a write-only register or port.
    WriteOnly,
    /// A write targeted a read-only register or port.
    ReadOnly,
    /// The device rejected the access for a device-specific reason.
    Rejected,
}

/// A memory-mapped peripheral with register offsets relative to its mapped start.
pub trait IoDevice {
    /// Read a register, applying any device side effects.
    fn read(&mut self, offset: u16) -> u8;

    /// Inspect a register without side effects.
    fn peek(&self, offset: u16) -> u8;

    /// Write a register.
    fn write(&mut self, offset: u16, value: u8);

    /// Read a register during a guarded bus access.
    ///
    /// Implementations that reject an access should return `Err(...)` before
    /// applying normal read side effects. By default this delegates to
    /// [`IoDevice::read`] and succeeds.
    fn read_checked(&mut self, offset: u16) -> Result<u8, DeviceFault> {
        Ok(self.read(offset))
    }

    /// Write a register during a guarded bus access.
    ///
    /// Implementations that reject an access should return `Err(...)` before
    /// applying normal write side effects. By default this delegates to
    /// [`IoDevice::write`] and succeeds.
    fn write_checked(&mut self, offset: u16, value: u8) -> Result<(), DeviceFault> {
        self.write(offset, value);
        Ok(())
    }

    /// Reset the device during a board reset.
    fn reset(&mut self) {}

    /// Whether this device advances with cycles or can drive CPU pins.
    ///
    /// The builder samples this once at build time. Devices that return false
    /// are skipped during ticks and cannot drive pins through the bus.
    fn participates_in_tick(&self) -> bool {
        false
    }

    /// Advance by `cycles` CPU cycles and return the complete pin snapshot.
    ///
    /// Zero cycles sample the current pins without advancing time. Timing must
    /// behave consistently whether cycles are delivered individually or in batches.
    fn tick(&mut self, _cycles: u64) -> BusSignals {
        BusSignals::EMPTY
    }
}

impl IoDevice for () {
    fn read(&mut self, _offset: u16) -> u8 {
        0xFF
    }

    fn peek(&self, _offset: u16) -> u8 {
        0xFF
    }

    fn write(&mut self, _offset: u16, _value: u8) {}
}

impl<T: IoDevice + ?Sized> IoDevice for Box<T> {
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
