//! Differential tests of both H.262 picture structures against libav.
//! No fixture files or locally built GStreamer plugins are needed.
#![cfg(feature = "alloc")]

use mpeg2::video::{DisplayDecoder, Frame, Parser, Picture, Sequence, Step};
use std::io::Write;
use std::process::{Command, Stdio};

#[allow(dead_code)]
mod pictures;
use pictures::{FLAT, GROUP, INTRA, pack, sequence};

// Exercise the real output primitives without publishing an encoder API.
#[path = "../src/video/encoder.rs"]
mod encoder;
use encoder::{BitWriter, WriteError};

fn config() -> Sequence {
    Sequence {
        width: 48,
        height: 96,
        aspect_ratio_code: 1,
        frame_rate: (25, 1),
        profile_and_level: Some(0x48),
        chroma_format: 1,
        progressive_sequence: false,
        bit_rate_value: 10_000,
        vbv_buffer_size: 112,
        low_delay: false,
        display_size: None,
        color: None,
    }
}

fn header(index: u16, structure: u8, top: bool) -> Picture {
    let intra = index < 2;
    Picture {
        temporal_reference: index / 2,
        coding_type: if intra { 1 } else { 2 },
        vbv_delay: 0xffff,
        f_code: if intra {
            [[15; 2]; 2]
        } else {
            [[1; 2], [15; 2]]
        },
        intra_dc_precision: 0,
        picture_structure: structure,
        top_field_first: structure == 3 && top,
        frame_pred_frame_dct: false,
        concealment_motion_vectors: false,
        q_scale_type: false,
        intra_vlc_format: false,
        alternate_scan: false,
        repeat_first_field: false,
        chroma_420_type: false,
        progressive_frame: false,
    }
}

// Deliberately keep the test's macroblock choices and literal VLCs separate
// from the writer. An encoder will choose these from source samples.
fn codes(writer: &mut BitWriter<'_>, fields: &[&str]) {
    for word in fields.iter().flat_map(|f| f.split_ascii_whitespace()) {
        writer
            .write(word.len() as u8, u32::from_str_radix(word, 2).unwrap())
            .unwrap();
    }
}

#[test]
fn output_primitives_match_independent_bytes_and_preserve_bounds() {
    // All possible alignments, including a 32-bit field straddling five bytes.
    for offset in 0..8 {
        for bits in 0..=32 {
            let mut storage = [0xff; 10];
            let mut out = BitWriter::new(&mut storage);
            let value = if bits == 32 {
                0xab01_2345
            } else {
                0xab01_2345 & ((1u32 << bits) - 1)
            };
            out.write(offset, 0).unwrap();
            out.write(bits, value).unwrap();
            out.start_code(0xb7).unwrap();
            let text = format!("{:032b}", value);
            let mut expected = pack(&[&"0".repeat(offset.into()), &text[32 - usize::from(bits)..]]);
            expected.extend([0, 0, 1, 0xb7]);
            assert_eq!(out.finish(), expected);
        }
    }
    let mut buffer = [0xee; 5];
    let mut writer = BitWriter::new(&mut buffer);
    writer.write(3, 5).unwrap();
    assert_eq!(writer.write(0, 1), Err(WriteError::InvalidValue));
    assert_eq!(writer.write(3, 8), Err(WriteError::InvalidValue));
    assert_eq!(writer.write(33, 0), Err(WriteError::InvalidValue));
    assert_eq!(writer.slice(1, 8), Err(WriteError::Full));
    assert_eq!(writer.slice(0, 8), Err(WriteError::InvalidValue));
    writer.start_code(0xb7).unwrap();
    assert_eq!(writer.write(1, 1), Err(WriteError::Full));
    assert_eq!(writer.finish(), [0xa0, 0, 0, 1, 0xb7]);
}

#[test]
fn headers_match_golden_bytes_and_fail_before_writing() {
    let mut expected = sequence(48, 96);
    expected[17] = 0x82;
    expected.extend(INTRA);
    expected.extend([0, 0, 1, 0xb5, 0x8f, 0xff, 0xf1, 0, 0]);
    expected.extend([0, 0, 1, 1, 0x40]);
    let mut bytes = [0xff; 44];
    let mut out = BitWriter::new(&mut bytes);
    out.sequence(&config()).unwrap();
    out.picture(&header(0, 1, true)).unwrap();
    out.slice(1, 8).unwrap();
    assert_eq!(out.finish(), expected);
    for size in 0..39 {
        let mut bytes = [0x55; 39];
        let mut out = BitWriter::new(&mut bytes[..size]);
        if size < 22 {
            assert_eq!(out.sequence(&config()), Err(WriteError::Full));
            assert!(out.finish().is_empty());
        } else {
            out.sequence(&config()).unwrap();
            assert_eq!(out.picture(&header(0, 1, true)), Err(WriteError::Full));
            assert_eq!(out.finish(), &expected[..22]);
        }
        assert!(
            bytes[if size < 22 { 0 } else { 22 }..]
                .iter()
                .all(|&b| b == 0x55)
        );
    }
    let mut out = BitWriter::new(&mut bytes);
    assert_eq!(
        out.sequence(&Sequence {
            frame_rate: (0, 1),
            ..config()
        }),
        Err(WriteError::Unsupported)
    );
    assert_eq!(
        out.picture(&Picture {
            top_field_first: true,
            ..header(0, 1, true)
        }),
        Err(WriteError::InvalidValue)
    );
    for width in [0, 4096, 8192, 12288] {
        assert_eq!(
            out.sequence(&Sequence { width, ..config() }),
            Err(WriteError::InvalidValue)
        );
    }
    for (index, f_code) in [(0, [[1; 2], [15; 2]]), (2, [[1; 2]; 2])] {
        assert_eq!(
            out.picture(&Picture {
                f_code,
                ..header(index, 1, true)
            }),
            Err(WriteError::InvalidValue)
        );
    }
    assert!(out.finish().is_empty());
}

fn pipeline(description: &str, input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("gst-launch-1.0")
        .arg("-q")
        .args(description.split_ascii_whitespace())
        .args(["!", "fdsink", "fd=1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("install gst-launch-1.0 to run this test");
    // Read output while feeding the stream. Both exceed pipe capacity.
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{description} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        writer.join().unwrap().unwrap();
        output.stdout
    })
}

fn check_frame(frame: Frame<'_>, expected: &[u8], index: usize, top: bool, exact: bool) {
    assert_eq!(frame.picture.picture_structure, 3);
    assert_eq!(frame.picture.top_field_first, top);
    assert!(!frame.picture.progressive_frame);
    assert!(!frame.sequence.progressive_sequence);
    let rate = if frame.y.height() == 480 {
        (30_000, 1_001)
    } else {
        (25, 1)
    };
    assert_eq!(frame.sequence.frame_rate, rate);
    let mut remaining = expected;
    for (name, plane) in [("Y", frame.y), ("Cb", frame.cb), ("Cr", frame.cr)] {
        let (samples, rest) = remaining.split_at(plane.width() * plane.height());
        remaining = rest;
        let mut maximum = 0;
        let mut total = 0;
        for (&a, &b) in plane.rows().flatten().zip(samples) {
            let error = a.abs_diff(b);
            maximum = maximum.max(error);
            total += usize::from(error);
        }
        // DC-only fixtures and integer motion compensation are exact.
        // On real clips allow small IDCT rounding differences and drift.
        let limit = if exact {
            0
        } else if frame.picture.coding_type == 1 {
            1
        } else {
            3
        };
        let mean = total as f64 / samples.len() as f64;
        assert!(
            maximum <= limit && mean <= 0.10,
            "{} lines, top first {top}, frame {index}, {name}: max {maximum}, mean {mean}",
            frame.y.height()
        );
    }
    assert!(remaining.is_empty());
}

fn compare(
    stream: &[u8],
    top: bool,
    width: usize,
    height: usize,
    frames: usize,
    fields: usize,
    exact: bool,
) {
    let reference = pipeline(
        "fdsrc fd=0 ! mpegvideoparse ! avdec_mpeg2video max-threads=1 ! video/x-raw,format=I420",
        stream,
    );
    let size = width * height * 3 / 2;
    assert_eq!(reference.len(), frames * size);
    let mut expected = reference.chunks_exact(size).enumerate();
    let mut parser = Parser::new();
    let mut decoder = DisplayDecoder::new();
    let mut input = stream;
    let (mut group, mut pairs, mut coded, mut b_count, mut p_count) = (0, 0, 0, 0, 0);
    let mut check = |(display, first): (usize, bool), frame: Frame<'_>| {
        let (index, pixels) = expected.next().expect("too many decoded frames");
        assert!(first, "a second field displaced the first field's tag");
        assert_eq!(display, index);
        assert_eq!((frame.y.width(), frame.y.height()), (width, height));
        check_frame(frame, pixels, index, top, exact);
    };
    while !input.is_empty() {
        let Step::Picture(unit) = parser.parse(input, true) else {
            panic!("invalid reference stream at picture {coded}");
        };
        let (data, rest) = input.split_at(unit.size);
        input = rest;
        if unit.gop.is_some() {
            group = coded - pairs;
        }
        let picture = unit.picture;
        let first = picture.picture_structure == 3 || (picture.picture_structure == 1) == top;
        pairs += usize::from(!first);
        b_count += usize::from(picture.coding_type == 3);
        p_count += usize::from(picture.coding_type == 2);
        let tag = (group + usize::from(picture.temporal_reference), first);
        if let Some((tag, frame)) = decoder
            .push(data, tag)
            .unwrap_or_else(|e| panic!("{height} lines, top first {top}, picture {coded}: {e}"))
        {
            check(tag, frame);
        }
        coded += 1;
    }
    let (tag, frame) = decoder.drain().expect("final delayed reference");
    check(tag, frame);
    assert!(expected.next().is_none());
    assert_eq!(pairs * 2, fields);
    assert_eq!(coded, frames + pairs);
    assert!(p_count > 0);
    if fields == 0 {
        assert!(b_count >= frames / 2 && group > 0);
    }
}

#[test]
#[ignore = "requires gst-launch-1.0, interlace, mpegvideoparse and the GStreamer libav plugin"]
fn interlaced_ipb_frames_match_libav_in_both_field_orders() {
    // Two distinct source instants per coded frame. Moving colour bars
    // distinguish parity on all three planes, including 4:2:0 chroma.
    for (height, rate) in [(576, "50/1"), (480, "60000/1001")] {
        for top in [true, false] {
            let stream = pipeline(
                &format!(
                    "videotestsrc num-buffers=36 pattern=smpte75 horizontal-speed=5 !
                     video/x-raw,format=I420,width=720,height={height},framerate={rate} !
                     interlace field-pattern=1:1 top-field-first={top} !
                     video/x-raw,format=I420,width=720,height={height},interlace-mode=interleaved !
                     avenc_mpeg2video flags=ildct+ilme gop-size=9 bitrate=6000000 max-bframes=2"
                ),
                &[],
            );
            compare(&stream, top, 720, height, 18, 0, false);
        }
    }
}

fn begin_group(writer: &mut BitWriter<'_>, sequence: &Sequence) {
    writer.sequence(sequence).unwrap();
    writer.start_code(0xb8).unwrap();
    writer
        .write(32, u32::from_be_bytes(GROUP[4..].try_into().unwrap()))
        .unwrap();
}

#[test]
#[ignore = "requires gst-launch-1.0, mpegvideoparse and the GStreamer libav plugin"]
fn full_size_separate_fields_match_libav_in_both_orders() {
    for (height, frame_rate) in [(576, (25, 1)), (480, (30_000, 1_001))] {
        let seq = Sequence {
            width: 720,
            height,
            frame_rate,
            bit_rate_value: 25_000,
            ..config()
        };
        // Intra frame slices with implicit frame DCT have the same syntax
        // as intra field slices (§6.2.5). Encode two independent instants
        // at half height, then give them complementary field headers.
        let source = pipeline(
            &format!(
                "videotestsrc num-buffers=2 pattern=smpte horizontal-speed=7 !
                 video/x-raw,format=I420,width=720,height={},framerate={}/{} !
                 avenc_mpeg2video bitrate=10000000 gop-size=1 max-bframes=0",
                height / 2,
                frame_rate.0 * 2,
                frame_rate.1
            ),
            &[],
        );
        let mut parser = Parser::new();
        let mut rest = source.as_slice();
        let slices: [_; 2] = std::array::from_fn(|_| {
            let Step::Picture(unit) = parser.parse(rest, true) else {
                panic!("expected an intra picture");
            };
            assert_eq!(unit.picture.coding_type, 1);
            assert!(unit.picture.frame_pred_frame_dct);
            let (data, tail) = rest.split_at(unit.size);
            rest = tail;
            let first = data.windows(4).position(|w| w == [0, 0, 1, 1]).unwrap();
            &data.strip_suffix(&[0, 0, 1, 0xb7]).unwrap_or(data)[first + 4..]
        });
        assert!(rest.is_empty());
        for top in [true, false] {
            let mut storage = vec![0; source.len() + 4096];
            let mut writer = BitWriter::new(&mut storage);
            begin_group(&mut writer, &seq);
            let order = if top { [1, 2] } else { [2, 1] };
            for (i, structure) in order.into_iter().enumerate() {
                writer.picture(&header(i as u16, structure, top)).unwrap();
                writer.start_code(1).unwrap();
                for &byte in slices[i] {
                    writer.write(8, byte.into()).unwrap();
                }
            }
            // Follow I/I with P/P. Each upper half selects the top field,
            // each lower half the bottom, including the just-decoded field.
            for (i, structure) in order.into_iter().enumerate() {
                writer
                    .picture(&header(2 + i as u16, structure, top))
                    .unwrap();
                for row in 1..=height / 32 {
                    writer.slice(row as u8, 8).unwrap();
                    for _ in 0..seq.width / 16 {
                        codes(&mut writer, &["1 001 10 0 1 1 1 1 1"]);
                    }
                }
            }
            writer.start_code(0xb7).unwrap();
            compare(writer.finish(), top, 720, height.into(), 2, 4, false);
        }
    }
}

// H.262 §§6.2.3–6.2.5 and 7.6.7. I/I then P/P, followed by a P frame.
// Each field has a 3×3 grid, so the middle macroblock can use non-zero
// dual-prime vectors and still sample entirely inside the reference.
fn field_stream(top: bool) -> Vec<u8> {
    let mut storage = [0xff; 512];
    let mut writer = BitWriter::new(&mut storage);
    begin_group(&mut writer, &config());
    let order = if top { [1, 2] } else { [2, 1] };
    for (index, structure) in [order[0], order[1], order[0], order[1], 3]
        .into_iter()
        .enumerate()
    {
        let intra = index < 2;
        let frame = structure == 3;
        writer
            .picture(&header(index as u16, structure, top))
            .unwrap();
        let rows: u8 = if frame { 6 } else { 3 };
        for row in 1..=rows {
            writer.slice(row, 8).unwrap();
            if intra {
                // DC ramps of opposite signs in the two fields.
                let dc = if structure == 1 {
                    "00110 00110 00110 00110 101010 100010"
                } else {
                    "00010 00010 00010 00010 100110 101110"
                };
                codes(&mut writer, &["1 1", dc, "1 1", dc, "1 1", dc]);
            } else {
                // 16×8 selects top then bottom, including a reference to
                // the first field of the current pair. The last picture
                // instead copies complete frame macroblocks.
                let copy = if frame {
                    "1 001 10 1 1"
                } else {
                    "1 001 10 0 1 1 1 1 1"
                };
                if row == rows.div_ceil(2) {
                    // Motion (+3,−3), dmvector (−1,+1). End with intra to
                    // reset both vector predictors, with dct_type for frames.
                    let dual = "1 001 11 00010 11 00011 10";
                    let reset = if frame { "1 00011 0" } else { "1 00011" };
                    codes(&mut writer, &[copy, dual, reset, FLAT]);
                } else {
                    codes(&mut writer, &[copy, copy, copy]);
                }
            }
        }
    }
    writer.start_code(0xb7).unwrap();
    writer.finish().to_vec()
}

#[test]
#[ignore = "requires gst-launch-1.0, mpegvideoparse and the GStreamer libav plugin"]
fn separate_fields_and_dual_prime_match_libav_exactly() {
    for top in [true, false] {
        compare(&field_stream(top), top, 48, 96, 3, 4, true);
    }
}
