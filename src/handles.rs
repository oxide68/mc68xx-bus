// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! Map clones share an identity. Without debug assertions the tag takes no space.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MapId(#[cfg(debug_assertions)] usize);

impl MapId {
    pub(crate) fn new() -> Self {
        #[cfg(debug_assertions)]
        {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            Self(NEXT.fetch_add(1, Ordering::Relaxed))
        }
        #[cfg(not(debug_assertions))]
        Self()
    }
}

macro_rules! handle {
    ($name:ident, $index:ty, $description:literal) => {
        #[doc = $description]
        ///
        /// Valid only for the originating builder, its map and clones of that map.
        /// With debug assertions, builders reject foreign handles and map access
        /// panics. Without them, the same index can select an unrelated resource.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name(pub(crate) $index, pub(crate) MapId);

        impl $name {
            pub(crate) fn index(self, owner: MapId) -> Option<usize> {
                (self.1 == owner).then_some(usize::from(self.0))
            }

            pub(crate) fn checked_index(self, owner: MapId, len: usize) -> usize {
                let index = self.index(owner).expect(concat!(
                    stringify!($name),
                    " belongs to a different MemoryMap"
                ));
                assert!(
                    index < len,
                    concat!(stringify!($name), " is out of bounds for this MemoryMap")
                );
                index
            }
        }
    };
}

handle!(RamId, u16, "Handle to a RAM region.");
handle!(RomId, usize, "Handle to a registered ROM image.");
handle!(BankId, u16, "Handle to a banked ROM window.");
handle!(DeviceId, u16, "Handle to a registered device.");
