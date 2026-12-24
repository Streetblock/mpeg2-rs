# mpeg2-rs

`mpeg2` is a `no_std` Rust library for MPEG-2 transport streams. Read a
single frame with `Packet` or recover packet boundaries in a byte stream
with `Synchronizer`. This project is independent of the MPEG group.

| Input frame | Returned bytes |
| --- | --- |
| 188-byte MPEG-TS | Complete frame |
| 192-byte M2TS | TS packet after the four-byte prefix |
| 204-byte TS with parity | TS packet before the 16 parity bytes |

The packet format is specified in
[ITU-T H.222.0, section 2.4.3](https://www.itu.int/rec/T-REC-H.222.0/en).
M2TS timestamps and parity are stripped. The library does not correct errors
or check parity.

## Read a packet

```rust
use mpeg2::ts::Packet;

let mut frame = [0xff; 188];
frame[..4].copy_from_slice(&[0x47, 0x41, 0x23, 0x10]);
let packet = Packet::parse(&frame).expect("valid TS frame");
assert_eq!(packet.pid(), 0x123);
assert!(packet.payload_unit_start_indicator());
assert_eq!(packet.continuity_counter(), 0);
assert_eq!(packet.payload().unwrap(), Some(&frame[4..]));
assert_eq!(packet.as_bytes(), &frame);
```

Pass exactly one frame. `Packet::parse` checks the size and sync byte so
the header remains available for diagnostics. `adaptation_field()` and
`payload()` check the packet layout and optional field boundaries. An empty
adaptation field differs from an absent field. PCR and OPCR expose the
33-bit base, extension and combined 27 MHz ticks. The parser also reads
splice information, private bytes, LTW and piecewise rate. Individual
extension descriptors remain opaque. Check the transport error and
scrambling flags before using the payload.

## Try a stream

Use Rust 1.95 or newer for the examples and tests. From a checkout, run

```sh
cargo test --locked
cargo run --locked --example pids < recording.ts
```

The [example](examples/pids.rs) prints one hexadecimal PID and packet count
per line and reports gaps on stderr. It uses the library's own synchronizer.

Feed arbitrary chunks to `Synchronizer::new()` or restrict the search with
`Synchronizer::with_format(FrameFormat::Ts188)`. Each `feed` consumes all
input. A callback receives a borrowed packet or a range of skipped bytes.
Offsets count from the start of the stream and include the M2TS prefix.
Call `finish` to deliver pending frames and report the trailing gap.
Use `reset` to discard pending bytes on a seek. Both restart offsets at zero.

Detection uses three plausible headers at a constant stride, or two to
recover the previous format after loss. During normal operation the next
sync byte confirms a boundary. At EOF two headers or a single exact-fit
frame can suffice. A short, damaged or ambiguous input can be misidentified.
Use a known format where possible. At most 615 bytes remain buffered between
calls, with no heap allocation.

## Architecture

The packet reader uses only `core`. It borrows the packet, performs no heap
allocation and has no runtime dependencies. The caller owns the input buffer
and chooses the I/O model. The library forbids unsafe code.

[`mpeg-ts`](https://crates.io/crates/mpeg-ts) and
[`mpeg2ts-reader`](https://crates.io/crates/mpeg2ts-reader) serve as
independent references only in tests and benchmarks. To stress the parser
with reproducible mutations and random input boundaries, run
`MPEG2_FUZZ_CASES=250000 cargo test --release --locked --test robustness`.

For future stream processing, let callers limit buffering.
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

`cargo bench --locked --bench sync` measures auto-detection, synchronization
and checked payload lengths for all three formats. It scans 32,768 synthetic
frames with a PCR every 16 packets. The initial local run (Linux x86-64,
Core i9-13900H, Rust 1.100.1) took 8.7–9.4 ns/packet for 1,316-byte chunks
and 5.9–6.1 ns/packet for 16 KiB chunks. The synchronizer occupied 648 bytes.
These measurements exclude I/O and processing the contents of the payload.

## Scope

The [development roadmap](ROADMAP.md) (in German) starts with a transport
demuxer for GStreamer. It covers MPEG-2 video parsing, decoding and encoding
(H.262), transport stream multiplexing and later MP4 interoperability.
The library currently implements packet parsing and synchronization.
Program selection, continuity tracking across packets and PES assembly
are planned for M2.

## License

Choose either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE). Dependencies retain their own
licenses.
