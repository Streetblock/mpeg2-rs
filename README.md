# mpeg2-rs

`mpeg2` is a `no_std` Rust library for MPEG-2 transport streams. Read a
single frame with `Packet` or recover packet boundaries in a byte stream
with `Synchronizer`. Enable `alloc` to select a program and extract its
elementary streams with `Demuxer`. This project is independent of the MPEG group.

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

## Demultiplex a program

The [demux example](examples/demux.rs) reads standard input. Run it once
to see programs, stream types, PIDs and timestamps. Supply a program number
and PID to write that elementary stream to standard output. The second
command assumes program 1 carries MPEG-2 video on PID 65.

```sh
cargo run --locked --features alloc --example demux < recording.ts
cargo run --locked --features alloc --example demux -- 1 0x41 < recording.ts > video.m2v
```

By default, `ts::demux::Demuxer` follows the first program in the PAT.
`select_program(Some(number), ...)` works before or after discovery.
An unavailable selection stays pending. The demuxer waits for a complete,
CRC-checked PMT before routing the new tracks. It retains up to 256 program
entries and 64 tracks for one selected program. Larger maps produce an
explicit error. These are implementation limits.

- Pass each synchronized `Packet` to `push`. `PesStart` includes the raw
  header and extended PTS/DTS in 90 kHz ticks. `Pcr` uses 27 MHz ticks.
  Timestamps share the program clock epoch. Rollover correction assumes
  the nearest epoch, so gaps exceeding half a wrap need a fresh time anchor.
- `Data` borrows a payload fragment for the callback. Track fragments by PID
  until `PesEnd`. If a stream is interrupted, discard that PID's pending
  fragments on `PesAborted`. The example writes immediately and cannot undo
  earlier writes. Discard its output if extraction fails.
- Drain `Synchronizer::finish` into the demuxer first, then call
  `Demuxer::finish` to close unbounded PES packets and report truncated input.
  On seek, reset both without draining. The requested program is preserved.

For a single known PES PID, `ts::pes::PesAssembler` needs no heap. It buffers
at most 264 header bytes. A caller using it directly handles continuity,
scrambling and extraction of the TS payload.

## Architecture

The default build uses only `core`. The optional demuxer uses `alloc` for
bounded PSI sections, tables and per-track state. Each tracked PID retains
one previous payload packet for duplicate detection. Elementary stream
bodies are delivered incrementally. Both builds have no third-party runtime
dependencies and forbid unsafe code.

[`mpeg-ts`](https://crates.io/crates/mpeg-ts) and
[`mpeg2ts-reader`](https://crates.io/crates/mpeg2ts-reader) serve as
independent references only in tests and benchmarks. Run the default and
feature-enabled tests, extended mutation tests and the optional GStreamer
comparison separately.

```sh
cargo test --locked
cargo test --locked --all-features
MPEG2_FUZZ_CASES=250000 cargo test --release --locked --all-features --test robustness --test demux
cargo test --locked --features alloc --test gstreamer -- --ignored
```

The last command requires `gst-launch-1.0`, `mpeg2enc`, `mpegvideoparse`,
`mpegtsmux` and `tsdemux`. It generates its own clip and compares the
elementary video bytes and PTS values with GStreamer's demuxer.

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

Repeat with `--features alloc` to include the demuxer. The final application
must provide an allocator when using that feature. The bare-metal target
checks that the library builds without `std`. Cross-builds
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

`cargo bench --locked --features alloc --bench demux` measures program
discovery, continuity checks and PES delivery on 32,770 aligned TS packets
with one video stream. The initial local median was 18.7 ns per packet.
Peak process RSS was about 8 MiB including the synthetic input. The consumer
counts payload bytes. This benchmark excludes synchronization and decoding.

## Scope

The [development roadmap](ROADMAP.md) (in German) starts with a transport
demuxer for GStreamer. It covers MPEG-2 video parsing, decoding and encoding
(H.262), transport stream multiplexing and later MP4 interoperability.
The library currently extracts a selected program's PES payloads. Some
section-based stream types are passed through as raw TS payloads. Scrambled
payloads are reported and discarded. There is no media decoder or GStreamer
plugin yet.

## License

Choose either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE). Dependencies retain their own
licenses.
