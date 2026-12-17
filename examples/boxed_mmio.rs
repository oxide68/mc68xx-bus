// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! Map two different peripheral types on the same bus with `device_boxed`.
//! Peeking leaves the input byte available. Reading consumes it, and writing
//! sends a lowercase copy to the output port.
//!
//! Run with `cargo run -p mc68xx-bus --example boxed_mmio`.

use mc68xx_bus::{BusDevice, BusError, MemoryMap, MemoryMapBuilder};

struct InputPort(Option<u8>);

impl BusDevice for InputPort {
    fn read(&mut self, _offset: u16) -> u8 {
        self.0.take().unwrap_or(0xFF)
    }

    fn peek(&self, _offset: u16) -> u8 {
        self.0.unwrap_or(0xFF)
    }

    fn write(&mut self, _offset: u16, _value: u8) {}
}

struct OutputPort(u8);

impl BusDevice for OutputPort {
    fn read(&mut self, offset: u16) -> u8 {
        self.peek(offset)
    }

    fn peek(&self, _offset: u16) -> u8 {
        self.0
    }

    fn write(&mut self, _offset: u16, value: u8) {
        self.0 = value;
    }
}

fn main() -> Result<(), BusError> {
    let mut builder = MemoryMapBuilder::new();
    builder.device_boxed(0x8000..=0x8000, InputPort(Some(b'A')))?;
    let output = builder.device_boxed(0x8001..=0x8001, OutputPort(0))?;
    let mut bus: MemoryMap = builder.build();

    // Peek leaves the input available. The next bus read consumes it.
    assert_eq!(bus.peek(0x8000), b'A');
    let byte = bus.read(0x8000);
    assert_eq!(bus.peek(0x8000), 0xFF);
    bus.write(0x8001, byte.to_ascii_lowercase());

    // The device handle also gives the host direct access to register offset 0.
    let echoed = bus.device(output).peek(0);
    assert_eq!(echoed, b'a');
    println!(
        "Read {:?} and wrote {:?}.",
        char::from(byte),
        char::from(echoed)
    );
    Ok(())
}
