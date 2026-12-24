//! End-to-end TS playback with bounded queues and constant-space checks.
//! See benchmarks/README.md for the opt-in multi-hour run.
use gst::{Buffer, ClockTime, MessageType, prelude::*};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../tests/pictures/mod.rs"]
mod pictures;
#[path = "endurance/source.rs"]
mod source;
#[path = "support/transport.rs"]
mod transport;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Track {
    Video,
    Audio,
}

#[derive(Default)]
struct Report {
    count: u64,
    first_error: Option<String>,
    stalled: bool,
    max_handoff_error_ns: u64,
    rss: Option<(u64, u64, u64)>,
}

impl Report {
    fn observe(&mut self, track: Track, buf: &Buffer) {
        let n = self.count;
        self.count += 1;
        let (start, step) = match track {
            Track::Video => (120, 40),
            Track::Audio => (132, 24),
        };
        let expected = ClockTime::from_mseconds(start + n * step);
        if buf.pts() != Some(expected) {
            self.first_error.get_or_insert_with(|| {
                format!("{track:?} {n}: expected {expected}, got {:?}", buf.pts())
            });
        }
        let valid = buf.map_readable().is_ok_and(|bytes| match track {
            Track::Video => {
                let y = [129, 131, 132][(n % 3) as usize];
                buf.duration() == Some(ClockTime::from_mseconds(40))
                    && bytes.len() == 720 * 576 * 3 / 2
                    && bytes[0] == y
                    && bytes[560 * 720] == y
                    && bytes[720 * 576 - 1] == 129
                    && bytes[720 * 576] == 130
                    && bytes[bytes.len() - 1] == 125
            }
            Track::Audio => bytes.as_slice() == n.to_be_bytes(),
        });
        if !valid {
            self.first_error
                .get_or_insert_with(|| format!("{track:?} {n}: invalid payload or duration"));
        }
        // Exclude the first 30 s of media. Sample every 30 s thereafter,
        // keeping only the baseline, latest and maximum resident sizes.
        if track == Track::Video
            && self.count.is_multiple_of(750)
            && let Some(kib) = resident_kib()
        {
            let stats = self.rss.get_or_insert((kib, kib, kib));
            stats.1 = kib;
            stats.2 = stats.2.max(kib);
        }
    }
}

fn resident_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmRSS:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

fn observe(pipeline: &gst::Pipeline, track: Track, stall: bool, sync: bool) -> Arc<Mutex<Report>> {
    let name = match track {
        Track::Video => "video",
        Track::Audio => "audio",
    };
    let sink = pipeline.by_name(name).unwrap();
    let queue = pipeline
        .by_name(&format!("{name}_queue"))
        .unwrap()
        .downgrade();
    let report = Arc::new(Mutex::new(Report::default()));
    let output = report.clone();
    sink.connect("handoff", false, move |values| {
        let buf = values[1].get::<Buffer>().ok()?;
        let mut r = output.lock().ok()?;
        if sync {
            let time = values[0]
                .get::<gst::Element>()
                .ok()?
                .current_running_time()?;
            let delta = time.nseconds().abs_diff(buf.pts()?.nseconds());
            r.max_handoff_error_ns = r.max_handoff_error_ns.max(delta);
        }
        r.observe(track, &buf);
        if stall && r.count == 1 {
            // Hold the consumer until its bounded queue fills. The other
            // branch continues to drain. Never wait indefinitely in a sink.
            let queue = queue.upgrade()?;
            let limit = queue.property::<u32>("max-size-buffers");
            let until = Instant::now() + Duration::from_secs(3);
            while Instant::now() < until {
                if queue.property::<u32>("current-level-buffers") == limit {
                    r.stalled = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        None
    });
    report
}

fn play(cycles: u64, stall: Option<Track>, sync: bool) {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        gst::init().unwrap();
        gstmpeg2rs::plugin_register_static().unwrap();
    });
    let description = format!(
        "appsrc name=input format=bytes max-buffers=2 !
         video/mpegts,systemstream=true,packetsize=188 ! rsmpeg2tsdemux name=d
         d.video_0041 ! queue name=video_queue max-size-buffers=6 !
           rsmpeg2videoparse ! rsmpeg2videodec !
           fakesink name=video sync={sync} async=false signal-handoffs=true enable-last-sample=false
         d.audio_0042 ! queue name=audio_queue max-size-buffers=10 !
           fakesink name=audio sync={sync} async=false signal-handoffs=true enable-last-sample=false"
    );
    let pipeline = gst::parse::launch(&description)
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
    let video = observe(&pipeline, Track::Video, stall == Some(Track::Video), sync);
    let audio = observe(&pipeline, Track::Audio, stall == Some(Track::Audio), sync);
    let input = pipeline.by_name("input").unwrap();
    let mut stream = source::Stream::new();
    let source = Mutex::new((0..cycles).map(move |_| stream.next()));
    input.connect("need-data", false, move |values| {
        let src = values[0].get::<gst::Element>().ok()?;
        let next = source.lock().ok()?.next();
        let flow = if let Some(buf) = next {
            src.emit_by_name::<gst::FlowReturn>("push-buffer", &[&buf])
        } else {
            src.emit_by_name::<gst::FlowReturn>("end-of-stream", &[])
        };
        if let Err(error) = flow.into_result() {
            gst::element_error!(src, gst::StreamError::Failed, ("Input failed: {error}"));
        }
        None
    });

    let bus = pipeline.bus().unwrap();
    let start = Instant::now();
    pipeline.set_state(gst::State::Playing).unwrap();
    let mut progress = (0, 0);
    let result = loop {
        if let Some(msg) = bus.timed_pop_filtered(
            ClockTime::from_seconds(10),
            &[MessageType::Eos, MessageType::Error],
        ) {
            if let gst::MessageView::Error(err) = msg.view() {
                break Err(format!("{} {:?}", err.error(), err.debug()));
            }
            break Ok(());
        }
        let pos = (video.lock().unwrap().count, audio.lock().unwrap().count);
        if pos == progress {
            break Err(format!("stalled at {pos:?}"));
        }
        progress = pos;
    };
    pipeline.set_state(gst::State::Null).unwrap();
    result.unwrap();
    if sync {
        assert!(
            start.elapsed() >= Duration::from_millis(cycles * 120),
            "synchronized sinks finished before the media timeline"
        );
    }
    let v = video.lock().unwrap();
    let a = audio.lock().unwrap();
    println!(
        "media_ms={} elapsed_ms={} sync={sync} frames={} markers={} rss_kib_start_last_peak={:?}",
        cycles * 120,
        start.elapsed().as_millis(),
        v.count,
        a.count,
        v.rss
    );
    for (track, r, count) in [
        (Track::Video, &v, cycles * 3),
        (Track::Audio, &a, cycles * 5),
    ] {
        assert_eq!(r.first_error, None);
        assert_eq!(r.count, count, "{track:?}");
        assert_eq!(r.stalled, stall == Some(track), "{track:?}");
        if sync {
            println!("{track:?} max_handoff_error_ns={}", r.max_handoff_error_ns);
        }
    }
    if cfg!(target_os = "linux") && cycles >= 250 {
        assert!(v.rss.is_some(), "missing resident memory samples");
    }
    if let Some((base, _, peak)) = v.rss {
        assert!(peak <= base + 16 * 1024, "RSS grew by more than 16 MiB");
    }
}

#[test]
fn marker_check_detects_drift_and_out_of_order_payloads() {
    gst::init().unwrap();
    for (marker, pts, error) in [
        (0u64, 132, None),
        (0, 133, Some("expected")),
        (1, 132, Some("invalid payload")),
    ] {
        let mut report = Report::default();
        let mut buf = Buffer::from_mut_slice(marker.to_be_bytes());
        buf.get_mut()
            .unwrap()
            .set_pts(ClockTime::from_mseconds(pts));
        report.observe(Track::Audio, &buf);
        match error {
            None => assert_eq!(report.first_error, None),
            Some(msg) => assert!(report.first_error.unwrap().contains(msg)),
        }
    }
}

#[test]
fn both_tracks_survive_backpressure_and_timestamp_wrap() {
    for slow in [Track::Video, Track::Audio] {
        play(25, Some(slow), false);
    }
}

#[test]
#[ignore = "extended playback, use a dedicated process for RSS measurements"]
fn sustained_sd_playback() {
    // Multiples of three seconds contain an integral number of GOPs.
    let seconds = std::env::var("MPEG2_PLAYBACK_SECONDS")
        .map_or(60, |s| s.parse::<u64>().expect("integer duration"));
    assert!((3..=86400).contains(&seconds) && seconds.is_multiple_of(3));
    let sync = match std::env::var("MPEG2_PLAYBACK_SYNC").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("0") => false,
        Ok("1") => true,
        _ => panic!("MPEG2_PLAYBACK_SYNC must be 0 or 1"),
    };
    play(seconds / 3 * 25, None, sync);
}
