//! Build the plugin first with `cargo build -p gst-plugin-mpeg2rs`.
//! This test exercises dynamic plugin discovery in an independent process.

use gst::prelude::*;
use std::{
    env, fs,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

const FRAMES: usize = 25;
const FRAME_BYTES: usize = 352 * 288 * 3 / 2;
const ELEMENT: &str = "rsmpeg2tsdemux";
const PARSER: &str = "rsmpeg2videoparse";
const DECODER: &str = "rsmpeg2videodec";

struct Fixture {
    dir: PathBuf,
    library: PathBuf,
    version: u8,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    fn new(label: &str) -> Self {
        use env::consts::{DLL_PREFIX, DLL_SUFFIX};
        let name = format!("{DLL_PREFIX}gstmpeg2rs{DLL_SUFFIX}");
        let library = env::current_exe()
            .unwrap()
            .ancestors()
            .map(|dir| dir.join(&name))
            .find(|path| path.is_file())
            .expect("build gst-plugin-mpeg2rs with the same Cargo profile first");
        let dir = env::temp_dir().join(format!("mpeg2-gst-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            library,
            version: 2,
        }
    }

    fn run(&self, tool: &str, args: &str) -> String {
        // Keep the child able to write bus messages while we watch for a
        // stalled pipeline. Each fixture runs its commands sequentially.
        let stdout = self.dir.join("stdout");
        let stderr = self.dir.join("stderr");
        let mut child = Command::new(tool)
            .current_dir(&self.dir)
            .env("LC_ALL", "C")
            .env("GST_PLUGIN_PATH_1_0", self.library.parent().unwrap())
            .env("GST_REGISTRY_1_0", self.dir.join("registry.bin"))
            .args(args.split_ascii_whitespace())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .expect("install GStreamer tools to run the reference test");
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("{tool} {args} timed out after 30 seconds");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(
            status.success(),
            "{tool} {args} failed: {}",
            String::from_utf8_lossy(&fs::read(stderr).unwrap())
        );
        fs::read_to_string(stdout).unwrap()
    }

    fn decode(&self, source: &str, parser: &str, label: &str, raw_caps: &str) -> Vec<u64> {
        let decoder = if self.version == 1 {
            "avdec_mpegvideo"
        } else {
            "avdec_mpeg2video"
        };
        self.decode_with(source, parser, decoder, label, raw_caps)
    }

    fn decode_with(
        &self,
        source: &str,
        parser: &str,
        decoder: &str,
        label: &str,
        raw_caps: &str,
    ) -> Vec<u64> {
        // A message per decoded frame associates its presentation timestamp
        // with the exact bytes on disk, even when the decoder reorders B-frames.
        let version = self.version;
        let messages = self.run(
            "gst-launch-1.0",
            &format!(
                "-m {source} ! {parser} ! video/mpeg,mpegversion={version},parsed=true !
                {decoder} ! {raw_caps} !
                multifilesink post-messages=true location={label}-%02d.yuv"
            ),
        );
        Self::timestamps(&messages, label)
    }

    fn timestamps(messages: &str, label: &str) -> Vec<u64> {
        let mut pts = Vec::new();
        for line in messages.lines().filter(|s| s.contains("GstMultiFileSink,")) {
            let index = pts.len();
            assert!(line.contains(&format!("filename=(string){label}-{index:02}.yuv,")));
            let (_, rest) = line.split_once("timestamp=(guint64)").unwrap();
            let timestamp = rest.split_once(',').unwrap().0.parse::<u64>().unwrap();
            pts.push(timestamp);
        }
        pts
    }

    fn compare_pixels(&self, reference: &str, actual: &str, sizes: &[usize]) {
        for (index, &size) in sizes.iter().enumerate() {
            let read = |label: &str| {
                let frame = fs::read(self.dir.join(format!("{label}-{index:02}.yuv"))).unwrap();
                assert_eq!(frame.len(), size, "{label} frame {index}");
                frame
            };
            assert!(
                read(reference) == read(actual),
                "different pixels in {actual} frame {index}"
            );
        }
    }

    fn compare_i420(
        &self,
        source: &str,
        reference: &str,
        sizes: &[usize],
        max_error: u8,
    ) -> Vec<u64> {
        let pts = self.decode_with(source, PARSER, DECODER, DECODER, "video/x-raw,format=I420");
        assert_eq!(pts.len(), sizes.len());
        for (index, &size) in sizes.iter().enumerate() {
            let read = |name| fs::read(self.dir.join(format!("{name}-{index:02}.yuv"))).unwrap();
            let expected = read(reference);
            let actual = read(DECODER);
            assert_eq!(expected.len(), size);
            assert_eq!(actual.len(), size);
            // These clips have tightly packed I420. Differences in integer
            // IDCT rounding can carry over into later predicted pictures.
            // Bound the peak and the mean for every plane of every frame.
            // These local regression limits do not establish conformance.
            let c = size / 6;
            for (plane, range) in [("Y", 0..4 * c), ("Cb", 4 * c..5 * c), ("Cr", 5 * c..size)] {
                let mut sum = 0usize;
                let mut peak = 0;
                for (&a, &b) in actual[range.clone()].iter().zip(&expected[range.clone()]) {
                    let error = a.abs_diff(b);
                    sum += usize::from(error);
                    peak = peak.max(error);
                }
                assert!(
                    peak <= max_error && sum * 10 <= range.len(),
                    "frame {index}, {plane}: peak {peak}, mean {}",
                    sum as f64 / range.len() as f64
                );
            }
        }
        pts
    }

    fn check_seeks(&self, reference: &[u64], parser: &str, decoder: &str) {
        let pipeline = gst::parse::launch(&format!(
            "filesrc name=source ! rsmpeg2tsdemux ! {parser} ! {decoder} !
             video/x-raw,format=I420 ! fakesink name=out",
        ))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let source = pipeline.by_name("source").unwrap();
        source.set_property("location", self.dir.join("clip.ts").to_str().unwrap());
        let sink = pipeline.by_name("out").unwrap();
        let wait = || {
            let (result, state, _) = pipeline.state(gst::ClockTime::from_seconds(5));
            result.unwrap();
            assert_eq!(state, gst::State::Paused);
        };
        pipeline.set_state(gst::State::Paused).unwrap();
        wait();
        let mut query = gst::query::Seeking::new(gst::Format::Time);
        assert!(pipeline.query(&mut query) && query.result().0);
        let mut samples = Vec::new();
        // Use distinct timestamps away from the initial B-picture reordering.
        for index in [16, 7] {
            let target = gst::ClockTime::from_nseconds(reference[index]);
            pipeline
                .seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, target)
                .unwrap();
            wait();
            let sample = sink.property::<gst::Sample>("last-sample");
            let buffer = sample.buffer().unwrap();
            samples.push((
                index,
                buffer.pts(),
                buffer.map_readable().unwrap().as_slice().to_vec(),
            ));
        }
        pipeline.set_state(gst::State::Null).unwrap();
        for (index, pts, pixels) in samples {
            let frame = fs::read(self.dir.join(format!("tsdemux-{index:02}.yuv"))).unwrap();
            assert_eq!(pts, Some(gst::ClockTime::from_nseconds(reference[index])));
            let tolerance = if decoder == DECODER { 3 } else { 0 };
            assert_eq!(pixels.len(), frame.len());
            assert!(
                pixels
                    .iter()
                    .zip(frame)
                    .all(|(&a, b)| a.abs_diff(b) <= tolerance),
                "incorrect preroll frame for {decoder} at index {index}"
            );
        }
    }
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, MPEG-2 plugins and libav"]
fn compares_decoded_frames_and_presentation_timestamps() {
    let fixture = Fixture::new("video");
    for name in [ELEMENT, PARSER, DECODER] {
        let details = fixture.run("gst-inspect-1.0", name);
        assert!(
            details.contains(fixture.library.to_str().unwrap()),
            "expected the locally built plugin at {:?}, got {details}",
            fixture.library
        );
    }
    fixture.run(
        "gst-launch-1.0",
        "-q videotestsrc num-buffers=25 pattern=ball !
        video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
        mpeg2enc format=3 b-per-refframe=2 ! mpegvideoparse !
        mpegtsmux ! filesink location=clip.ts",
    );
    let caps = "video/x-raw,format=I420,width=352,height=288,framerate=25/1";
    let reference = fixture.decode(
        "filesrc location=clip.ts ! tsdemux",
        "mpegvideoparse",
        "tsdemux",
        caps,
    );
    assert_eq!(reference.len(), FRAMES);
    assert!(!reference.contains(&u64::MAX), "missing reference PTS");
    // Replace one element at a time, keeping the decoder and clip fixed.
    let source = "filesrc location=clip.ts ! rsmpeg2tsdemux";
    let demuxed = fixture.decode(source, "mpegvideoparse", ELEMENT, caps);
    assert_eq!(demuxed, reference, "decoded PTS differ from tsdemux");
    fixture.compare_pixels("tsdemux", ELEMENT, &[FRAME_BYTES; FRAMES]);
    let parsed = fixture.decode(source, PARSER, PARSER, caps);
    assert_eq!(parsed, demuxed, "decoded PTS differ from mpegvideoparse");
    fixture.compare_pixels(ELEMENT, PARSER, &[FRAME_BYTES; FRAMES]);

    gst::init().unwrap();
    gstmpeg2rs::plugin_register_static().unwrap();
    for parser in ["mpegvideoparse", PARSER] {
        fixture.check_seeks(&reference, parser, "avdec_mpeg2video");
    }
    fixture.check_seeks(&reference, PARSER, DECODER);
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, avenc_mpeg2video, mpegvideoparse and libav"]
fn resolution_change_and_drain_without_sequence_end() {
    let fixture = Fixture::new("resolution");
    // Switch sizes without closing the first elementary stream.
    let mut stream = Vec::new();
    let mut sizes = Vec::new();
    for height in [128, 160] {
        fixture.run(
            "gst-launch-1.0",
            &format!(
                "-q videotestsrc num-buffers=8 pattern=ball !
                 video/x-raw,format=I420,width=192,height={height},framerate=25/1 !
                 avenc_mpeg2video max-bframes=0 gop-size=1 ! filesink location=part.m2v"
            ),
        );
        let bytes = fs::read(fixture.dir.join("part.m2v")).unwrap();
        stream.extend_from_slice(bytes.strip_suffix(&[0, 0, 1, 0xb7]).unwrap_or(&bytes));
        sizes.extend([192 * height * 3 / 2; 8]);
    }
    fs::write(fixture.dir.join("switch.m2v"), stream).unwrap();
    // Force push scheduling so the parser cannot override the small blocks.
    let source = "filesrc location=switch.m2v blocksize=7 ! tee pull-mode=never !
                  video/mpeg,mpegversion=2,systemstream=false";
    for parser in ["mpegvideoparse", PARSER] {
        assert_eq!(
            fixture
                .decode(source, parser, parser, "video/x-raw,format=I420")
                .len(),
            sizes.len()
        );
    }
    fixture.compare_pixels("mpegvideoparse", PARSER, &sizes);
    fixture.compare_i420(source, PARSER, &sizes, 1);
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, libav, mpegtsmux and mpegvideoparse"]
fn intra_decoder_matches_libav_pixels_and_timestamps() {
    let fixture = Fixture::new("intra");
    for (pattern, w, h, options) in [
        ("smpte", 720, 576, ""),
        ("snow", 352, 288, ""),
        (
            "ball",
            352,
            288,
            "intra-vlc=true alternate-scan=true non-linear-quant=true qmax=28 dc=2",
        ),
    ] {
        fixture.run(
            "gst-launch-1.0",
            &format!(
                "-q videotestsrc num-buffers=12 pattern={pattern} !
             video/x-raw,format=I420,width={w},height={h},framerate=25/1 !
             avenc_mpeg2video bitrate=8000000 max-bframes=0 gop-size=1 {options} !
             mpegvideoparse ! mpegtsmux ! filesink location=clip.ts"
            ),
        );
        let source = "filesrc location=clip.ts ! rsmpeg2tsdemux";
        let expected = fixture.decode(source, PARSER, "ref", "video/x-raw,format=I420");
        assert_eq!(expected.len(), 12);
        assert!(
            expected
                .windows(2)
                .all(|p| p[0].checked_add(40_000_000) == Some(p[1]))
        );
        let actual = fixture.compare_i420(source, "ref", &[w * h * 3 / 2; 12], 1);
        assert_eq!(actual, expected, "decoded PTS for {pattern}");
    }
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, libav, mpegtsmux and mpegvideoparse"]
fn predicted_pictures_match_libav_across_two_gops() {
    let fixture = Fixture::new("predicted");
    for (pattern, w, h, options) in [
        ("ball motion=sweep", 352, 288, ""),
        // Moving colour bars cross the visible edges of a padded picture.
        (
            "smpte horizontal-speed=3",
            344,
            284,
            "intra-vlc=true alternate-scan=true non-linear-quant=true qmax=28 dc=2",
        ),
    ] {
        fixture.run(
            "gst-launch-1.0",
            &format!(
                "-q videotestsrc num-buffers=50 pattern={pattern} !
                 video/x-raw,format=I420,width={w},height={h},framerate=25/1 !
                 avenc_mpeg2video bitrate=5000000 max-bframes=0 gop-size=25
                 sc-threshold=1000000000 {options} ! tee name=t
                 t. ! queue ! filesink location=clip.m2v
                 t. ! queue ! mpegvideoparse ! mpegtsmux ! filesink location=clip.ts"
            ),
        );
        // Check the generated coding types independently of our parser.
        let es = fs::read(fixture.dir.join("clip.m2v")).unwrap();
        let types: Vec<_> = es
            .windows(6)
            .filter(|s| s.starts_with(&[0, 0, 1, 0]))
            .map(|s| (s[5] >> 3) & 7)
            .collect();
        let mut expected_types = [2; 50];
        expected_types[0] = 1;
        expected_types[25] = 1;
        assert_eq!(types, expected_types);
        let source = "filesrc location=clip.ts ! rsmpeg2tsdemux";
        let expected = fixture.decode(source, PARSER, "ref", "video/x-raw,format=I420");
        assert_eq!(expected.len(), 50);
        assert!(
            expected
                .windows(2)
                .all(|p| p[0].checked_add(40_000_000) == Some(p[1]))
        );
        let actual = fixture.compare_i420(source, "ref", &[w * h * 3 / 2; 50], 3);
        assert_eq!(actual, expected, "decoded PTS for {pattern}");
    }
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, MPEG-2 plugins and libav"]
fn live_input_matches_the_same_transport_stream_decoded_from_disk() {
    let fixture = Fixture::new("live");
    // All branches receive the very same encoded bytes. The recording
    // lets the file-based reference run independently of encoder latency.
    let messages = fixture.run(
        "gst-launch-1.0",
        "-m videotestsrc is-live=true num-buffers=50 pattern=ball !
         video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
         mpeg2enc format=3 b-per-refframe=2 ! mpegvideoparse ! mpegtsmux ! tee name=t
         t. ! queue ! filesink location=live.ts
         t. ! queue ! rsmpeg2tsdemux ! tee name=v
         v. ! queue ! mpegvideoparse ! avdec_mpeg2video !
         video/x-raw,format=I420 ! filesink location=live.yuv
         v. ! queue ! rsmpeg2videoparse ! avdec_mpeg2video !
         video/x-raw,format=I420 ! filesink location=parsed.yuv
         v. ! queue ! rsmpeg2videoparse ! rsmpeg2videodec !
         video/x-raw,format=I420 !
         multifilesink sync=true post-messages=true location=live-%02d.yuv",
    );
    let live = Fixture::timestamps(&messages, "live");
    let reference = fixture.decode(
        "filesrc location=live.ts ! tsdemux",
        "mpegvideoparse",
        "reference",
        "video/x-raw,format=I420",
    );
    // Compare the actual timeline of this recording. Encoders can supply
    // nonuniform PTS around reordered B-pictures.
    assert_eq!(reference.len(), 50);
    assert!(!reference.contains(&u64::MAX));
    assert_eq!(live, reference, "live PTS differ from the reference");
    let sizes = [FRAME_BYTES; 50];
    let replay = fixture.compare_i420(
        "filesrc location=live.ts ! rsmpeg2tsdemux",
        "reference",
        &sizes,
        3,
    );
    assert_eq!(live, replay, "live PTS differ from replay");
    fixture.compare_pixels("live", DECODER, &sizes);

    // With libav fixed, isolate demuxer and parser differences exactly.
    let actual = fs::read(fixture.dir.join("live.yuv")).unwrap();
    assert_eq!(actual.len(), 50 * FRAME_BYTES);
    for (i, frame) in actual.as_chunks::<FRAME_BYTES>().0.iter().enumerate() {
        let expected = fs::read(fixture.dir.join(format!("reference-{i:02}.yuv"))).unwrap();
        assert!(frame.as_slice() == expected, "libav live frame {i}");
    }
    assert!(actual == fs::read(fixture.dir.join("parsed.yuv")).unwrap());
}

// Some encoders stamp buffers in coded order. Construct a TS with distinct
// DTS and PTS using the original picture headers, independent of our parser.
// H.262 §6.3.9 counts temporal_reference in display order within a GOP.
fn mux_in_display_time(fixture: &Fixture, closed: bool) {
    let version = fixture.version;
    let format = if version == 1 { 0 } else { 3 };
    fixture.run(
        "gst-launch-1.0",
        &format!(
            "-q videotestsrc num-buffers={FRAMES} pattern=ball motion=sweep !
             video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
             mpeg2enc format={format} b-per-refframe=2 closed-gop={closed}
             min-gop-size=12 max-gop-size=12 ! mpegvideoparse !
             multifilesink location=au-%02d.m2v"
        ),
    );
    let mut mux = gst_check::Harness::new_parse("identity ! mpegtsmux");
    mux.set_src_caps_str(&format!(
        "video/mpeg,mpegversion={version},parsed=true,systemstream=false,width=352,height=288,framerate=25/1",
    ));
    let mut base = 0;
    let mut display = Vec::new();
    let mut leading = false;
    for index in 0..FRAMES {
        let bytes = fs::read(fixture.dir.join(format!("au-{index:02}.m2v"))).unwrap();
        let header = bytes
            .windows(6)
            .find(|h| h.starts_with(&[0, 0, 1, 0]))
            .unwrap();
        let temporal = usize::from(u16::from_be_bytes([header[4], header[5]]) >> 6);
        if let Some(group) = bytes.windows(8).find(|h| h.starts_with(&[0, 0, 1, 0xb8])) {
            base = index;
            let independent = group[7] & 0x40 != 0;
            assert!(!closed || independent);
            leading |= !independent && temporal > 0;
        }
        let position = base + temporal;
        display.push(position);
        let mut buffer = gst::Buffer::from_mut_slice(bytes);
        let input = buffer.get_mut().unwrap();
        // Shift display by one frame so even the earliest B-frame
        // has a presentation timestamp at or after its decode time.
        input.set_dts(gst::ClockTime::from_mseconds(40 * index as u64));
        input.set_pts(gst::ClockTime::from_mseconds(40 * (position + 1) as u64));
        mux.push(buffer).unwrap();
    }
    assert!(display.windows(2).any(|p| p[0] > p[1]));
    assert_eq!(
        leading, !closed,
        "expected leading B-pictures only in open GOPs"
    );
    display.sort_unstable();
    assert_eq!(display, (0..FRAMES).collect::<Vec<_>>());
    assert!(mux.push_event(gst::event::Eos::new()));
    let mut ts = Vec::new();
    while let Some(buf) = mux.pull_until_eos().unwrap() {
        ts.extend_from_slice(buf.map_readable().unwrap().as_slice());
    }
    fs::write(fixture.dir.join("reordered.ts"), ts).unwrap();
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, mpeg2enc, mpegtsmux and libav"]
fn b_picture_pixels_and_timestamps_match_libav_for_open_and_closed_groups() {
    check_reordered(Fixture::new("reordered"));
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, mpeg2enc, mpegtsmux and libav"]
fn mpeg1_transport_matches_libav_for_open_and_closed_groups() {
    let mut fixture = Fixture::new("mpeg1-reordered");
    fixture.version = 1;
    check_reordered(fixture);
}

fn check_reordered(fixture: Fixture) {
    gst::init().unwrap();
    for closed in [false, true] {
        mux_in_display_time(&fixture, closed);
        let expected = fixture.decode(
            "filesrc location=reordered.ts ! tsdemux",
            "mpegvideoparse",
            "libav",
            "video/x-raw,format=I420",
        );
        assert_eq!(expected.len(), FRAMES);
        assert!(
            expected
                .windows(2)
                .all(|p| p[0].checked_add(40_000_000) == Some(p[1])),
            "{expected:?}"
        );
        let actual = fixture.compare_i420(
            "filesrc location=reordered.ts ! rsmpeg2tsdemux",
            "libav",
            &[FRAME_BYTES; FRAMES],
            3,
        );
        assert_eq!(
            actual, expected,
            "presentation order for closed_gop={closed}"
        );
    }
}
