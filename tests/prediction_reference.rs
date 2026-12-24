//! External reference for the Rust decoder alone. Both branches of the tee
//! receive the same compressed bytes. No local GStreamer plugin is needed.
#![cfg(feature = "alloc")]

use mpeg2::video::{DecodeError, Decoder, DisplayDecoder, Frame, Parser, Picture, Step};
use std::{env, fs, path::PathBuf, process::Command};

// Tightly packed GStreamer I420, but the last macroblock row and column
// of the Rust decoder include padding that must never appear in the output.
const WIDTH: usize = 184;
const HEIGHT: usize = 136;
const FRAMES: usize = 60;
const FRAME_BYTES: usize = WIDTH * HEIGHT * 3 / 2;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn generate(label: &str, source: &str, encoder: &str) -> (Vec<u8>, Vec<u8>) {
    let dir = env::temp_dir().join(format!("mpeg2-{label}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    let pipeline = format!(
        "-q videotestsrc num-buffers={FRAMES} {source} !
         video/x-raw,format=I420,width={WIDTH},height={HEIGHT},framerate=25/1 !
         {encoder} ! tee name=t
         t. ! queue ! filesink location=stream.m2v
         t. ! queue ! mpegvideoparse ! avdec_mpeg2video !
         video/x-raw,format=I420 ! filesink location=reference.yuv"
    );
    let output = Command::new("gst-launch-1.0")
        .current_dir(&fixture.0)
        .args(pipeline.split_ascii_whitespace())
        .output()
        .expect("install gst-launch-1.0 to run this test");
    assert!(
        output.status.success(),
        "{pipeline} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stream = fs::read(fixture.0.join("stream.m2v")).unwrap();
    let reference = fs::read(fixture.0.join("reference.yuv")).unwrap();
    assert_eq!(reference.len(), FRAMES * FRAME_BYTES);
    (stream, reference)
}

fn compare_planes(source: &str, index: usize, frame: Frame<'_>, expected: &[u8]) {
    let limit = if frame.picture.coding_type == 1 { 1 } else { 3 };
    let (y, chroma) = expected.split_at(WIDTH * HEIGHT);
    let (cb, cr) = chroma.split_at(WIDTH * HEIGHT / 4);
    for (name, plane, samples, w) in [
        ("Y", frame.y, y, WIDTH),
        ("Cb", frame.cb, cb, WIDTH / 2),
        ("Cr", frame.cr, cr, WIDTH / 2),
    ] {
        assert_eq!((plane.width(), plane.height()), (w, samples.len() / w));
        assert_eq!(plane.rows().count(), plane.height());
        let mut maximum = 0;
        let mut total = 0;
        for (&a, &b) in plane.rows().flatten().zip(samples) {
            let error = a.abs_diff(b);
            maximum = maximum.max(error);
            total += usize::from(error);
        }
        // These clips tolerate a little more IDCT rounding error after
        // prediction. Check every sample, including the edges. A separate
        // mean per plane and frame catches drift late in a GOP.
        let mean = total as f64 / samples.len() as f64;
        assert!(
            maximum <= limit && mean <= 0.10,
            "{source} frame {index}, {name}: max {maximum}, mean {mean}"
        );
    }
}

fn compare(source: &str, encoder: &str) {
    let (stream, reference) = generate("ip", source, encoder);
    let mut input = stream.as_slice();
    let mut parser = Parser::new();
    let mut decoder = Decoder::new();
    let (mut intra, mut chain, mut longest) = (0, 0, 0);
    for (index, expected) in reference.as_chunks::<FRAME_BYTES>().0.iter().enumerate() {
        let Step::Picture(unit) = parser.parse(input, true) else {
            panic!("{source} missing picture {index}");
        };
        let (coded, rest) = input.split_at(unit.size);
        input = rest;
        let frame = decoder
            .decode(coded)
            .unwrap_or_else(|e| panic!("{source} frame {index}: {e}"));
        match frame.picture.coding_type {
            1 => {
                intra += 1;
                chain = 0;
            }
            2 => {
                chain += 1;
                longest = longest.max(chain);
            }
            ty => panic!("unexpected coding type {ty}"),
        }
        compare_planes(source, index, frame, expected);
    }
    assert!(input.is_empty(), "more coded frames than reference frames");
    assert!(
        intra >= 3 && longest >= 15,
        "expected several long IP groups"
    );
}

#[test]
#[ignore = "requires gst-launch-1.0, mpeg2enc, mpegvideoparse and the GStreamer libav plugin"]
fn predicted_pictures_match_libav_across_gops_and_visible_edges() {
    compare(
        "pattern=ball motion=sweep foreground-color=0xffff5088 background-color=0xff0030ff",
        "mpeg2enc format=3 b-per-refframe=0 interlace-mode=0 min-gop-size=20 max-gop-size=20",
    );
    compare(
        "pattern=smpte75 horizontal-speed=-3",
        "avenc_mpeg2video bitrate=2000000 max-bframes=0 gop-size=20",
    );
}

struct Input<'a> {
    coded: &'a [u8],
    picture: Picture,
    display: usize,
}

fn compare_display_order(source: &str, encoder: &str, closed: bool) {
    let (stream, reference) = generate("ibp", source, encoder);
    let expected = reference.as_chunks::<FRAME_BYTES>().0;
    let mut input = stream.as_slice();
    let mut parser = Parser::new();
    let mut units = Vec::new();
    let mut groups = Vec::new();
    let mut b_count = 0;
    while !input.is_empty() {
        let Step::Picture(unit) = parser.parse(input, true) else {
            panic!("invalid generated stream at picture {}", units.len());
        };
        let (coded, rest) = input.split_at(unit.size);
        input = rest;
        if let Some(gop) = unit.gop {
            assert_eq!(unit.picture.coding_type, 1);
            assert!(coded.starts_with(&[0, 0, 1, 0xb3]));
            assert_eq!(gop.closed, groups.is_empty() || closed);
            assert!(!gop.broken_link);
            groups.push(units.len());
        }
        // In these short GOPs temporal_reference never wraps. The first
        // coded picture of an open group follows its leading Bs on screen.
        let display = groups.last().unwrap() + usize::from(unit.picture.temporal_reference);
        b_count += usize::from(unit.picture.coding_type == 3);
        units.push(Input {
            coded,
            picture: unit.picture,
            display,
        });
    }
    assert_eq!(units.len(), FRAMES);
    assert!(groups.len() >= 3 && b_count >= FRAMES / 2);
    let seek = groups[1];
    assert_eq!(units[seek].display > seek, !closed);

    // Check continuous playback, then random access at the second GOP.
    // The compressed picture number is the caller's opaque tag. Match it
    // to both its original picture header and its display-order pixels.
    let mut decoder = DisplayDecoder::new();
    for start in [0, seek] {
        decoder.reset();
        let mut next = start;
        let mut missing = 0;
        for (tag, unit) in units.iter().enumerate().skip(start) {
            match decoder.push(unit.coded, tag) {
                Ok(Some((id, frame))) => {
                    assert_eq!(units[id].display, next);
                    assert_eq!(units[id].picture, frame.picture);
                    compare_planes(source, next, frame, &expected[next]);
                    next += 1;
                }
                Ok(None) => assert_eq!(tag, start),
                Err(DecodeError::MissingReference) if unit.display < units[start].display => {
                    // Only leading B pictures needing the previous GOP can
                    // be lost on a seek. Backward-only Bs can still decode.
                    assert_eq!(unit.picture.coding_type, 3);
                    assert_eq!(unit.display, next);
                    next += 1;
                    missing += 1;
                }
                Err(error) => panic!("{source} coded picture {tag}: {error}"),
            }
        }
        assert_eq!(missing > 0, start == seek && !closed);
        assert_eq!(next, FRAMES - 1);
        let pending = *decoder.pending().expect("last I/P still queued");
        let (id, frame) = decoder.drain().expect("last reference picture");
        assert_eq!(id, pending);
        assert_eq!(units[id].display, next);
        assert_eq!(units[id].picture, frame.picture);
        compare_planes(source, next, frame, &expected[next]);
        assert!(decoder.pending().is_none());
        assert!(decoder.drain().is_none());
    }
}

#[test]
#[ignore = "requires gst-launch-1.0, mpeg2enc, mpegvideoparse and the GStreamer libav plugin"]
fn b_pictures_match_libav_in_display_order_across_open_and_closed_groups() {
    compare_display_order(
        "pattern=ball motion=sweep foreground-color=0xffff5088 background-color=0xff0030ff",
        "mpeg2enc format=3 b-per-refframe=2 interlace-mode=0 min-gop-size=15 max-gop-size=15
         sequence-header-every-gop=true closed-gop=false",
        false,
    );
    compare_display_order(
        "pattern=smpte75 horizontal-speed=-3",
        "avenc_mpeg2video bitrate=2000000 max-bframes=2 gop-size=15 sc-threshold=1000000000 flags=cgop",
        true,
    );
}
