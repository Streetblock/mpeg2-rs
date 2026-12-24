//! Parser framing tests. Synthetic headers follow H.262 §6.2. The short
//! slice bodies are opaque markers. No decoder or reference parser is needed.
use gst::{Buffer, BufferFlags, ClockTime, Fraction, event, prelude::PadExt};
use gst_check::Harness;
use std::sync::Once;

const CAPS: &str = "video/mpeg,mpegversion=2,systemstream=false,parsed=false";

// Main profile at Main level, 4:3 display, 25 Hz, 4:2:0, BT.709.
// Sequence header, sequence extension and sequence display extension.
const PROGRESSIVE: &[u8] = &[
    0, 0, 1, 0xb3, 0x2d, 0x02, 0x40, 0x23, 0x09, 0xc4, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1,
    0, 0, 0, 0, 1, 0xb5, 0x23, 1, 1, 1, 0x0b, 0x42, 0x12, 0,
];
const INTERLACED: &[u8] = &[
    0, 0, 1, 0xb3, 0x16, 0x01, 0x20, 0x23, 0x09, 0xc4, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x82, 0, 1,
    0, 0, 0, 0, 1, 0xb5, 0x23, 1, 1, 1, 0x05, 0x82, 0x09, 0,
];
const GOP: &[u8] = &[0, 0, 1, 0xb8, 0, 8, 0, 0x40];
const INTRA: &[u8] = &[0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8];
const FRAME: &[u8] = &[0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80];
const TOP_FIRST: &[u8] = &[0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0xc0, 0];
const SLICE: &[u8] = &[0, 0, 1, 1, 0x2b, 0x5a, 0xb5];
const PICTURE_P: &[u8] = &[
    0, 0, 1, 0, 0, 0x57, 0xff, 0xfb, 0x80, 0, 0, 1, 0xb5, 0x81, 0x1f, 0xf3, 0x41, 0x80, 0, 0, 1, 1,
    0x2b, 0x5a, 0xb5,
];

fn parser() -> Harness {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        gst::init().unwrap();
        gstmpeg2rs::plugin_register_static().unwrap();
    });
    let mut h = Harness::new("rsmpeg2videoparse");
    h.set_src_caps_str(CAPS);
    h
}

fn push(h: &mut Harness, bytes: &[u8]) {
    h.push(Buffer::from_mut_slice(bytes.to_vec())).unwrap();
}

fn take(h: &mut Harness, expected: &[u8]) -> Buffer {
    let buf = h.try_pull().expect("missing picture");
    assert_eq!(buf.map_readable().unwrap().as_slice(), expected);
    buf
}

#[test]
fn playback_omits_reserved_aspect_ratio_and_renegotiates_known_values() {
    let mut strict = parser();
    let mut playback = Harness::new_parse("rsmpeg2videoparse allow-reserved-aspect-ratio=true");
    playback.set_src_caps_str(CAPS);
    for code in [2, 8, 15, 0, 3] {
        let mut unit = [PROGRESSIVE, INTRA, FRAME, SLICE, &[0, 0, 1, 0xb7]].concat();
        unit[7] = code << 4 | 3;
        push(&mut strict, &unit);
        push(&mut playback, &unit);
        if matches!(code, 2 | 3) {
            take(&mut strict, &unit);
        }
        assert!(strict.try_pull().is_none());
        if code != 0 {
            take(&mut playback, &unit);
            let caps = playback.sinkpad().unwrap().current_caps().unwrap();
            let s = caps.structure(0).unwrap();
            assert_eq!(s.get::<i32>("mpegversion").unwrap(), 2);
            assert_eq!(s.has_field("pixel-aspect-ratio"), code <= 4);
        }
        assert!(playback.try_pull().is_none());
    }
}

#[test]
fn split_start_codes_and_eos_preserve_complete_pictures() {
    let first = [PROGRESSIVE, GOP, INTRA, FRAME, SLICE].concat();
    let stream = [first.as_slice(), PICTURE_P].concat();
    for size in [1, 3, 17, stream.len()] {
        let mut h = parser();
        for chunk in stream.chunks(size) {
            push(&mut h, chunk);
        }
        let key = take(&mut h, &first);
        assert!(key.flags().contains(BufferFlags::MARKER));
        assert!(!key.flags().contains(BufferFlags::DELTA_UNIT));
        assert!(h.try_pull().is_none());
        assert!(h.push_event(event::Eos::new()));
        let delta = take(&mut h, PICTURE_P);
        assert!(delta.flags().contains(BufferFlags::MARKER));
        assert!(delta.flags().contains(BufferFlags::DELTA_UNIT));
        assert!(h.try_pull().is_none());
    }
}

#[test]
fn durations_count_fields_and_repeated_frames() {
    // Picture structure, top_field_first and repeat_first_field (§6.3.10).
    for (sequence, structure, flags, progressive, ms) in [
        (INTERLACED, 1, 0x00, 0, 20),
        (INTERLACED, 2, 0x00, 0, 20),
        (INTERLACED, 3, 0x43, 0x80, 60),
        (PROGRESSIVE, 3, 0x43, 0x80, 80),
        (PROGRESSIVE, 3, 0xc3, 0x80, 120),
    ] {
        let mut h = parser();
        let mut ext = FRAME.to_vec();
        ext[6] = 0xf0 | structure;
        ext[7] = flags;
        ext[8] = progressive;
        let input = [sequence, INTRA, &ext, SLICE].concat();
        push(&mut h, &input);
        assert!(h.push_event(event::Eos::new()));
        assert_eq!(
            take(&mut h, &input).duration(),
            Some(ClockTime::from_mseconds(ms))
        );
    }
}

#[test]
fn timestamps_follow_the_picture_after_a_split_gop_header() {
    let mut h = parser();
    let first = [PROGRESSIVE, GOP, INTRA, FRAME, SLICE].concat();
    let next = [INTRA, FRAME, SLICE].concat();
    let input = [first.as_slice(), GOP].concat();
    for (bytes, ms) in [(&input, 1000), (&next, 2000), (&next, 3000)] {
        let mut buf = Buffer::from_mut_slice(bytes.clone());
        let b = buf.get_mut().unwrap();
        b.set_pts(ClockTime::from_mseconds(ms));
        b.set_dts(ClockTime::from_mseconds(ms - 100));
        h.push(buf).unwrap();
    }
    assert!(h.push_event(event::Eos::new()));
    let second = [GOP, &next].concat();
    for (bytes, ms) in [(&first, 1000), (&second, 2000), (&next, 3000)] {
        let b = take(&mut h, bytes);
        assert_eq!(b.pts(), Some(ClockTime::from_mseconds(ms)));
        assert_eq!(b.dts(), Some(ClockTime::from_mseconds(ms - 100)));
    }
}

#[test]
fn new_sequence_renegotiates_caps_and_keeps_input_timestamps() {
    let mut h = parser();
    let first = [PROGRESSIVE, GOP, INTRA, FRAME, SLICE].concat();
    let second = [INTERLACED, GOP, INTRA, TOP_FIRST, SLICE].concat();
    for (bytes, ms) in [(&first, 1000), (&second, 1200)] {
        let mut buf = Buffer::from_mut_slice(bytes.clone());
        buf.get_mut().unwrap().set_pts(ClockTime::from_mseconds(ms));
        h.push(buf).unwrap();
    }
    assert!(h.push_event(event::Eos::new()));
    for (bytes, ms) in [(&first, 1000), (&second, 1200)] {
        let buf = take(&mut h, bytes);
        assert_eq!(buf.pts(), Some(ClockTime::from_mseconds(ms)));
        assert_eq!(buf.duration(), Some(ClockTime::from_mseconds(40)));
    }
    assert!(h.try_pull().is_none());
    let mut formats = vec![];
    while let Some(ev) = h.try_pull_event() {
        if let gst::EventView::Caps(caps) = ev.view() {
            let s = caps.caps().structure(0).unwrap();
            assert_eq!(s.name(), "video/mpeg");
            assert!(s.get::<bool>("parsed").unwrap());
            assert!(!s.get::<bool>("systemstream").unwrap());
            assert_eq!(s.get::<i32>("mpegversion").unwrap(), 2);
            assert_eq!(s.get::<&str>("profile").unwrap(), "main");
            assert_eq!(s.get::<&str>("level").unwrap(), "main");
            assert_eq!(s.get::<&str>("colorimetry").unwrap(), "bt709");
            assert_eq!(
                s.get::<Fraction>("framerate").unwrap(),
                Fraction::new(25, 1)
            );
            formats.push((
                s.get::<i32>("width").unwrap(),
                s.get::<i32>("height").unwrap(),
                s.get::<Fraction>("pixel-aspect-ratio").unwrap(),
                s.get::<String>("interlace-mode").unwrap(),
            ));
        }
    }
    assert_eq!(formats.len(), 2);
    assert_eq!(
        formats[0],
        (720, 576, Fraction::new(16, 15), "progressive".into())
    );
    assert_eq!(
        formats[1],
        (352, 288, Fraction::new(12, 11), "mixed".into())
    );
}

#[test]
fn skips_junk_and_sliceless_picture_but_preserves_unknown_extension() {
    let mut h = parser();
    let unknown = &[0, 0, 1, 0xb5, 0xf3, 0x42];
    let valid = [PROGRESSIVE, GOP, INTRA, FRAME, unknown, SLICE].concat();
    push(
        &mut h,
        &[&[0x99, 0x55], PROGRESSIVE, GOP, INTRA, FRAME, &valid].concat(),
    );
    assert!(h.push_event(event::Eos::new()));
    take(&mut h, &valid);
    assert!(h.try_pull().is_none());
}

#[test]
fn flush_discards_the_pending_picture_and_scan_position() {
    let mut h = parser();
    let fresh = [PROGRESSIVE, GOP, INTRA, FRAME, SLICE].concat();
    push(
        &mut h,
        &[INTERLACED, GOP, INTRA, TOP_FIRST, SLICE, &[0, 0]].concat(),
    );
    assert!(h.try_pull().is_none());
    assert!(h.push_event(event::FlushStart::new()));
    assert!(h.push_event(event::FlushStop::new(true)));
    let segment = gst::FormattedSegment::<ClockTime>::new();
    assert!(h.push_event(event::Segment::new(&segment)));
    push(&mut h, &fresh);
    assert!(h.push_event(event::Eos::new()));
    take(&mut h, &fresh);
    assert!(h.try_pull().is_none());
}
