// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

/// Asserted board signals. CPU adapters forward supported lines by name.
/// MC6801 ignores FIRQ. MC6809 ignores TIMER_OC and TIMER_OV.
/// Use the raw snapshot to inspect all lines before conversion.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
#[must_use = "apply the sampled signals to the CPU or explicitly discard them"]
pub struct BusSignals(u8);

impl BusSignals {
    pub const EMPTY: Self = Self(0);
    pub const NMI: Self = Self(1);
    pub const FIRQ: Self = Self(2);
    pub const IRQ: Self = Self(4);
    pub const RESET: Self = Self(8);
    pub const TIMER_OC: Self = Self(16);
    pub const TIMER_OV: Self = Self(32);

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, lines: Self) -> bool {
        self.0 & lines.0 == lines.0
    }
}

impl std::ops::BitOrAssign for BusSignals {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
impl std::ops::BitOr for BusSignals {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}
