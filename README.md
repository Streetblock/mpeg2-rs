# mpeg2-rs

`mpeg2` is a `no_std` Rust library for MPEG-2 transport streams. The
initial API reads the packet identifier (PID) and borrows the 188-byte TS
packet from a single frame. This project is independent of the MPEG group.

| Input frame | Returned bytes |
| --- | --- |
| 188-byte MPEG-TS | Complete frame |
| 192-byte M2TS | TS packet after the four-byte prefix |
| 204-byte TS with parity | TS packet before the 16 parity bytes |

The caller supplies one complete frame. The parser checks its length and
the sync byte at the expected offset. It does not validate parity or decode
the media. The packet format is specified in
[ITU-T H.222.0, section 2.4.3](https://www.itu.int/rec/T-REC-H.222.0/en).

## Read a packet

```rust
use mpeg2::ts::Packet;

let mut frame = [0xff; 188];
frame[..4].copy_from_slice(&[0x47, 0x41, 0x23, 0x10]);
let packet = Packet::parse(&frame).expect("valid TS frame");
assert_eq!(packet.pid(), 0x123);
assert_eq!(packet.as_bytes(), &frame);
```

## Try a stream

Use Rust 1.95 or newer for the examples and tests. From a checkout, run

```sh
cargo test --locked
cargo run --locked --example pids < recording.ts
```

The example prints one hexadecimal PID and packet count per line. It uses
[`mpeg-ts`](https://crates.io/crates/mpeg-ts) to recover packet boundaries
across arbitrary reads. Tests compare all PID and flag combinations with
`mpeg-ts` and [`mpeg2ts-reader`](https://crates.io/crates/mpeg2ts-reader).
Both are development dependencies only.

## Architecture

The packet reader uses only `core`. It borrows the packet, performs no heap
allocation and has no runtime dependencies. The caller owns the input buffer
and chooses the I/O model. The library forbids unsafe code.

Keep packet parsing usable on its own. For future stream processing, feed
bounded chunks into explicit state machines and let callers limit buffering.
Use `alloc` for components that benefit from owned storage, such as reference
pictures. Check dimensions and sizes before allocating and reuse buffers.
A video decoder should accept an elementary stream independently of the
transport or container that carried it. Keep file access, threads and
GStreamer in adapters that can use `std`. Introduce a shared abstraction
only when concrete integrations need it.

## Portability

Run the test suite on Linux. Check the library separately on each target
with the corresponding Rust target component installed.

```sh
cargo build --locked --lib --no-default-features --target thumbv7em-none-eabi
cargo build --locked --lib --no-default-features --target x86_64-unknown-freebsd
cargo build --locked --lib --no-default-features --target x86_64-pc-windows-msvc
cargo build --locked --lib --no-default-features --target aarch64-apple-darwin
```

The bare-metal target checks that the library builds without `std`. Cross-builds
do not test runtime behavior. Run native tests on each OS before claiming support.

## Benchmark

`cargo bench --locked --bench pid` compares the cost of checking the sync byte
and reading the PID on aligned, in-memory packets. Set `MPEG2_TS_SAMPLE` to a
188-byte TS recording to replace the synthetic input. Each method must yield
the same PID sum. A run reports the median of 15 rounds and excludes I/O,
resynchronization and video decoding.

## Scope

The [development roadmap](ROADMAP.md) (in German) starts with a transport
demuxer for GStreamer. It covers MPEG-2 video parsing, decoding and encoding
(H.262), transport stream multiplexing and later MP4 interoperability.
Only the single-packet reader is implemented in the library today.

## License

Choose either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE). Dependencies retain their own
licenses.
