//! External reference for the Rust decoder alone. Both branches of the tee
//! receive the same compressed bytes. No local GStreamer plugin is needed.
#![cfg(feature = "alloc")]

use mpeg2::video::{Decoder, Parser, Step};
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

fn compare(source: &str, encoder: &str) {
    let dir = env::temp_dir().join(format!("mpeg2-prediction-{}", std::process::id()));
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
        let limit = if chain == 0 { 1 } else { 3 };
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
