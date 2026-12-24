//! Build the plugin first with `cargo build -p gst-plugin-mpeg2rs`.
//! This test exercises dynamic plugin discovery in an independent process.

use gst::prelude::*;
use std::{env, fs, path::PathBuf, process::Command};

const FRAMES: usize = 25;
const FRAME_BYTES: usize = 352 * 288 * 3 / 2;
const ELEMENT: &str = "rsmpeg2tsdemux";

struct Fixture {
    dir: PathBuf,
    library: PathBuf,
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
        Self { dir, library }
    }

    fn run(&self, tool: &str, args: &str) -> String {
        let output = Command::new(tool)
            .current_dir(&self.dir)
            .env("LC_ALL", "C")
            .env("GST_PLUGIN_PATH_1_0", self.library.parent().unwrap())
            .env("GST_REGISTRY_1_0", self.dir.join("registry.bin"))
            .args(args.split_ascii_whitespace())
            .output()
            .expect("install GStreamer tools to run the reference test");
        assert!(
            output.status.success(),
            "{tool} {args} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn decode(&self, element: &str) -> Vec<u64> {
        // A message per decoded frame associates its presentation timestamp
        // with the exact bytes on disk, even when the decoder reorders B-frames.
        let messages = self.run(
            "gst-launch-1.0",
            &format!(
                "-m filesrc location=clip.ts ! {element} ! mpegvideoparse !
                avdec_mpeg2video ! video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
                multifilesink post-messages=true location={element}-%02d.yuv"
            ),
        );
        let mut pts = Vec::new();
        for line in messages.lines().filter(|s| s.contains("GstMultiFileSink,")) {
            let index = pts.len();
            assert!(line.contains(&format!("filename=(string){element}-{index:02}.yuv,")));
            let (_, rest) = line.split_once("timestamp=(guint64)").unwrap();
            let timestamp = rest.split_once(',').unwrap().0.parse::<u64>().unwrap();
            assert_ne!(
                timestamp,
                u64::MAX,
                "missing PTS on {element} frame {index}"
            );
            pts.push(timestamp);
        }
        assert_eq!(pts.len(), FRAMES, "unexpected frame count from {element}");
        pts
    }

    fn check_seeks(&self, reference: &[u64]) {
        gst::init().unwrap();
        gstmpeg2rs::plugin_register_static().unwrap();
        let pipeline = gst::parse::launch(
            "filesrc name=source ! rsmpeg2tsdemux ! mpegvideoparse ! avdec_mpeg2video !
             video/x-raw,format=I420 ! fakesink name=out",
        )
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
            assert!(pixels == frame, "incorrect preroll frame for index {index}");
        }
    }
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, MPEG-2 plugins and libav"]
fn compares_decoded_frames_and_presentation_timestamps() {
    let fixture = Fixture::new("video");
    let details = fixture.run("gst-inspect-1.0", ELEMENT);
    assert!(
        details.contains(fixture.library.to_str().unwrap()),
        "expected the locally built plugin at {:?}, got {details}",
        fixture.library
    );
    fixture.run(
        "gst-launch-1.0",
        "-q videotestsrc num-buffers=25 pattern=ball !
        video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
        mpeg2enc format=3 b-per-refframe=2 ! mpegvideoparse !
        mpegtsmux ! filesink location=clip.ts",
    );
    let reference = fixture.decode("tsdemux");
    let actual = fixture.decode(ELEMENT);
    assert_eq!(actual, reference, "decoded PTS differ from tsdemux");
    for index in 0..FRAMES {
        let read = |element: &str| {
            let path = fixture.dir.join(format!("{element}-{index:02}.yuv"));
            let bytes = fs::read(path).unwrap();
            assert_eq!(bytes.len(), FRAME_BYTES, "{element} frame {index}");
            bytes
        };
        assert!(
            read(ELEMENT) == read("tsdemux"),
            "different pixels in frame {index}"
        );
    }
    fixture.check_seeks(&reference);
}

#[test]
#[ignore = "requires the built plugin, GStreamer tools, MPEG-2 plugins and libav"]
fn live_input_matches_the_same_transport_stream_decoded_from_disk() {
    let fixture = Fixture::new("live");
    // Both branches receive the very same encoded bytes. The recording
    // lets the file-based reference run independently of encoder latency.
    fixture.run(
        "gst-launch-1.0",
        "-q videotestsrc is-live=true num-buffers=50 pattern=ball !
         video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
         mpeg2enc format=3 b-per-refframe=2 ! mpegvideoparse ! mpegtsmux ! tee name=t
         t. ! queue ! filesink location=live.ts
         t. ! queue ! rsmpeg2tsdemux ! mpegvideoparse ! avdec_mpeg2video !
         video/x-raw,format=I420 ! filesink location=live.yuv",
    );
    fixture.run(
        "gst-launch-1.0",
        "-q filesrc location=live.ts ! tsdemux ! mpegvideoparse ! avdec_mpeg2video !
         video/x-raw,format=I420 ! filesink location=reference.yuv",
    );
    let actual = fs::read(fixture.dir.join("live.yuv")).unwrap();
    assert_eq!(actual.len(), 50 * FRAME_BYTES);
    assert!(actual == fs::read(fixture.dir.join("reference.yuv")).unwrap());
}
