// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The oxide68 Contributors

//! Run with cargo bench -p mc68xx-bus --bench dispatch.
use mc68xx_bus::{BusDevice, MemoryMapBuilder, RomImage};
use std::{hint::black_box, time::Instant};

struct Register(u8);
impl BusDevice for Register {
    fn peek(&self, offset: u16) -> u8 {
        self.0 ^ offset as u8
    }
    fn read(&mut self, offset: u16) -> u8 {
        self.peek(offset)
    }
    fn write(&mut self, _: u16, value: u8) {
        self.0 = value;
    }
}

// Keep the address trace and map opaque, but allow inlining within each access.
fn measure(name: &str, mut access: impl FnMut(u16) -> u8) {
    const COUNT: usize = 2048;
    let trace = black_box(std::array::from_fn::<_, COUNT, _>(|i| {
        (i as u16).wrapping_mul(40503)
    }));
    let mut samples = [0u128; 9];
    for ns in &mut samples {
        let start = Instant::now();
        let mut sum = 0u32;
        for _ in 0..512 {
            for &addr in black_box(&trace) {
                sum += u32::from(access(addr));
            }
        }
        black_box(sum);
        *ns = start.elapsed().as_nanos();
    }
    samples.sort_unstable();
    println!(
        "{name:20} {:6.2} ns/op",
        samples[4] as f64 / (COUNT * 512) as f64
    );
}

fn main() {
    let mut b = MemoryMapBuilder::<Register>::new();
    b.ram(0..=0x1fff).unwrap();
    b.device(0x2000..=0x23ff, Register(3)).unwrap();
    b.device(0x2400..=0x247f, Register(4)).unwrap();
    b.device(0x2480..=0x24ff, Register(5)).unwrap();
    for i in 0..16 {
        let start = 0x3000 + i * 16;
        b.device(start..=start + 15, Register(i as u8)).unwrap();
    }
    b.banked_rom(
        0x4000..=0xbfff,
        RomImage::from_bytes(vec![5; 0x20000]),
        0x8000,
    )
    .unwrap();
    b.fixed_rom(0xc000..=0xffff, RomImage::from_bytes(vec![7; 0x4000]))
        .unwrap();
    let mut map = black_box(b.build());
    measure("RAM read", |a| map.read(a & 0x1fff));
    measure("RAM write", |a| {
        map.write(a & 0x1fff, a as u8);
        0
    });
    black_box(&map);
    measure("fixed ROM", |a| map.read(a | 0xc000));
    measure("banked ROM", |a| map.read(0x4000 + (a & 0x7fff)));
    measure("device", |a| map.read(0x2000 | (a & 1023)));
    let mut boxed = MemoryMapBuilder::new();
    boxed.device_boxed(0x2000..=0x23ff, Register(3)).unwrap();
    let mut boxed = black_box(boxed.build());
    measure("boxed device", |a| boxed.read(0x2000 | (a & 1023)));
    measure("mixed 2", |a| map.read(0x2400 | (a & 255)));
    measure("mixed 16", |a| map.read(0x3000 | (a & 255)));
    let mut guard = map.fault_guard();
    measure("guarded fixed", |a| guard.read(a | 0xc000));
    measure("guarded mixed 16", |a| guard.read(0x3000 | (a & 255)));
    measure("guarded mix", |a| {
        guard.read(match a & 7 {
            0 => a & 0x1fff,
            1 => 0x2000 | (a & 1023),
            2 | 3 => 0x4000 + (a & 0x7fff),
            _ => a | 0xc000,
        })
    });
    assert!(guard.fault().is_none());
}
