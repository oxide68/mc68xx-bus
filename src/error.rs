// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

use std::{error::Error, fmt, io, ops::RangeInclusive};

use crate::{BankId, DeviceId, RamId, RomId};

/// An error loading a ROM image or registering a memory map region.
#[derive(Debug)]
pub enum BusError {
    InvalidRange {
        start: u16,
        end: u16,
    },
    Overlap {
        new_range: RangeInclusive<u16>,
        existing_range: RangeInclusive<u16>,
    },
    /// The physical RAM must fit in the window and contain at least one byte.
    InvalidRamSize {
        size: usize,
        window_size: usize,
    },
    /// No such RAM index, or a foreign handle detected with debug assertions.
    InvalidRamId(RamId),
    /// A view would extend past the physical RAM buffer.
    InvalidRamView {
        ram_size: usize,
        offset: usize,
        window_size: usize,
    },
    RomSizeMismatch {
        expected: usize,
        actual: usize,
    },
    /// No such ROM image index, or a foreign handle detected with debug assertions.
    InvalidRomId(RomId),
    InvalidRomView {
        rom_size: usize,
        offset: usize,
        window_size: usize,
    },
    InvalidBankSize {
        rom_size: usize,
        bank_size: usize,
        window_size: usize,
    },
    InvalidInitialBank {
        initial_bank: usize,
        bank_count: usize,
    },
    /// No such banked window index, or a foreign handle detected with debug assertions.
    InvalidBankId(BankId),
    InvalidBankSwitchConfig {
        mask: u8,
        shift: u8,
    },
    /// No such device index, or a foreign handle detected with debug assertions.
    InvalidDeviceId(DeviceId),
    InvalidDeviceOffset {
        base_offset: u16,
        window_size: usize,
    },
    Io(io::Error),
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange { start, end } => {
                write!(f, "empty address range {start:#06x}..={end:#06x}")
            }
            Self::Overlap {
                new_range,
                existing_range,
            } => write!(
                f,
                "address range {:#06x}..={:#06x} overlaps {:#06x}..={:#06x}",
                new_range.start(),
                new_range.end(),
                existing_range.start(),
                existing_range.end(),
            ),
            Self::InvalidRamSize { size, window_size } => {
                write!(f, "invalid RAM size {size} for a {window_size}-byte window")
            }
            Self::InvalidRamId(ram) => write!(f, "unknown RAM handle {ram:?}"),
            Self::InvalidRamView {
                ram_size,
                offset,
                window_size,
            } => write!(
                f,
                "RAM view offset {offset} with {window_size}-byte window exceeds {ram_size}-byte RAM"
            ),
            Self::RomSizeMismatch { expected, actual } => {
                write!(f, "expected {expected} ROM bytes, got {actual}")
            }
            Self::InvalidRomId(rom) => write!(f, "unknown ROM handle {rom:?}"),
            Self::InvalidRomView {
                rom_size,
                offset,
                window_size,
            } => write!(
                f,
                "ROM view offset {offset} with {window_size}-byte window exceeds {rom_size}-byte ROM"
            ),
            Self::InvalidBankSize {
                rom_size,
                bank_size,
                window_size,
            } => write!(
                f,
                "invalid bank size {bank_size} for a {rom_size}-byte ROM and {window_size}-byte window"
            ),
            Self::InvalidInitialBank {
                initial_bank,
                bank_count,
            } => write!(
                f,
                "initial bank {initial_bank} is outside the {bank_count} available banks"
            ),
            Self::InvalidBankId(bank) => write!(f, "unknown bank handle {bank:?}"),
            Self::InvalidBankSwitchConfig { mask, shift } => {
                write!(f, "invalid bank-switch mask {mask:#04x} and shift {shift}")
            }
            Self::InvalidDeviceId(device) => write!(f, "unknown device handle {device:?}"),
            Self::InvalidDeviceOffset {
                base_offset,
                window_size,
            } => write!(
                f,
                "device offset {base_offset:#06x} with {window_size}-byte window overflows u16"
            ),
            Self::Io(error) => write!(f, "could not load ROM image: {error}"),
        }
    }
}

impl Error for BusError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for BusError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
