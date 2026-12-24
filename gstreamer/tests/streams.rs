//! Exercise the real sink, dynamic source pads and state transitions without codecs.
use gst::prelude::*;
use gst_check::Harness;
use std::collections::BTreeMap;
use std::sync::{
    Once,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

const CAPS: &str = "video/mpegts, systemstream=(boolean)true, packetsize=(int)188";

// H.222.0 §2.4.4. Pointer, section and CRC. Programs 1 and 2 use PMT PIDs
// 0x20 and 0x21. Version 1 replaces video PID 0x41 while retaining audio.
const PAT: &[u8] = &[
    0, 0, 0xb0, 0x11, 0, 1, 0xc1, 0, 0, 0, 1, 0xe0, 0x20, 0, 2, 0xe0, 0x21, 0x1d, 0xd4, 0x9c, 0x26,
];
const PMT: &[u8] = &[
    0, 2, 0xb0, 0x17, 0, 1, 0xc1, 0, 0, 0xe0, 0x41, 0xf0, 0, 2, 0xe0, 0x41, 0xf0, 0, 3, 0xe0, 0x42,
    0xf0, 0, 0x34, 0xda, 0x3d, 0x87,
];
const CHANGED: &[u8] = &[
    0, 2, 0xb0, 0x17, 0, 1, 0xc3, 0, 0, 0xe0, 0x43, 0xf0, 0, 2, 0xe0, 0x43, 0xf0, 0, 3, 0xe0, 0x42,
    0xf0, 0, 0x79, 0xb6, 0x57, 0x14,
];
const SECOND: &[u8] = &[
    0, 2, 0xb0, 0x17, 0, 2, 0xc1, 0, 0, 0xe0, 0x43, 0xf0, 0, 2, 0xe0, 0x43, 0xf0, 0, 3, 0xe0, 0x42,
    0xf0, 0, 0xd1, 0x79, 0x52, 0x86,
];

fn packet(pid: u8, counter: u8, payload: &[u8]) -> [u8; 188] {
    let mut ts = [0xff; 188];
    ts[..6].copy_from_slice(&[
        0x47,
        0x40,
        pid,
        0x30 | counter,
        183 - payload.len() as u8,
        0,
    ]);
    ts[188 - payload.len()..].copy_from_slice(payload);
    ts
}

// The elementary payload is just a marker. Consecutive PTS differ by 3600 ticks.
fn pes(pid: u8, counter: u8, marker: &[u8]) -> [u8; 188] {
    pes_at(pid, counter, 90_000 + 3600 * u64::from(counter), marker)
}

fn pes_at(pid: u8, counter: u8, pts: u64, marker: &[u8]) -> [u8; 188] {
    let id = if pid == 0x42 { 0xc0 } else { 0xe0 };
    let length = 8 + marker.len() as u8;
    let mut data = vec![0, 0, 1, id, 0, length, 0x80, 0x80, 5];
    data.extend([
        0x21 | ((pts >> 29) as u8 & 14),
        (pts >> 22) as u8,
        (pts >> 14) as u8 | 1,
        (pts >> 7) as u8,
        (pts << 1) as u8 | 1,
    ]);
    data.extend(marker);
    packet(pid, counter, &data)
}

fn unbounded(marker: &[u8]) -> [u8; 188] {
    // A PES_packet_length of zero keeps this unit pending until EOS.
    let mut data = vec![0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5, 0x21, 0, 5, 0xbf, 0x21];
    data.extend(marker);
    packet(0x41, 0, &data)
}

struct Output {
    // Keep the dynamically linked peer alive for as long as we observe it.
    sink: gst::Pad,
    buffers: mpsc::Receiver<gst::Buffer>,
    events: mpsc::Receiver<gst::Event>,
}

impl Output {
    fn buffer(&self, marker: &[u8]) -> gst::Buffer {
        let buf = self.buffers.try_recv().expect("missing elementary data");
        assert_eq!(buf.map_readable().unwrap().as_slice(), marker);
        buf
    }

    fn events(&self) -> Vec<gst::EventType> {
        self.events
            .try_iter()
            .map(|event| {
                if let gst::EventView::Segment(segment) = event.view() {
                    assert_eq!(segment.segment().format(), gst::Format::Time);
                }
                event.type_()
            })
            .collect()
    }
}

struct Playback {
    input: Harness,
    element: gst::Element,
    added: mpsc::Receiver<(String, Output)>,
    changes: mpsc::Receiver<(String, &'static str)>,
}

impl Playback {
    fn new(audio: bool, program: i32) -> Self {
        Self::with_video_limit(audio, program, None)
    }

    fn with_video_limit(audio: bool, program: i32, limit: Option<usize>) -> Self {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            gst::init().unwrap();
            gstmpeg2rs::plugin_register_static().unwrap();
        });
        let element = gst::ElementFactory::make("rsmpeg2tsdemux")
            .property("program-number", program)
            .build()
            .unwrap();
        let (added, rx) = mpsc::channel();
        let (notify, changes) = mpsc::channel();
        element.connect_pad_added(move |_, src| {
            if !audio && src.name().starts_with("audio_") {
                return;
            }
            let name = src.name().to_string();
            let notify = notify.clone();
            let _ = notify.send((name.clone(), "added"));
            let limit = limit.filter(|_| name.starts_with("video_"));
            let count = AtomicUsize::new(0);
            let (send_buffer, buffers) = mpsc::channel();
            let (send_event, events) = mpsc::channel();
            let sink = gst::Pad::builder(gst::PadDirection::Sink)
                .chain_function(move |_, _, buffer| {
                    send_buffer
                        .send(buffer)
                        .map_err(|_| gst::FlowError::Error)?;
                    if limit.is_some_and(|n| count.fetch_add(1, Ordering::Relaxed) + 1 >= n) {
                        return Err(gst::FlowError::Eos);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .event_function(move |_, _, event| {
                    if event.type_() == gst::EventType::Eos {
                        let _ = notify.send((name.clone(), "eos"));
                    }
                    send_event.send(event).is_ok()
                })
                .build();
            if sink.set_active(true).is_ok() && src.link(&sink).is_ok() {
                let _ = added.send((
                    src.name().to_string(),
                    Output {
                        sink,
                        buffers,
                        events,
                    },
                ));
            }
        });
        let mut input = Harness::with_element(&element, Some("sink"), None);
        input.set_src_caps_str(CAPS);
        Self {
            input,
            element,
            added: rx,
            changes,
        }
    }

    fn push(&mut self, packets: &[[u8; 188]]) {
        // Use chunks smaller than a TS packet and coprime to its length.
        for bytes in packets.as_flattened().chunks(113) {
            self.input
                .push(gst::Buffer::from_mut_slice(bytes.to_vec()))
                .unwrap();
        }
    }

    fn outputs(&self) -> BTreeMap<String, Output> {
        let mut outputs = BTreeMap::new();
        for (name, output) in self.added.try_iter() {
            assert!(
                outputs.insert(name, output).is_none(),
                "pad recreated unexpectedly"
            );
        }
        outputs
    }

    fn assert_video_replaced_before_eos(&self) {
        // An EOS on the only linked output before its successor is added
        // can cause a pipeline-wide EOS during a program or PID switch.
        let mut video = self
            .changes
            .try_iter()
            .filter(|(name, _)| name.starts_with("video_"));
        assert_eq!(video.next(), Some(("video_0041".into(), "added")));
        assert_eq!(video.next(), Some(("video_0043".into(), "added")));
    }

    fn eos(&mut self) {
        assert!(self.input.push_event(gst::event::Eos::new()));
    }
}

#[test]
fn emits_both_tracks_with_common_timing_and_time_segments() {
    use gst::EventType::*;
    let mut run = Playback::new(true, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes(0x41, 0, b"v1"),
        pes(0x42, 0, b"a1"),
        pes(0x41, 1, b"v2"),
        pes(0x42, 1, b"a2"),
    ]);
    run.eos();
    let outputs = run.outputs();
    assert_eq!(outputs.len(), 2);
    let mut starts = Vec::new();
    for (name, media, version, one, two) in [
        ("video_0041", "video/mpeg", 2, b"v1", b"v2"),
        ("audio_0042", "audio/mpeg", 1, b"a1", b"a2"),
    ] {
        let out = &outputs[name];
        assert_eq!(out.events(), [StreamStart, Caps, Segment, Eos]);
        let caps = out.sink.current_caps().unwrap();
        let structure = caps.structure(0).unwrap();
        assert_eq!(structure.name(), media);
        assert_eq!(structure.get::<i32>("mpegversion").unwrap(), version);
        let first = out.buffer(one);
        let second = out.buffer(two);
        assert!(first.flags().contains(gst::BufferFlags::DISCONT));
        assert!(!second.flags().contains(gst::BufferFlags::DISCONT));
        let pts = first.pts().unwrap();
        assert_eq!(
            second.pts().unwrap() - pts,
            gst::ClockTime::from_mseconds(40)
        );
        starts.push(pts);
        assert!(out.buffers.try_recv().is_err());
    }
    assert_eq!(starts[0], starts[1]);
}

#[test]
fn selecting_program_two_ignores_the_first_program_and_an_unlinked_audio_pad() {
    let mut run = Playback::new(false, 2);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes(0x41, 0, b"wrong"),
        packet(0x21, 0, SECOND),
        pes(0x42, 0, b"unlinked"),
        pes(0x43, 0, b"selected"),
    ]);
    run.eos();
    assert!(!run.element.static_pad("audio_0042").unwrap().is_linked());
    let outputs = run.outputs();
    assert_eq!(outputs.len(), 1);
    let video = &outputs["video_0043"];
    video.buffer(b"selected");
    assert_eq!(video.events().last(), Some(&gst::EventType::Eos));
}

#[test]
fn replacing_a_video_pid_keeps_audio_linked() {
    let mut run = Playback::new(true, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes(0x41, 0, b"old"),
        pes(0x42, 0, b"a1"),
        packet(0x20, 1, CHANGED),
        pes(0x41, 1, b"retired"),
        pes(0x43, 0, b"new"),
        pes(0x42, 1, b"a2"),
    ]);
    run.eos();
    run.assert_video_replaced_before_eos();
    assert!(run.element.static_pad("video_0041").is_none());
    let outputs = run.outputs();
    let old = &outputs["video_0041"];
    old.buffer(b"old");
    assert!(old.buffers.try_recv().is_err());
    outputs["video_0043"].buffer(b"new");
    outputs["audio_0042"].buffer(b"a1");
    outputs["audio_0042"].buffer(b"a2");
}

#[test]
fn flush_discards_pending_pes_and_restarts_the_segment() {
    use gst::EventType::*;
    let mut run = Playback::new(false, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        unbounded(b"discard"),
        pes(0x42, 0, b"unlinked"),
    ]);
    let outputs = run.outputs();
    let video = &outputs["video_0041"];
    video.events();
    assert!(run.input.push_event(gst::event::FlushStart::new()));
    assert!(run.input.push_event(gst::event::FlushStop::new(true)));
    let segment = gst::FormattedSegment::<gst::format::Bytes>::new();
    assert!(run.input.push_event(gst::event::Segment::new(&segment)));
    run.push(&[packet(0, 0, PAT), packet(0x20, 0, PMT), unbounded(b"fresh")]);
    run.eos();
    assert!(run.outputs().is_empty());
    let events = video.events();
    assert!(events.starts_with(&[FlushStart, FlushStop]));
    assert!(events.ends_with(&[Segment, Eos]));
    assert!(
        video
            .buffer(b"fresh")
            .flags()
            .contains(gst::BufferFlags::DISCONT)
    );
    assert!(video.buffers.try_recv().is_err());
}

#[test]
fn a_new_playback_on_the_same_element_cannot_drain_old_data() {
    let mut run = Playback::new(false, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        unbounded(b"stale"),
        pes(0x42, 0, b"audio"),
    ]);
    let first = run.outputs();
    run.element.set_state(gst::State::Ready).unwrap();
    assert!(run.element.src_pads().is_empty());
    run.input.play();
    assert!(
        run.input
            .push_event(gst::event::StreamStart::new("second-playback"))
    );
    run.input.set_src_caps_str(CAPS);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        unbounded(b"second"),
    ]);
    run.eos();
    assert!(first["video_0041"].buffers.try_recv().is_err());
    let second = run.outputs();
    let video = &second["video_0041"];
    video.buffer(b"second");
    assert!(video.buffers.try_recv().is_err());
}

#[test]
fn switching_programs_while_playing_retires_old_outputs() {
    let mut run = Playback::new(false, 1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes(0x41, 0, b"one"),
        pes(0x42, 0, b"unlinked"),
    ]);
    let first = run.outputs();
    run.element.set_property("program-number", 2i32);
    run.push(&[
        packet(0x21, 0, SECOND),
        pes(0x41, 1, b"retired"),
        pes(0x43, 0, b"two"),
    ]);
    run.eos();
    let second = run.outputs();
    run.assert_video_replaced_before_eos();
    assert!(run.element.static_pad("video_0041").is_none());
    first["video_0041"].buffer(b"one");
    assert!(first["video_0041"].buffers.try_recv().is_err());
    second["video_0043"].buffer(b"two");
}

#[test]
fn oversized_unbounded_video_is_dropped_and_the_next_pes_recovers() {
    let mut run = Playback::new(false, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes(0x41, 15, b"before"),
        unbounded(b"oversized"),
    ]);

    // Cross the 4 MiB limit without a transport discontinuity or a new PES.
    let count = (4 * 1024 * 1024 / 184) + 1;
    let mut data = Vec::with_capacity(count * 188);
    for counter in 1..=count {
        let mut continuation = [0x55; 188];
        continuation[..4].copy_from_slice(&[0x47, 0, 0x41, 0x10 | (counter % 16) as u8]);
        data.extend(continuation);
    }
    run.input.push(gst::Buffer::from_mut_slice(data)).unwrap();
    run.push(&[pes(0x41, ((count + 1) % 16) as u8, b"after")]);
    run.eos();

    let outputs = run.outputs();
    let video = &outputs["video_0041"];
    video.buffer(b"before");
    assert!(
        video
            .buffer(b"after")
            .flags()
            .contains(gst::BufferFlags::DISCONT)
    );
    assert!(video.buffers.try_recv().is_err());
}

#[test]
fn downstream_video_eos_does_not_truncate_audio() {
    let mut run = Playback::with_video_limit(true, -1, Some(2));
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes(0x41, 0, b"v1"),
        pes(0x42, 0, b"a1"),
        pes(0x41, 1, b"v2"),
        pes(0x42, 1, b"a2"),
        pes(0x41, 2, b"v3"),
        pes(0x42, 2, b"a3"),
        pes(0x41, 3, b"v4"),
        pes(0x42, 3, b"a4"),
    ]);
    run.eos();
    let outputs = run.outputs();
    let video = &outputs["video_0041"];
    video.buffer(b"v1");
    video.buffer(b"v2");
    assert!(video.buffers.try_recv().is_err());
    let audio = &outputs["audio_0042"];
    for marker in [b"a1", b"a2", b"a3", b"a4"] {
        audio.buffer(marker);
    }
    assert!(audio.buffers.try_recv().is_err());
    assert_eq!(audio.events().last(), Some(&gst::EventType::Eos));
}

#[test]
fn without_pcr_the_first_arrival_need_not_have_the_earliest_pts() {
    let mut run = Playback::new(true, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        pes_at(0x41, 0, 99_000, b"later"),
        pes_at(0x42, 0, 90_000, b"earlier"),
    ]);
    run.eos();
    let outputs = run.outputs();
    let video = &outputs["video_0041"];
    let audio = &outputs["audio_0042"];
    let later = video.buffer(b"later").pts().unwrap();
    let earlier = audio.buffer(b"earlier").pts().unwrap();
    let delta = gst::ClockTime::from_mseconds(100);
    assert_eq!(later, earlier + delta);
    // Both samples must also survive segment clipping in a real sink.
    let running_time = |out: &Output, pts| {
        let event = out.sink.sticky_event::<gst::event::Segment>(0).unwrap();
        let segment = event.segment().downcast_ref::<gst::ClockTime>().unwrap();
        segment
            .to_running_time(pts)
            .expect("sample clipped by segment")
    };
    assert_eq!(
        running_time(video, later),
        running_time(audio, earlier) + delta
    );
}

#[test]
fn clock_restart_before_the_previous_video_pes_ends_preserves_both_epochs() {
    fn video(counter: u8, base: u64, pts: u64, marker: &[u8]) -> [u8; 188] {
        let mut ts = pes_at(0x41, counter, pts, marker);
        ts[188 - marker.len() - 9] = 0; // unbounded PES
        ts[5] = if counter == 0 { 0x10 } else { 0x90 };
        let pcr = ((base << 15) | 0x7e00).to_be_bytes();
        ts[6..12].copy_from_slice(&pcr[2..]);
        ts
    }

    let mut run = Playback::new(false, -1);
    run.push(&[
        packet(0, 0, PAT),
        packet(0x20, 0, PMT),
        video(0, 90_000, 99_000, b"before"),
        video(1, 0, 9_000, b"after"),
    ]);
    run.eos();
    let outputs = run.outputs();
    let out = &outputs["video_0041"];
    let first = out.buffer(b"before");
    let next = out.buffer(b"after");
    assert_eq!(first.pts(), Some(gst::ClockTime::from_mseconds(100)));
    assert_eq!(next.pts(), Some(gst::ClockTime::from_mseconds(200)));
    assert!(next.flags().contains(gst::BufferFlags::DISCONT));
    assert_eq!(
        out.events()
            .iter()
            .filter(|&&e| e == gst::EventType::Segment)
            .count(),
        1
    );
}
