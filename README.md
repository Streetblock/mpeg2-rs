# mpeg2-rs

`mpeg2` is a `no_std` Rust library for MPEG-2 transport streams and MPEG-1/2 video. Read a
single frame with `Packet` or recover packet boundaries in a byte stream
with `Synchronizer`. Enable `alloc` to select a program and extract its
elementary streams with `Demuxer`, or to decode I/P/B and MPEG-1 D pictures with
`video::DisplayDecoder`. Framing an elementary video stream with
`video::Parser` requires no features. The workspace also provides a
[GStreamer plugin](#gstreamer-plugin). This project is independent of the MPEG group.

See the [migration notes for 0.2.0](CHANGELOG.md) if you use the video API
from 0.1.0. The plugin is built separately from a source checkout.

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

Use Rust 1.95 or newer for the core examples and tests. The locked plugin
dependencies require Rust 1.96 or newer. From a checkout, run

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

- For arbitrary input chunks, call `demux.feed(&mut sync, bytes, &mut handle)`
  with the same `Synchronizer`, then `demux.finish_stream(&mut sync, handle)`
  at EOF. `Skipped` reports lost framing. Continuity checks still apply per PID.
- For framed input, pass one `Packet` to `push` or an iterator of packets to
  `push_packets`, then call `finish` at EOF. Both deliver the same events.
  The block APIs borrow the latest packet in a continuous run of plain PES
  payloads and keep one copy when the run ends for exact duplicate detection.
- `PesStart` includes the raw
  header and extended PTS/DTS in 90 kHz ticks. `Pcr` uses 27 MHz ticks.
  Timestamps share the program clock epoch. Rollover correction assumes
  the nearest epoch, so gaps exceeding half a wrap need a fresh time anchor.
- `Data` borrows a payload fragment for the callback. Track fragments by PID
  until `PesEnd`. If a stream is interrupted, discard that PID's pending
  fragments on `PesAborted`. The example writes immediately and cannot undo
  earlier writes. Discard its output if extraction fails.
- Draining closes unbounded PES packets and reports truncated input.
  On seek, reset both objects without draining. The requested program is preserved.

For a single known PES PID, `ts::pes::PesAssembler` needs no heap. It buffers
at most 264 header bytes. A caller using it directly handles continuity,
scrambling and extraction of the TS payload.

## Parse MPEG-1 and MPEG-2 video

The [video parser](src/video.rs) selects MPEG-1 or non-scalable MPEG-2
syntax at each in-band sequence header. It reads sequence, group, picture and slice
headers and the sequence, display and picture coding extensions defined in
[H.262, sections 6.2 and 6.3](https://www.itu.int/rec/T-REC-H.262/en).
It retains user data and unknown MPEG-2 extensions in the byte stream.
The standalone [header functions](src/video/syntax.rs) use H.262 syntax.
On a complete access unit, `unit.mpeg1` carries the MPEG-1 constrained
parameters flag and both full-pel motion flags. For MPEG-1 use
`unit.sequence.mpeg1_pixel_aspect_ratio()`. The new `mpeg1` field affects
callers constructing `AccessUnit` literals or matching every field.

The caller owns the input. After `Step::NeedMore`, append more data to the
unconsumed prefix. After `Step::Skip` or `Step::Picture`, consume exactly the
reported size and repeat. Set `eof` for the last chunk and keep it set until
the input is empty. Call `reset` on seek. The parser needs no heap and
resumes scanning where it stopped. The default limit is 16 MiB per coded
picture plus four bytes of lookahead. `Parser::with_limit` clamps the
requested size to 1 byte through 16 MiB. Check for `Reject::TooLarge`
on a skip. The decoder uses its own default parser and reports a framing
failure as `DecodeError::InvalidPicture`. To enforce a smaller limit,
pass only accepted units to the decoder. Each field has its own limit.

One picture can span PES boundaries, and a single PES can carry several
pictures. Each output includes any leading sequence and group headers. A
field picture occupies one output. MPEG-2 requires the sequence and picture coding
extensions. Both formats require at least one slice with a valid header and payload bits. Corruption
inside macroblocks, including truncation mid-block, requires a decoder to
detect. Scalable sequences are rejected.

### Reserved MPEG-2 aspect ratios

The parser and decoders reject reserved MPEG-2 aspect codes by default.
For playback, enable the option on each stage that reads the headers.

```rust
use mpeg2::video::{Parser, DisplayDecoder};

let parser = Parser::new().allow_reserved_aspect_ratio();
let decoder = DisplayDecoder::<u64>::new().allow_reserved_aspect_ratio();
```

For codes 5–15 the original `Sequence::aspect_ratio_code` is preserved and
`Sequence::pixel_aspect_ratio()` returns `None`. This setting survives
`reset()` and is also available on `Decoder` and `IntraDecoder`. Code 0
remains forbidden. MPEG-1 keeps its own aspect table. The standalone
`video::sequence` function always checks for defined MPEG-2 values.
See the [profile checks](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/CONFORMANCE.md#lep-11-im-decodervergleich).

## Decode MPEG video

With `alloc`, the library decodes non-scalable 4:2:0 video
with even dimensions up to 720 × 576 for MPEG-2 and 768 × 576 for MPEG-1.
The MPEG-2 path handles frame and field pictures,
frame and field DCT, 16×8 and dual-prime prediction, bidirectional motion
compensation, half-sample interpolation and skipped macroblocks.
The MPEG-1 path also supports full-pel motion, slices spanning multiple
rows, MPEG-1 quantisation and escapes, and DC-only D-picture sequences.

The [decode example](examples/decode.rs) reads the elementary stream
extracted by [demux](#demultiplex-a-program) and writes visible Y, Cb and
Cr rows in display order. Raw I420 carries no dimensions or timestamps.
This example expects a fixed resolution and stops on damaged input or an
unpaired final field. Discard its output on failure.

```sh
cargo run --locked --release --features alloc --example decode < video.m2v > video.i420
```

| API | Output | Reusable picture buffers |
| --- | --- | --- |
| [`video::DisplayDecoder<T>`](src/video/decoder/display.rs) | Display order, with the caller's tag | Up to three |
| [`video::Decoder`](src/video/decoder.rs) | Complete frames in coded order | Up to three |
| `video::IntraDecoder` | I-frames, I/I pairs and MPEG-1 D pictures | One |

Start with a sequence header and an independent picture. Supply one coded
picture at a time, including its leading headers. The decoders also accept
both fields of one frame together. With separate fields, `push()` returns
`Ok(None)` on the first field. The second completes one interleaved I420
frame. The frame carries the first field's tag and coding type. Its
`picture_structure` is 3 and `top_field_first` reflects the actual order.
Use `DisplayDecoder::pending_field()` to inspect the first tag. A reset,
loss or final drain discards any unpaired field.

For coded-order decoding, `Decoder::decode` and `IntraDecoder::decode`
report a retained first field as `DecodeError::NeedSecondField`. Use
`push()` to handle that case without an error. For I/P pairs use
`Decoder` or `DisplayDecoder`. Only the first field of the current pair
can be used for prediction in the P-field of an I/P pair.

For playback, pass a timestamp or another tag with each picture. For
example, coded input `I0 P3 B1 B2` produces `I0 B1 B2 P3` after draining.
The tag follows its original picture. No timestamp sorting is required.

```rust
use mpeg2::video::{DecodeError, DisplayDecoder, Frame};

fn play<'a>(
    input: impl Iterator<Item = (&'a [u8], u64)>,
    mut show: impl FnMut(u64, Frame<'_>),
) -> Result<(), DecodeError> {
    let mut decoder = DisplayDecoder::new();
    for (coded, pts) in input {
        match decoder.push(coded, pts) {
            Ok(Some((pts, frame))) => show(pts, frame),
            Ok(None) | Err(DecodeError::MissingReference) => continue,
            Err(error) => return Err(error),
        }
        // At a sequence switch, both the old and new picture can be ready.
        if (decoder.pending_sequence().is_some_and(|s| s.low_delay)
            || decoder.pending_picture().is_some_and(|p| p.coding_type == 4))
            && let Some((pts, frame)) = decoder.drain()
        {
            show(pts, frame);
        }
    }
    if let Some((pts, frame)) = decoder.drain() {
        show(pts, frame);
    }
    Ok(())
}
```

`DisplayDecoder` delays one reference picture until the next I- or
P-picture arrives. B-pictures are ready immediately. Call `drain()` at EOF
even if the stream contains a sequence end code. A second drain returns
`None`. Low-delay sequences and MPEG-1 D pictures output immediately.
At a switch, the previous sequence's last picture may come out first.
Drain the new pending picture if `pending_sequence()` signals low delay
or `pending_picture()` reports type 4.

Two I/P buffers alternate. B-pictures use a third buffer on demand and
never overwrite references. Each buffer holds at most 622,080 sample
bytes for MPEG-2 or 663,552 for MPEG-1. Each plane has its own stride and visible dimensions. Use `rows()`
for visible rows and `data()` for macroblock-padded storage.
Failure to reserve picture storage or the optional prediction count grid
returns `DecodeError::Allocation`. Resetting retains reusable capacity.

After a seek or input change, call `reset()` and resume with a sequence
header. A broken link, a closed group or a missing earlier reference
prevents B-picture prediction from the previous group. For continuous
MPEG-1 playback the decoder tolerates repeated sequence and group headers
before a P-picture if the previous anchor still matches and the link is
intact. Such a picture is not a seek point. Leading B-pictures using
only backward prediction or intra coding can still decode. If a necessary
reference is missing, `DecodeError::MissingReference` lets the caller skip
the affected picture. Add arms for `MissingReference` and `NeedSecondField`
to exhaustive matches written for 0.1.0. On known loss, `discard_reference()` invalidates
prediction while retaining headers and completed output. Malformed
headers require a new sequence header. No partial picture is returned.
`IntraDecoder` processes matrix updates and returns `DecodeError::NotIntra`
for both P- and B-pictures.

### Gradual intra refresh

After random access at an MPEG-2 sequence header, a P-picture may replace
only part of the missing reference. `Decoder` and `DisplayDecoder` retain
the known samples and report `MissingReference` until the picture is fully
determined. Keep supplying pictures in coded order. Call `discard_reference()`
once for each new loss. Calling it after every incomplete picture would
erase the progress made by the preceding P-pictures.

The [dependency maps](src/video/decoder/refresh.rs) follow motion vectors,
including half-sample neighbours, skipped macroblocks and field prediction.
An incomplete P-picture cannot supply a B-picture. For a P-field pair the
first field can return `Ok(None)` and the second `MissingReference`.
The decoder requires all coded samples, including macroblock padding, to
be known before exposing a frame. There is no fixed recovery time.

During recovery two existing picture buffers each carry up to 64,800
extra bytes at 720 × 576. The buffers rotate and retain their capacity
for reuse. The maps are absent from returned planes.

### MPEG-2 prediction count diagnostics

Use `Decoder::new().check_prediction_counts()` or
`DisplayDecoder::new().check_prediction_counts()` to audit a stream against
[H.262 §7.6](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=92).
Read `prediction_counts()` after each input, even when output is delayed.
The report covers the supplied picture or field pair. Violations do not
interrupt playback. The [local checker](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/examples/mpml.rs)
enables these diagnostics and reports the first offending macroblock.

The counter follows the same macroblock position across reference pictures,
independently of motion. Intra resets it, a skip preserves it and an explicit
inter prediction adds one. Every MPEG-2 P-picture count must stay below 132.
After loss or a late start, the report gives a lower bound and identifies
positions where the verdict is still indeterminate. Counts saturate at 132.
The optional grid uses up to 4,860 bytes at 720 × 576. Normal playback
does not allocate it.

The same opt-in enables `macroblock_bits()` for MPEG-2 I, P and B pictures.
It counts explicitly coded macroblocks, their maximum bit length, the number
over 4,608 bits and the number beyond the two exceptions per horizontal row
allowed for 4:2:0 by [H.262 §8.2, Table 8-6](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=133).
Extra slices in a row share that allowance. Skipped positions have no
coded length. The report uses fixed storage and does not change pixel output.
The [local conformance report](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/CONFORMANCE.md) separates
decoder output and timing from these input checks and the VBV model.

## GStreamer plugin

The separate `gst-plugin-mpeg2rs` package builds the `mpeg2rs` plugin. Its
`rsmpeg2tsdemux` element uses the Rust synchronizer and demuxer.
`rsmpeg2videoparse` uses the Rust video parser and `rsmpeg2videodec`
outputs MPEG-1/2 pictures in display order. All three elements have rank
NONE, so applications can select them explicitly without changing playback in
other pipelines. The default workspace member is the standalone library.

From a source checkout on Linux, install pkg-config and the development
files for GStreamer 1.20 or newer, including GstBase, GstVideo and GLib.
On Ubuntu these include `libgstreamer1.0-dev`,
`libgstreamer-plugins-base1.0-dev` and `libglib2.0-dev`. Install
`gstreamer1.0-tools` for the commands below and
`gstreamer1.0-plugins-base` for the tests.
Use the [Rust bindings setup guide](https://docs.rs/gstreamer/0.25.4/gstreamer/#installation)
for other platforms. The following example decodes a recording with a
MPEG-2 video track using the three Rust elements.

```sh
cargo build --locked -p gst-plugin-mpeg2rs --release
export GST_PLUGIN_PATH_1_0="$PWD/target/release${GST_PLUGIN_PATH_1_0:+:$GST_PLUGIN_PATH_1_0}"
gst-inspect-1.0 rsmpeg2tsdemux
gst-inspect-1.0 rsmpeg2videoparse
gst-inspect-1.0 rsmpeg2videodec
gst-launch-1.0 filesrc location=recording.ts ! rsmpeg2tsdemux ! \
  rsmpeg2videoparse ! rsmpeg2videodec ! fakesink
```

The export above selects the build in this shell. To install the plugin
for your Linux user, copy the release library into GStreamer's plugin
directory. Verify the reported filename in a new shell.

```sh
install -Dm755 target/release/libgstmpeg2rs.so \
  "${XDG_DATA_HOME:-$HOME/.local/share}/gstreamer-1.0/plugins/libgstmpeg2rs.so"
gst-inspect-1.0 mpeg2rs
```

This example generates 50 frames including B-pictures and decodes
them to planar I420 with the Rust decoder. It uses `mpeg2enc` from
GStreamer's Bad Plug-ins.

```sh
gst-launch-1.0 -q videotestsrc num-buffers=50 pattern=ball motion=sweep ! \
  video/x-raw,format=I420,width=352,height=288,framerate=25/1 ! \
  mpeg2enc format=3 b-per-refframe=2 ! rsmpeg2videoparse ! \
  rsmpeg2videodec ! video/x-raw,format=I420 ! fakesink sync=false
```

The decoder uses [GstVideoDecoder](https://gstreamer.freedesktop.org/documentation/video/gstvideodecoder.html)
and accepts `parsed=true`. It associates each output with the original input
frame and presentation timestamp. It reports one frame of latency, or zero
for low-delay and D-only sequences. A sequence end code releases the final
picture immediately. Otherwise EOS drains it. A flush discards pending
output. After a discontinuity supply a fresh sequence header.
Gaps and corrupted input invalidate prediction, including any partial
refresh. A complete P-picture can resume output with its own timestamp.

For I420 output the decoder uses the sequence colour description, then
the input caps. If neither provides a usable YUV matrix, it signals
GStreamer's SD default (BT.601) explicitly. This preserves the different
MPEG-1 and MPEG-2 chroma positions on GStreamer 1.24.

To play MPEG-2 with a reserved aspect code, set both properties before
starting playback. Each defaults to `false` and can be set in NULL or READY.

```sh
gst-launch-1.0 filesrc location=recording.m2v ! \
  rsmpeg2videoparse allow-reserved-aspect-ratio=true ! \
  rsmpeg2videodec allow-reserved-aspect-ratio=true ! fakesink
```

The parser leaves the pixel aspect ratio out of the compressed caps when
it is unknown. The decoder uses square pixels for raw output in that case,
even if an upstream parser supplied a ratio from the MPEG-1 table.
The decoder adapter also accepts zero padding immediately after a complete
sequence end code. Other trailing data in that buffer remains an error.

`rsmpeg2videodec` handles separate fields from `rsmpeg2videoparse` and
field pairs bundled by `mpegvideoparse`. The output is one full I420
frame with the first field's PTS. Interlacing, field order and repetition
are signalled through buffer flags and duration. No deinterlacing is
performed. When using another decoder, check whether it expects fields
to be bundled and how it treats their timestamps.

The decoder interpolates missing PTS in display order. It counts repeated
fields and frames and carries fractional nanoseconds between pictures at
the same rate. An explicit PTS starts a new timing interval. For untimed
input, the first displayed picture can start at the beginning of a forward
time segment. Supply timestamps for real gaps in the presentation timeline.

The parser uses [GstBaseParse](https://gstreamer.freedesktop.org/documentation/base/gstbaseparse.html)
for buffering and draining. It outputs `video/mpeg` with `mpegversion=1`
or `mpegversion=2`, `systemstream=false` and `parsed=true`. Each buffer holds
one coded picture.
It updates caps on sequence changes, including dimensions, frame rate,
pixel aspect ratio, interlace mode and recognised profile, level and
colour information. Picture flags and duration distinguish fields and
repeats. Input timestamps are associated with the picture start. Supply
PTS for presentation timing when decoding reordered pictures.

The following settings and limits apply to the demuxer.

- Set `program-number=2` to follow program 2. The default `-1` follows the
  first PAT entry. A new selection takes effect on the next input buffer
  and waits for a valid PMT. Handle `pad-added` and `pad-removed` for changes.
  Link each branch through its own `queue` when consuming multiple tracks.
- Dynamic pads use the PID in hexadecimal, e.g. `video_0041` and `audio_0042`.
  Supported PMT types are MPEG-1/2/4 video, H.264, H.265, MPEG layer audio
  and AAC in ADTS or LOAS. Private stream types are skipped. The adapter
  assembles one buffer per complete PES. A PES need not contain a whole frame.
  Pending payload is limited to 4 MiB per PES and 16 MiB across tracks.
  On overflow the affected PES is discarded and the next buffer is marked
  discontinuous.
- PTS and DTS use the same timeline relative to the first PCR. If timestamps
  arrive before a PCR, the first DTS or PTS anchors the timeline. For multiple
  tracks the fallback reserves one second for earlier timestamps. Negative
  times clamp to zero. A multi-track segment starts at zero to avoid clipping
  earlier audio, so initial running time can differ from `tsdemux`.
- Live push input and sequential files are supported. On byte-rewindable
  sources, a flushing, open-ended TIME seek at rate 1 replays from byte zero
  and uses a TIME segment for decoder preroll and clipping. Seeking is linear
  in the distance from the beginning. There is no keyframe index.

Run the GstHarness tests and the optional external pipeline comparisons
from the checkout. The latter require the tools, `videotestsrc`, `mpeg2enc`,
`avenc_mpeg2video`, `mpegvideoparse`, `mpegtsmux`, `tsdemux`, `avdec_mpeg2video`
and `multifilesink`.
Build and test with the same Cargo profile.

```sh
cargo build --locked -p gst-plugin-mpeg2rs
cargo test --locked --workspace --all-features
cargo test --locked -p gst-plugin-mpeg2rs --test reference --test decoder -- --ignored
cargo deny --workspace --locked check licenses
```

The standard plugin tests use `appsrc`, `queue` and `fakesink` to check
backpressure on both tracks and 33-bit timestamp wrap. Other tests inject
transport loss or damaged slices and verify recovery through the full Rust
playback path. The [extended playback tests](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/README.md#sd-wiedergabe-unter-last)
cover a live source, sustained SD playback and comparisons with GStreamer
and libav. By default the audio PID carries numbered markers. The optional
[A/V test](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/README.md#zeitversatz-mit-decodierter-audiospur)
checks a local MP2 clip before and after decoding and measures paired
audio and video handoffs against the system clock. No audio files are bundled.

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
cargo test --locked --release --all-features --lib video::decoder::transform -- --include-ignored --nocapture
MPEG2_FUZZ_CASES=250000 cargo test --release --locked --all-features --test robustness --test demux --test video --test intra --test prediction --test bidirectional --test interlaced --test mpeg1 --test refresh
cargo test --locked --features alloc --test gstreamer --test prediction_reference --test interlaced_reference --test mpeg1_reference --test refresh -- --ignored
```

The [IDCT accuracy checks](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/CONFORMANCE.md#genauigkeit-der-idct)
generate their inputs locally. The regular tests cover 80,000 random blocks.
The release command also runs the longer eight-million-block comparison.

The last command requires `gst-launch-1.0`, `videotestsrc`, `interlace`, `mpeg2enc`,
`mpegvideoparse`, `multifilesink`, `mpegtsmux`, `tsdemux` and the GStreamer libav plugin.
It compares elementary video bytes and PTS with GStreamer's demuxer and
checks every visible Y, Cb and Cr plane against libav on generated I/P and
I/P/B sequences, including random access to open and closed groups.
The [interlaced tests](tests/interlaced_reference.rs) cover both field
orders at 576i/25 and 480i/29.97, including separately coded fields.

The [offline VBV check](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/CONFORMANCE.md#videopuffer-und-eingangsrate)
reports MPEG-2 video buffer occupancy and input rate separately from
pixel accuracy. Its synthetic tests run without external test streams.

```sh
cargo test --locked --release --manifest-path benchmarks/Cargo.toml --example mpml
```

For future stream processing, let callers limit buffering.
Use `alloc` for components that benefit from owned storage, such as reference
pictures. Check dimensions and sizes before allocating and reuse buffers.
A video decoder should accept an elementary stream independently of the
transport or container that carried it. Keep file access, threads and
GStreamer in adapters that can use `std`. Introduce a shared abstraction
only when concrete integrations need it.

## CI and release checks

The [GitHub workflow](https://github.com/Streetblock/mpeg2-rs/blob/main/.github/workflows/ci.yml)
tests the core separately before the workspace enables `alloc`. Ubuntu
24.04 and 26.04 both compare generated streams with libav, including
open and closed GOPs with B-pictures. The additional 50-picture I/P test
runs on 26.04. On 24.04 the external `avenc_mpeg2video` encoder drops
frames due to duplicate timestamps while generating that input.
Keep local conformance files, real-time tests and long playback
measurements out of public CI.

From a clean checkout, review the [changes](CHANGELOG.md), check licenses
and inspect the standalone `mpeg2` archive before a release.

```sh
cargo deny --workspace --locked check licenses
cargo package --locked -p mpeg2 --list
cargo package --locked -p mpeg2 --all-features
cargo publish --locked -p mpeg2 --dry-run
```

These commands stop before uploading. Publication requires a separate
release decision. The archive excludes the GStreamer workspace member
and the comparison workspace. Follow the [plugin instructions](#gstreamer-plugin)
to build or install the shared library.

## Portability

Run the test suite on Linux. Check the library separately on each target
with the corresponding Rust target component installed.

```sh
cargo build --locked --lib --no-default-features --target thumbv7em-none-eabi
cargo build --locked --lib --no-default-features --target x86_64-unknown-freebsd
cargo build --locked --lib --no-default-features --target x86_64-pc-windows-msvc
cargo build --locked --lib --no-default-features --target aarch64-apple-darwin
```

Repeat with `--features alloc` to include the demuxer and decoders. The final application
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
discovery, continuity checks and PES delivery on 32,770 synthetic TS packets
with one video stream. It rotates between single packets, blocks of 87
packets and 16 KiB byte chunks. Only the last path includes synchronization.
The consumer counts payload bytes. No video decoding is included.

`cargo bench --locked --bench video` reports median picture framing throughput
over 15 rounds and the size of the parser state. Set `MPEG2_VIDEO_SAMPLE` to
a clean MPEG-2 elementary stream to replace the synthetic input. The benchmark
checks the picture count and total bytes, excluding I/O and decoding.

The separate `benchmarks` workspace in the source checkout compares complete
PES delivery, checks bytes and timestamps, and measures plugin throughput
and peak RSS. See the [measurements](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/README.md) for comparisons
against M3, `mpeg2ts-reader`, `tsdemux` and `mpegvideoparse`.

The first plugin baseline used a 60-second MPEG-2 video TS (46,455,552 bytes,
352 × 288, 25 fps, 6 Mbit/s target, synthetic snow). On the same Linux CPU
with GStreamer 1.28.2, a release build processed about 946 MiB/s with
11.5 MiB peak process RSS. The installed `tsdemux` reached 1,073 MiB/s and
11.7 MiB on the same input. Both emitted the same 45,066,722 bytes. These
are local medians of nine warm-cache runs pinned to one CPU with
`filesrc blocksize=16384` and `fakesink sync=false`, including process
startup and excluding decoding. The adapter copies fragments into a PES
buffer and transfers ownership of that storage to GStreamer.

## Scope

The [development roadmap](ROADMAP.md) (in German) starts with a transport
demuxer for GStreamer. It covers MPEG-2 video parsing, decoding and encoding
(H.262), transport stream multiplexing and later MP4 interoperability.
The library currently extracts a selected program's PES payloads. Some
section-based stream types are passed through as raw TS payloads. Scrambled
payloads are reported and discarded. The Rust video parser frames coded
pictures. The decoder reconstructs progressive and interlaced MPEG-2
video, MPEG-1 I/P/B pictures and D-only streams. The
[Main Profile @ Main Level checks](https://github.com/Streetblock/mpeg2-rs/blob/main/benchmarks/CONFORMANCE.md) remain open.
The [internal bit writer](src/video/encoder.rs) emits headers and test
streams into caller-provided storage. There is no public video encoder yet.

## License

Choose either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE). GStreamer metadata advertises
the MIT option as `MIT/X11`. The plugin links to the system GStreamer,
GstBase, GstVideo and GLib libraries. Those libraries, their plugins and the bindings
retain their own licenses. The plugin uses the MIT OR Apache-2.0
`gstreamer-base` and `gstreamer-video` bindings for parser buffering,
output buffer pools, pixel layouts and negotiation. The library itself
has no GStreamer dependency. `gstreamer-check` is used only in tests.
