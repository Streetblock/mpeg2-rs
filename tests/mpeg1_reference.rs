//! Local MPEG-1 cross-checks. The encoder and libav receive only generated
//! material. The two branches of the tee see exactly the same coded bytes.
#![cfg(feature = "alloc")]

use mpeg2::video::{DisplayDecoder, Frame, Parser, Step};
use std::{env, fs, path::PathBuf, process::Command};

const FRAMES: usize = 60;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compare(label: &str, width: usize, height: usize, source: &str, encoder: &str, closed: bool) {
    let dir = env::temp_dir().join(format!("mpeg1-{label}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    // Both widths give tightly packed I420 even with GStreamer's row alignment.
    let pipeline = format!(
        "-q videotestsrc num-buffers={FRAMES} {source} !
         video/x-raw,format=I420,width={width},height={height},framerate=25/1 !
         {encoder} ! tee name=t
         t. ! queue ! filesink location=stream.m1v
         t. ! queue ! mpegvideoparse ! video/mpeg,mpegversion=1,systemstream=false ! tee name=p
         p. ! queue ! multifilesink location=picture-%d.au
         p. ! queue ! avdec_mpegvideo max-threads=1 ! video/x-raw,format=I420 ! fdsink fd=1"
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
    let frame_bytes = width * height * 3 / 2;
    assert_eq!(output.stdout.len(), FRAMES * frame_bytes);
    let mut reference = output.stdout.chunks_exact(frame_bytes).enumerate();
    let mut peak = 0;
    let mut worst_mean = 0.0_f64;
    let mut check = |display: usize, frame: Frame<'_>| {
        let (index, mut expected) = reference.next().expect("too many decoded frames");
        assert_eq!(display, index);
        for (name, plane, scale) in [("Y", frame.y, 1), ("Cb", frame.cb, 2), ("Cr", frame.cr, 2)] {
            assert_eq!(
                (plane.width(), plane.height()),
                (width / scale, height / scale)
            );
            assert_eq!(plane.rows().count(), plane.height());
            let (samples, tail) = expected.split_at(plane.width() * plane.height());
            expected = tail;
            let mut max = 0;
            let mut total = 0;
            for (&actual, &target) in plane.rows().flatten().zip(samples) {
                let delta = actual.abs_diff(target);
                max = max.max(delta);
                total += usize::from(delta);
            }
            // Local regression bounds for IDCT rounding and prediction drift.
            let mean = total as f64 / samples.len() as f64;
            let limit = if frame.picture.coding_type == 1 { 1 } else { 3 };
            assert!(
                max <= limit && mean <= 0.10,
                "{label} frame {index}, {name}: max {max}, mean {mean}"
            );
            peak = peak.max(max);
            worst_mean = worst_mean.max(mean);
        }
        assert!(expected.is_empty());
    };
    let stream = fs::read(fixture.0.join("stream.m1v")).unwrap();
    let mut input = stream.as_slice();
    let mut parser = Parser::new();
    let mut decoder = DisplayDecoder::new();
    let mut counts = [0; 3];
    let mut group_start = 0;
    let mut groups = 0;
    for coded in 0..FRAMES {
        let step = parser.parse(input, true);
        let Step::Picture(unit) = step else {
            panic!("{label} coded picture {coded}: {step:?}");
        };
        assert!(unit.mpeg1.is_some());
        assert_eq!(unit.sequence.profile_and_level, None);
        assert!(unit.sequence.progressive_sequence);
        assert_eq!(unit.sequence.frame_rate, (25, 1));
        if let Some(gop) = unit.gop {
            assert_eq!(gop.closed, groups == 0 || closed);
            groups += 1;
            group_start = coded;
        }
        assert!((1..=3).contains(&unit.picture.coding_type));
        counts[usize::from(unit.picture.coding_type - 1)] += 1;
        // For these short GOPs temporal_reference never wraps. In an open
        // group the leading B-pictures precede the new anchor on screen.
        let display = group_start + usize::from(unit.picture.temporal_reference);
        let (data, rest) = input.split_at(unit.size);
        input = rest;
        // Match every AU and its leading headers against the independent
        // parser, including the final sequence end when the encoder emits it.
        let parsed = fs::read(fixture.0.join(format!("picture-{coded}.au"))).unwrap();
        assert!(
            data == parsed,
            "{label} AU {coded} differs from mpegvideoparse"
        );
        if let Some((tag, frame)) = decoder
            .push(data, display)
            .unwrap_or_else(|e| panic!("{label} coded picture {coded}: {e:?}"))
        {
            check(tag, frame);
        }
    }
    assert!(input.is_empty());
    assert!(!fixture.0.join(format!("picture-{FRAMES}.au")).exists());
    let (tag, frame) = decoder.drain().expect("last reference picture");
    check(tag, frame);
    assert!(decoder.drain().is_none());
    assert!(reference.next().is_none());
    assert!(groups >= 3 && counts[0] >= 3 && counts[1] > 0 && counts[2] >= FRAMES / 2);
    eprintln!("{label}: {counts:?} I/P/B, max {peak}, worst plane MAE {worst_mean:.8}");
}

#[test]
#[ignore = "requires gst-launch-1.0, mpeg2enc, mpegvideoparse, multifilesink and the GStreamer libav plugin"]
fn open_groups_with_padded_edges_match_libav() {
    compare(
        "bars",
        184,
        136,
        "pattern=smpte75 horizontal-speed=-3",
        "mpeg2enc format=0 aspect=2 b-per-refframe=2 interlace-mode=0 min-gop-size=15
         max-gop-size=15 sequence-header-every-gop=true closed-gop=false",
        false,
    );
}

#[test]
#[ignore = "requires gst-launch-1.0, mpegvideoparse, multifilesink and the GStreamer libav plugin"]
fn closed_groups_with_multirow_slices_match_libav() {
    compare(
        "ball",
        352,
        288,
        "pattern=ball motion=sweep foreground-color=0xffff5088 background-color=0xff0030ff",
        "avenc_mpeg1video bitrate=1000000 max-bframes=2 gop-size=15 sc-threshold=1000000000 flags=cgop",
        true,
    );
}
