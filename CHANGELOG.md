# Release notes

## 0.2.0 (unreleased)

The `mpeg2` crate now decodes MPEG-1/2 video in display order. The
transport API, the default heap-free build and the optional `alloc`
feature are unchanged. Neither configuration adds runtime dependencies.

### Migrating from 0.1.0

- `video::AccessUnit` has a new public field, `mpeg1: Option<Mpeg1>`.
  Supply `mpeg1: None` in MPEG-2 literals. Include the field or use `..`
  in destructuring patterns. The parser can now return MPEG-1 units,
  including D pictures (`coding_type == 4`). Use
  `Sequence::mpeg1_pixel_aspect_ratio()` for MPEG-1.
- With `alloc`, exhaustive matches on `video::DecodeError` need two more
  arms. `NeedSecondField` means that `decode()` retained the first field.
  Supply its partner without resetting. Alternatively, `push()` reports
  the wait as `Ok(None)`. `MissingReference` means prediction is incomplete.
  Continue in coded order so that gradual refresh can restore the picture.
  Match error variants directly. Some diagnostic strings changed.
- `IntraDecoder` accepts I/I field pairs and MPEG-1 D pictures. Use
  `Decoder` for coded order or `DisplayDecoder<T>` for presentation order,
  including P and B pictures. Drain delayed output at EOF. On seek,
  reset the parser and decoder and restart at a sequence header.

### Playback and limits

- The [decode example](examples/decode.rs) demonstrates incremental
  framing and raw I420 output. See the [playback example](README.md#decode-mpeg-video)
  for timestamp tags and transitions to immediate output.
- Decoding covers non-scalable 4:2:0 with even dimensions up to 720 × 576
  for MPEG-2 and 768 × 576 for MPEG-1. The parser accepts up to 16 MiB per
  coded picture. Reserved MPEG-2 aspect codes 5–15 require explicit opt-in.
  Prediction counts and macroblock bit lengths are optional diagnostics.
  Formal Main Profile @ Main Level conformance remains open.
- The [GStreamer plugin](README.md#gstreamer-plugin) ships separately as
  source. For rewindable inputs it can replay from byte zero for a
  flushing, forward, open-ended TIME seek at rate 1. Seek cost grows
  with the target time. There is no keyframe index.
- Tests run on Linux. Cross-builds check the library on bare-metal ARM,
  FreeBSD, Windows and macOS. Native playback on those operating systems
  remains unverified. Encoding and TS multiplexing remain future work.

## 0.1.0

Initial release with transport parsing and synchronization, optional
program demultiplexing, MPEG-2 video framing and intra decoding.
