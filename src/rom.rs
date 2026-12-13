use std::path::Path;

use crate::BusError;

/// Owned bytes for a fixed or banked ROM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RomImage {
    data: Vec<u8>,
}

impl RomImage {
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self { data: bytes.into() }
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, BusError> {
        Ok(Self::from_bytes(std::fs::read(path)?))
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.data
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.data
    }
}

impl AsRef<[u8]> for RomImage {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl From<Vec<u8>> for RomImage {
    fn from(bytes: Vec<u8>) -> Self {
        Self::from_bytes(bytes)
    }
}

/// Index of a ROM image in the map built by the originating builder.
///
/// Using this handle with a different map addresses that map's ROM image at the
/// same index, or panics if the index is out of bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RomId(pub(crate) usize);

/// Index of a banked ROM in the map built by the originating builder.
///
/// Using this handle with a different map addresses that map's ROM at the
/// same index, or panics if the index is out of bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BankId(pub(crate) u16);

/// Configuration for a memory-mapped bank-switch register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankSwitchConfig {
    /// Bits retained in the latch. At least one bit must be at or above `shift`.
    pub mask: u8,
    /// Right shift applied after masking to select a bank. Must be less than 8.
    pub shift: u8,
    /// Whether reads return the masked latch value. Write-only latches read as open bus.
    pub readable: bool,
}

impl BankSwitchConfig {
    pub const fn write_only(mask: u8) -> Self {
        Self::bitfield(mask, 0, false)
    }

    pub const fn read_write(mask: u8) -> Self {
        Self::bitfield(mask, 0, true)
    }

    pub const fn bitfield(mask: u8, shift: u8, readable: bool) -> Self {
        Self {
            mask,
            shift,
            readable,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct FixedRomView {
    pub base_offset: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct BankedRom {
    pub rom_base: usize,
    pub bank_size: usize,
    pub bank_count: usize,
    pub initial_bank: usize,
    pub active_bank: usize,
    pub active_base: usize,
}

impl BankedRom {
    pub fn set_bank(&mut self, bank: usize) {
        self.active_bank = bank % self.bank_count;
        self.active_base = self.rom_base + self.active_bank * self.bank_size;
    }

    pub fn reset(&mut self) {
        self.set_bank(self.initial_bank);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BankSwitchState {
    pub bank: BankId,
    pub config: BankSwitchConfig,
    pub latch: u8,
}
