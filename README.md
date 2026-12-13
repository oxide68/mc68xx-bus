# mc68xx-bus

Build a 64 KiB memory map for an 8-bit board. The builder checks ranges and
overlaps once. The running board can read, write, inspect memory without side
effects, switch ROM banks, and sample device signals without allocating in the
bus access path.

The crate uses Rust's standard library and has no default dependencies. The
optional `mc6801` and `mc6809` features implement each core's memory and clock
interfaces. Both can be enabled together. The oxide68 workspace supplies local
core versions through Cargo patches. The `mc6809` feature currently requires
the local core with `Memory::peek`. The examples and CPU integration tests also
use its single-argument `Cpu::apply_signals`. The crates.io 0.4.0 release lacks
these APIs.

## Map a ROM once and expose two windows

This board has 8 KiB of RAM, a switchable 16 KiB window and a fixed window
containing the last bank. The CPU can switch banks by writing to a latch.

```rust
use mc68xx_bus::{BankSwitchConfig, BusError, MemoryMapBuilder, RomImage};

fn main() -> Result<(), BusError> {
    let mut builder = MemoryMapBuilder::<()>::new();
    builder.ram(0x0000..=0x1fff)?;

    let mut bytes = vec![0x11; 0x8000];
    bytes[0x4000..].fill(0x22);
    let image = builder.rom(RomImage::from_bytes(bytes));
    let bank = builder.banked_rom_view(0x4000..=0x7fff, image, 0x4000)?;
    builder.fixed_rom_view(0xc000..=0xffff, image, 0x4000)?;
    builder.bank_switch_at(0x2000, bank, BankSwitchConfig::read_write(1))?;

    let mut bus = builder.build();
    assert_eq!(bus.read(0x4000), 0x11);
    assert_eq!(bus.peek(0xc000), 0x22);
    bus.write(0x2000, 1);
    assert_eq!(bus.read(0x4000), 0x22);
    Ok(())
}
```

## Choosing a device model

- Use `MemoryMapBuilder::<()>` for RAM, ROM and simple bank switching.
- Use a [concrete device enum](examples/static_mmio.rs) for static dispatch
  or [boxed devices](examples/boxed_mmio.rs) to mix independent types.
- For custom banking, implement `BusDevice`, call `add_device` once and use
  `map_device` for each window. Passing the window's start as the base offset
  preserves the CPU address. The [crate documentation](src/lib.rs) includes
  a three-socket controller.
- For strict emulation, wrap one CPU step in `bus.fault_guard()`. Inspect
  `into_fault()` afterwards. The first fault suppresses later reads and writes
  in that scope. Earlier effects remain visible.

## Measuring dispatch

Run `cargo bench -p mc68xx-bus --bench dispatch` from the workspace. Each row
reports the median of nine timed batches of 1,048,576 accesses to a repeatable
address trace. Map construction and trace generation are outside the timer.
Compare the same row across builds on an idle machine with the same compiler
and profile. The guarded mix uses a single guard for the batch, so it excludes
per-instruction guard setup, CPU execution and device clocking.

The bus indexes 256 pages by the high address byte. One mapping covering
an entire page needs no range search. Partial or shared pages scan just
their own ranges. Any byte boundary is valid. RAM regions share a buffer,
and ROM images share another. Registering additional images can copy bytes
during construction. Multiple views into a registered image share its data.
