//! Optional external reference. Requires gst-launch-1.0 with mpeg2enc,
//! mpegvideoparse, mpegtsmux and tsdemux. Generates all input locally.

#![cfg(feature = "alloc")]

use mpeg2::ts::{
    SyncEvent, Synchronizer,
    demux::{Demuxer, Event},
};
use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in ["sample.ts", "reference.m2v"] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

impl Fixture {
    fn run(&self, args: &str) -> String {
        let output = Command::new("gst-launch-1.0")
            .current_dir(&self.0)
            .env("LC_ALL", "C")
            .args(args.split_ascii_whitespace())
            .output()
            .expect("install gst-launch-1.0 to run this test");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

#[test]
#[ignore = "requires GStreamer tools and MPEG-2 plugins"]
fn compares_elementary_video_and_presentation_timestamps() {
    let dir = std::env::temp_dir().join(format!("mpeg2-gst-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let fixture = Fixture(dir);
    fixture.run(
        "-q videotestsrc num-buffers=60 pattern=ball !
        video/x-raw,format=I420,width=352,height=288,framerate=25/1 !
        mpeg2enc format=3 b-per-refframe=2 ! mpegvideoparse !
        mpegtsmux ! filesink location=sample.ts",
    );
    let stats = fixture.run(
        "-m filesrc location=sample.ts !
        tsdemux emit-stats=true ! filesink location=reference.m2v",
    );
    let pts: Vec<i64> = stats
        .lines()
        .filter_map(|line| {
            let (_, number) = line.split_once("pts=(guint64)")?;
            Some(number.trim_end_matches(';').parse().unwrap())
        })
        .collect();
    assert_eq!(pts.len(), 60);
    let reference = fs::read(fixture.0.join("reference.m2v")).unwrap();
    let input = fs::read(fixture.0.join("sample.ts")).unwrap();
    assert!(!reference.is_empty());
    let mut demux = Demuxer::new();
    let mut sync = Synchronizer::new();
    let mut actual = Vec::new();
    let mut times = Vec::new();
    let mut emit = |event: Event<'_>| match event {
        Event::Data { bytes, .. } => actual.extend_from_slice(bytes),
        Event::PesStart { pts: Some(pts), .. } => times.push(pts),
        Event::Issue { .. } | Event::PesAborted { .. } => panic!("{event:?}"),
        _ => {}
    };
    let mut packet = |event: SyncEvent<'_>| match event {
        SyncEvent::Packet { packet, .. } => demux.push(packet, &mut emit),
        SyncEvent::Skipped { .. } => panic!("{event:?}"),
    };
    for chunk in input.chunks(257) {
        sync.feed(chunk, &mut packet);
    }
    sync.finish(packet);
    demux.finish(emit);
    assert_eq!(times, pts);
    assert_eq!(actual.len(), reference.len());
    assert!(
        actual == reference,
        "elementary stream differs from tsdemux"
    );
}
