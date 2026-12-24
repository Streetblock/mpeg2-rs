//! Timed output of the real decoder. Default tests use hand-built inputs.
use super::*;

mod cbr;
mod elementary;

fn timed(bytes: Vec<u8>, pts: Option<ClockTime>) -> Buffer {
    let mut buffer = Buffer::from_mut_slice(bytes);
    buffer.get_mut().unwrap().set_pts(pts);
    buffer
}

fn temporal_reference(picture: &mut [u8], tr: usize) {
    picture[4] = (tr >> 2) as u8;
    picture[5] = (picture[5] & 0x3f) | ((tr & 3) << 6) as u8;
}

// Independent absolute clock. Never sum truncated per-picture durations.
fn boundary(periods: u64, rate: u64) -> ClockTime {
    ClockTime::from_nseconds(periods * 500_000_000 * 1001 / rate)
}

#[test]
fn fractional_frame_rates_keep_phase_over_a_full_temporal_reference_cycle() {
    for (code, rate) in [(1, 24_000), (4, 30_000)] {
        let mut h = decoder();
        let base = ClockTime::from_mseconds(250);
        for i in 0..=1024 {
            let mut coded = if i == 0 {
                let mut key = low_delay(16);
                key[7] = 0x10 | code;
                key
            } else {
                PICTURE.to_vec()
            };
            if i != 0 {
                temporal_reference(&mut coded, i % 1024);
            }
            h.push(timed(coded, (i == 0).then_some(base))).unwrap();
            let out = h.try_pull().unwrap();
            let start = boundary(2 * i as u64, rate);
            let end = boundary(2 * (i + 1) as u64, rate);
            assert_eq!(out.pts(), Some(base + start), "frame {i} at {rate}/1001");
            assert_eq!(
                out.duration(),
                Some(end - start),
                "frame {i} at {rate}/1001"
            );
        }
        assert!(h.push_event(event::Eos::new()));
        assert!(h.try_pull().is_none());
    }
}

#[test]
fn untimed_input_uses_the_same_fractional_clock_from_the_segment_start() {
    let mut h = decoder();
    let origin = ClockTime::from_seconds(3);
    let mut segment = gst::FormattedSegment::<ClockTime>::new();
    segment.set_start(origin);
    assert!(h.push_event(event::Segment::new(&segment)));
    let mut key = low_delay(16);
    key[7] = 0x14;
    key[22 + 15] |= 0x02;
    for (bytes, at, end) in [
        (key, 0, 4),
        (PICTURE.to_vec(), 4, 6),
        (PICTURE.to_vec(), 6, 8),
        (PICTURE.to_vec(), 8, 10),
    ] {
        let mut input = timed(bytes, None);
        if at == 0 {
            input.get_mut().unwrap().set_flags(BufferFlags::DISCONT);
        }
        h.push(input).unwrap();
        let out = h.try_pull().unwrap();
        let start = boundary(at, 30_000);
        assert_eq!(out.pts(), Some(origin + start));
        assert_eq!(out.duration(), Some(boundary(end, 30_000) - start));
    }
}

#[test]
fn new_pts_and_non_nominal_durations_restart_fractional_timing() {
    let mut h = decoder();
    let mut key = low_delay(16);
    key[7] = 0x14;
    h.push(timed(key, Some(ClockTime::ZERO))).unwrap();
    let _ = h.try_pull().unwrap();
    let start = ClockTime::from_seconds(1);
    h.push(timed(PICTURE.to_vec(), Some(start))).unwrap();
    let at_start = h.try_pull().unwrap();
    assert_eq!(at_start.pts(), Some(start));
    assert_eq!(at_start.duration(), Some(boundary(2, 30_000)));
    let mut custom = timed(PICTURE.to_vec(), None);
    custom
        .get_mut()
        .unwrap()
        .set_duration(ClockTime::from_mseconds(41));
    h.push(custom).unwrap();
    let out = h.try_pull().unwrap();
    assert_eq!(out.pts(), Some(start + boundary(2, 30_000)));
    assert_eq!(out.duration(), Some(ClockTime::from_mseconds(41)));
    h.push(timed(PICTURE.to_vec(), None)).unwrap();
    let next = h.try_pull().unwrap();
    assert_eq!(
        next.pts(),
        Some(start + boundary(2, 30_000) + ClockTime::from_mseconds(41))
    );
    assert_eq!(next.duration(), Some(boundary(2, 30_000)));
}

#[test]
fn mixed_sequence_alternates_fields_across_three_two_cadence() {
    // At 30000/1001 Hz a progressive picture with RFF in a mixed
    // sequence spans three fields. The next frame starts on the
    // opposite parity. Alternate with individually coded field pairs.
    let mut h = decoder();
    h.use_testclock();
    let base = ClockTime::from_seconds(1);
    let mut elapsed = 0;
    let mut events = Vec::new();
    for (i, (top, repeat)) in [(true, true), (false, false), (false, true), (true, false)]
        .into_iter()
        .enumerate()
    {
        h.set_time(boundary(elapsed, 30_000)).unwrap();
        if repeat {
            let mut pic = PICTURE.to_vec();
            temporal_reference(&mut pic, i);
            pic[15] |= if top { 0x82 } else { 0x02 };
            pic.extend([0, 0, 1, 2]);
            pic.extend(&PICTURE[21..]);
            if i == 0 {
                let mut header = start_fields(true, true);
                header.truncate(22);
                header[7] = 0x14;
                pic = [header, pic].concat();
            }
            h.push(timed(pic, (i == 0).then_some(base))).unwrap();
        } else {
            for (second, parity) in [(false, top), (true, !top)] {
                let mut pic = field(parity);
                temporal_reference(&mut pic, i);
                h.push(timed(pic, None)).unwrap();
                if !second {
                    assert!(h.try_pull().is_none());
                    h.set_time(boundary(elapsed + 1, 30_000)).unwrap();
                }
            }
        }
        let out = h.try_pull().unwrap();
        assert!(h.try_pull().is_none());
        let start = boundary(elapsed, 30_000);
        assert_eq!(out.pts(), Some(base + start));
        let flags = out.video_flags();
        assert!(!flags.contains(Flags::ONEFIELD));
        assert_eq!(flags.contains(Flags::INTERLACED), !repeat);
        assert_eq!(flags.contains(Flags::RFF), repeat);
        assert_eq!(flags.contains(Flags::TFF), top);
        let raw = out.map_readable().unwrap();
        for field in 0..(2 + u64::from(flags.contains(Flags::RFF))) {
            let top = flags.contains(Flags::TFF) == field.is_multiple_of(2);
            events.push((top, raw[if top { 0 } else { 16 }]));
            elapsed += 1;
        }
        assert_eq!(out.duration(), Some(boundary(elapsed, 30_000) - start));
    }
    let caps = h.sinkpad().unwrap().current_caps().unwrap();
    let info = gst_video::VideoInfo::from_caps(&caps).unwrap();
    assert_eq!(info.interlace_mode(), gst_video::VideoInterlaceMode::Mixed);
    assert_eq!(
        events,
        [
            (true, 129),
            (false, 129),
            (true, 129),
            (false, 127),
            (true, 129),
            (false, 129),
            (true, 129),
            (false, 129),
            (true, 129),
            (false, 127),
        ]
    );
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

#[test]
fn progressive_repeats_span_two_or_three_whole_frames() {
    // Separate syntax probe at 60000/1001 Hz, beyond Main Level.
    let mut h = decoder();
    let mut key = intra(16);
    key[7] = 0x17;
    key[17] = 0x4a; // Main Profile, High Level
    key[22 + 15] |= 0x02;
    h.push(timed(key, Some(ClockTime::ZERO))).unwrap();
    let mut next = PICTURE.to_vec();
    temporal_reference(&mut next, 1);
    next[15] |= 0x82;
    h.push(timed(next, None)).unwrap();
    let mut last = PICTURE.to_vec();
    temporal_reference(&mut last, 2);
    last.extend([0, 0, 1, 0xb7]);
    h.push(timed(last, None)).unwrap();
    for (at, end, top) in [(0, 2, false), (2, 5, true), (5, 6, false)] {
        let out = h.try_pull().unwrap();
        let flags = out.video_flags();
        assert!(!flags.intersects(Flags::INTERLACED | Flags::ONEFIELD));
        assert_eq!(flags.contains(Flags::TFF), top);
        assert_eq!(flags.contains(Flags::RFF), end - at > 1);
        let start = boundary(2 * at, 60_000);
        assert_eq!(out.pts(), Some(start));
        assert_eq!(out.duration(), Some(boundary(2 * end, 60_000) - start));
    }
    assert!(h.try_pull().is_none());
}

#[test]
fn low_delay_transport_gap_preserves_supplied_pts_without_extra_frames() {
    let mut h = decoder();
    for (i, (tr, ms)) in [(1023, 100), (0, 220), (3, 260)].into_iter().enumerate() {
        let mut data = if i == 0 {
            low_delay(16)
        } else {
            PICTURE.to_vec()
        };
        temporal_reference(&mut data[if i == 0 { 22 } else { 0 }..], tr);
        push(&mut h, &data, ms);
        pull(&mut h, ms);
        assert!(h.try_pull().is_none());
    }
}
