//! Offline check of the adapter against the core. There are no transport
//! timestamps in an elementary stream. Check the nominal presentation
//! timeline from one supplied PTS, separately from delivery and wall time.
use super::*;
use mpeg2::video::{AccessUnit, DisplayDecoder, Frame, Parser, Reject, Step};
use std::io::Read;

#[derive(Default)]
struct Presentation {
    frames: u64,
    field_pictures: u64,
    repeat: u64,
    frame_events: u64,
    field_events: u64,
    parity_breaks: u64,
    next_top: Option<bool>,
    rate: Option<(u32, u32)>,
    periods: u64,
    origin: ClockTime,
}

impl Presentation {
    // Scale from an absolute count, independently of the plugin's
    // quotient and accumulated fractional nanoseconds.
    fn time(&self) -> ClockTime {
        let (num, den) = self.rate.unwrap();
        let delta = u128::from(self.periods) * 500_000_000 * u128::from(den) / u128::from(num);
        self.origin + ClockTime::from_nseconds(delta.try_into().unwrap())
    }

    fn check(&mut self, h: &mut Harness, expected: Frame<'_>) {
        let out = h.try_pull().expect("missing raw frame");
        let p = expected.picture;
        let seq = expected.sequence;
        if self.rate != Some(seq.frame_rate) {
            if self.rate.is_some() {
                self.origin = self.time();
            }
            self.rate = Some(seq.frame_rate);
            self.periods = 0;
        }
        let start = self.time();
        let flags = out.video_flags();
        assert!(!flags.contains(Flags::ONEFIELD));
        assert_eq!(flags.contains(Flags::TFF), p.top_field_first);
        assert_eq!(flags.contains(Flags::RFF), p.repeat_first_field);
        assert_eq!(flags.contains(Flags::INTERLACED), !p.progressive_frame);
        self.repeat += u64::from(p.repeat_first_field);
        if seq.progressive_sequence {
            let count = if p.repeat_first_field {
                2 + u64::from(p.top_field_first)
            } else {
                1
            };
            self.frame_events += count;
            self.periods += 2 * count;
            self.next_top = None;
        } else {
            // Alternation across frames is an input property. Preserve a
            // violation separately if the decoder transmits the flags exactly.
            if let Some(top) = self.next_top {
                self.parity_breaks += u64::from(top != p.top_field_first);
            }
            let count = 2 + u64::from(p.repeat_first_field);
            self.field_events += count;
            self.periods += count;
            self.next_top = Some(p.top_field_first ^ p.repeat_first_field);
        }
        assert_eq!(out.pts(), Some(start), "PTS at frame {}", self.frames);
        assert_eq!(
            out.duration(),
            Some(self.time() - start),
            "duration at frame {}",
            self.frames
        );
        let caps = h.sinkpad().unwrap().current_caps().unwrap();
        let info = gst_video::VideoInfo::from_caps(&caps).unwrap();
        assert_eq!(info.format(), gst_video::VideoFormat::I420);
        assert_eq!(
            (info.width(), info.height()),
            (u32::from(seq.width), u32::from(seq.height))
        );
        assert_eq!(
            info.interlace_mode(),
            if seq.progressive_sequence {
                gst_video::VideoInterlaceMode::Progressive
            } else {
                gst_video::VideoInterlaceMode::Mixed
            }
        );
        let raw = gst_video::VideoFrameRef::from_buffer_ref_readable(&out, &info).unwrap();
        for (i, plane) in [expected.y, expected.cb, expected.cr]
            .into_iter()
            .enumerate()
        {
            let stride = usize::try_from(raw.plane_stride()[i]).unwrap();
            let samples = raw.plane_data(i as u32).unwrap();
            for (row, line) in plane.rows().enumerate() {
                let pos = row * stride;
                assert!(
                    line == &samples[pos..pos + line.len()],
                    "frame {} plane {i} row {row}",
                    self.frames
                );
            }
        }
        self.frames += 1;
    }
}

fn units(mut data: &[u8], playback: bool) -> impl Iterator<Item = (AccessUnit, &[u8])> {
    let mut parser = Parser::new();
    if playback {
        parser = parser.allow_reserved_aspect_ratio();
    }
    std::iter::from_fn(move || {
        while !data.is_empty() {
            match parser.parse(data, true) {
                Step::Picture(unit) => {
                    let (coded, rest) = data.split_at(unit.size);
                    data = rest;
                    return Some((unit, coded));
                }
                Step::Skip {
                    size,
                    reason: Reject::Unsynchronized,
                } if data[..size].iter().all(|&b| b == 0) => data = &data[size..],
                _ => {
                    let mode = if playback { "playback" } else { "default" };
                    println!("dynamic_mode={mode} decoding=incomplete error=InvalidInput");
                    panic!("incomplete input");
                }
            }
        }
        None
    })
}

// An initial reference can precede one or more B pictures in coded
// order. Put the sole synthetic PTS on the first *displayed* picture,
// or its first field. Inspect only the headers up to the next picture.
fn first_display_index(data: &[u8], playback: bool) -> usize {
    let mut input = units(data, playback);
    let (first, coded) = input.next().expect("empty stream");
    let (index, last) = if first.picture.picture_structure == 3 {
        (1, coded)
    } else {
        (2, input.next().expect("missing partner field").1)
    };
    if !first.sequence.low_delay
        && matches!(first.picture.coding_type, 1 | 2)
        && !last.ends_with(&[0, 0, 1, 0xb7])
        && input
            .next()
            .is_some_and(|(next, _)| next.picture.coding_type == 3)
    {
        index
    } else {
        0
    }
}

fn verify(data: &[u8], playback: bool) -> Presentation {
    init();
    let start = first_display_index(data, playback);
    let mut core = DisplayDecoder::new();
    let mut h = Harness::new("rsmpeg2videodec");
    if playback {
        core = core.allow_reserved_aspect_ratio();
        h.element()
            .unwrap()
            .set_property("allow-reserved-aspect-ratio", true);
    }
    let mut stats = Presentation {
        origin: ClockTime::SECOND,
        ..Presentation::default()
    };
    for (index, (unit, coded)) in units(data, playback).enumerate() {
        if index == 0 {
            let version = if unit.mpeg1.is_some() { 1 } else { 2 };
            h.set_src_caps_str(&format!(
                "video/mpeg,mpegversion={version},systemstream=false,parsed=true"
            ));
        }
        if core.pending_field().is_some() {
            assert_eq!(unit.picture_offset, 0, "missing partner field");
        }
        stats.field_pictures += u64::from(unit.picture.picture_structure != 3);
        h.push(timed(
            coded.to_vec(),
            (index == start).then_some(stats.origin),
        ))
        .unwrap();
        if let Some((tag, frame)) = core.push(coded, index).unwrap() {
            if stats.frames == 0 {
                assert_eq!(tag, start);
            }
            stats.check(&mut h, frame);
        }
        let end = coded.ends_with(&[0, 0, 1, 0xb7]);
        if end || unit.sequence.low_delay || unit.picture.coding_type == 4 {
            if end {
                assert!(core.pending_field().is_none());
            }
            if core.pending().is_some() {
                let (_, frame) = core.drain().unwrap();
                stats.check(&mut h, frame);
            }
        }
        if end {
            stats.next_top = None;
        }
        assert!(h.try_pull().is_none(), "extra output");
    }
    assert!(core.pending_field().is_none());
    assert!(h.push_event(event::Eos::new()));
    if let Some((_, frame)) = core.drain() {
        stats.check(&mut h, frame);
    }
    assert!(h.try_pull().is_none() && stats.frames > 0);
    stats
}

#[test]
fn leading_b_picture_starts_the_display_clock() {
    let mut anchor = intra(16);
    temporal_reference(&mut anchor[22..], 1);
    let mut b = BIDIRECTIONAL.to_vec();
    temporal_reference(&mut b, 0);
    // Scale 8, address increment 1, backward prediction, zero vector.
    b[22..].copy_from_slice(&[0x42, 0xb0]);
    let data = [anchor, b].concat();
    assert_eq!(first_display_index(&data, false), 1);
    assert_eq!(verify(&data, false).frames, 2);
}

#[test]
fn adapter_matches_core_and_reports_input_parity_separately() {
    let aligned = verify(&cbr::stream().concat(), false);
    assert_eq!((aligned.frames, aligned.frame_events), (4, 4));
    let data = [
        start_fields(true, true),
        field(false),
        field(false),
        field(true),
    ]
    .concat();
    let broken = verify(&data, false);
    assert_eq!(
        (broken.frames, broken.field_pictures, broken.field_events),
        (2, 4, 4)
    );
    assert_eq!(broken.parity_breaks, 1);
}

#[test]
#[ignore = "optional local raw elementary stream"]
fn local_stream() {
    let Some(path) = std::env::var_os("MPEG2_DYNAMIC_ES") else {
        println!("No MPEG2_DYNAMIC_ES, checking synthetic data only");
        adapter_matches_core_and_reports_input_parity_separately();
        return;
    };
    const MAX: u64 = 128 * 1024 * 1024;
    let mut data = Vec::new();
    std::fs::File::open(path)
        .unwrap()
        .take(MAX + 1)
        .read_to_end(&mut data)
        .unwrap();
    assert!(data.len() as u64 <= MAX);
    let playback = std::env::var_os("MPEG2_DYNAMIC_PLAYBACK").is_some_and(|v| v == "1");
    let r = verify(&data, playback);
    let mode = if playback { "playback" } else { "default" };
    println!(
        "dynamic_mode={mode} decoding=complete frames={} field_pictures={} rff={} frame_events={} field_events={} parity_breaks={}",
        r.frames, r.field_pictures, r.repeat, r.frame_events, r.field_events, r.parity_breaks
    );
}
