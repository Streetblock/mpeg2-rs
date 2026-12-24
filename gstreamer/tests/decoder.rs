//! Hand-built H.262 single-macroblock pictures, independent of an encoder.
use gst::{Buffer, BufferFlags, ClockTime, Fraction, event};
use gst_check::Harness;
use std::sync::Once;

const PICTURE: &[u8] = &[
    0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8, 0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80,
    // Address increment 1, intra type, DC differences +1, 0, 0, 0,
    // +2, -3. Each block ends immediately (Tables B.12–B.14).
    0, 0, 1, 1, 0x13, 0x34, 0xa5, 0x2a, 0xa2,
];

const PREDICTED: &[u8] = &[
    0, 0, 1, 0, 0, 0x97, 0xff, 0xfb, 0x80, 0, 0, 1, 0xb5, 0x81, 0x1f, 0xf3, 0x41, 0x80,
    // Implicit zero vector, CBP=32, first level +1, EOB. Scale 16
    // gives a residual of +3 in the top left luma block only.
    0, 0, 1, 1, 0x42, 0xd5, 0,
];

const BIDIRECTIONAL: &[u8] = &[
    0, 0, 1, 0, 0, 0x5f, 0xff, 0xfb, 0xb8, 0, 0, 1, 0xb5, 0x81, 0x11, 0x13, 0x41, 0x80,
    // Two zero motion vectors, no residual.
    0, 0, 1, 1, 0x13, 0x78,
];

fn intra(side: u8) -> Vec<u8> {
    let mut bytes = vec![
        0,
        0,
        1,
        0xb3,
        side >> 4,
        side << 4,
        side,
        0x13,
        9,
        0xc4,
        0x23,
        0x80,
    ];
    bytes.extend_from_slice(&[0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1, 0, 0]);
    bytes.extend_from_slice(PICTURE);
    bytes
}

fn decoder() -> Harness {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        gst::init().unwrap();
        gstmpeg2rs::plugin_register_static().unwrap();
    });
    let mut h = Harness::new("rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=true,colorimetry=bt709");
    h
}

fn push(h: &mut Harness, input: &[u8], ms: u64) {
    push_with_flags(h, input, ms, BufferFlags::empty());
}

fn push_with_flags(h: &mut Harness, input: &[u8], ms: u64, flags: BufferFlags) {
    let mut buf = Buffer::from_mut_slice(input.to_vec());
    let data = buf.get_mut().unwrap();
    data.set_flags(flags);
    data.set_pts(ClockTime::from_mseconds(ms));
    data.set_duration(ClockTime::from_mseconds(40));
    h.push(buf).unwrap();
}

#[test]
fn p_pictures_use_the_last_reference_even_across_a_skipped_b_picture() {
    let mut h = decoder();
    push(&mut h, &intra(16), 0);
    let intra = h.try_pull().unwrap();
    let mut next = PREDICTED.to_vec();
    next[5] = 0xd7; // temporal_reference 3
    for (ms, input, top_left) in [(80, PREDICTED, 132), (120, &next[..], 135)] {
        push_with_flags(&mut h, input, ms, BufferFlags::DELTA_UNIT);
        let out = h.try_pull().expect("expected predicted picture");
        assert_eq!(out.pts(), Some(ClockTime::from_mseconds(ms)));
        assert_eq!(out.duration(), Some(ClockTime::from_mseconds(40)));
        assert!(!out.flags().contains(BufferFlags::DELTA_UNIT));
        let pixels = out.map_readable().unwrap();
        let mut expected = intra.map_readable().unwrap().as_slice().to_vec();
        for row in expected[..128].as_chunks_mut::<16>().0 {
            row[..8].fill(top_left);
        }
        assert_eq!(pixels.as_slice(), expected);
        if ms == 80 {
            push_with_flags(&mut h, BIDIRECTIONAL, 40, BufferFlags::DELTA_UNIT);
            assert!(h.try_pull().is_none());
        }
    }
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

#[test]
fn upstream_damage_and_gaps_invalidate_prediction_until_an_intra_picture() {
    for flags in [Some(BufferFlags::CORRUPTED), Some(BufferFlags::GAP), None] {
        let mut h = decoder();
        push(&mut h, &intra(16), 0);
        assert!(h.try_pull().is_some());
        if let Some(flags) = flags {
            push_with_flags(&mut h, PREDICTED, 40, flags);
        } else {
            assert!(h.push_event(event::Gap::new(
                ClockTime::from_mseconds(40),
                ClockTime::from_mseconds(40),
            )));
        }
        push(&mut h, PREDICTED, 80);
        assert!(h.try_pull().is_none());
        push(&mut h, PICTURE, 120);
        push(&mut h, PREDICTED, 160);
        for ms in [120, 160] {
            assert_eq!(
                h.try_pull().unwrap().pts(),
                Some(ClockTime::from_mseconds(ms))
            );
        }
    }
}

#[test]
fn picture_timing_and_visible_planes_follow_sequence_changes() {
    let mut h = decoder();
    for (side, ms) in [(16, 1000), (10, 1040)] {
        push(&mut h, &intra(side), ms);
        let mut info = None;
        while let Some(ev) = h.try_pull_event() {
            if let gst::EventView::Caps(caps) = ev.view() {
                info = Some(gst_video::VideoInfo::from_caps(caps.caps()).unwrap());
            }
        }
        let info = info.expect("missing new raw caps");
        assert_eq!(info.format(), gst_video::VideoFormat::I420);
        assert_eq!(
            (info.width(), info.height()),
            (u32::from(side), u32::from(side))
        );
        assert_eq!(info.fps(), Fraction::new(25, 1));
        assert_eq!(info.par(), Fraction::new(1, 1));
        assert_eq!(info.colorimetry().to_string(), "bt709");
        assert_eq!(info.chroma_site(), gst_video::VideoChromaSite::MPEG2);
        let out = h.try_pull().expect("missing decoded picture");
        assert_eq!(out.pts(), Some(ClockTime::from_mseconds(ms)));
        assert_eq!(out.duration(), Some(ClockTime::from_mseconds(40)));
        let pixels = out.map_readable().unwrap();
        // Width 10 forces GstVideoInfo and the decoder to have different strides.
        for (i, sample) in [129, 130, 125].into_iter().enumerate() {
            let width = if i == 0 { side } else { side / 2 } as usize;
            for y in 0..width {
                let start = info.offset()[i] + y * info.stride()[i] as usize;
                assert_eq!(&pixels[start..start + width], vec![sample; width]);
            }
        }
    }
}

#[test]
fn repeated_intra_uses_the_previous_sequence_until_discontinuity() {
    let mut h = decoder();
    push(&mut h, &intra(16), 0);
    assert!(h.try_pull().is_some());
    push(&mut h, PICTURE, 40);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(40))
    );
    push_with_flags(&mut h, PREDICTED, 80, BufferFlags::DISCONT);
    push(&mut h, PICTURE, 100);
    assert!(h.try_pull().is_none());
    push(&mut h, &intra(16), 120);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(120))
    );
}

#[test]
fn damaged_pictures_break_prediction_and_flush_forgets_headers() {
    let mut h = decoder();
    push(&mut h, &intra(16), 0);
    assert!(h.try_pull().is_some());
    push(&mut h, &PREDICTED[..PREDICTED.len() - 1], 40);
    push(&mut h, PREDICTED, 80);
    assert!(h.try_pull().is_none());
    push(&mut h, &intra(16), 120);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(120))
    );
    assert!(h.push_event(event::FlushStart::new()));
    assert!(h.push_event(event::FlushStop::new(true)));
    assert!(h.push_event(event::Segment::new(
        &gst::FormattedSegment::<ClockTime>::new()
    )));
    push(&mut h, PREDICTED, 160);
    push(&mut h, PICTURE, 180);
    assert!(h.try_pull().is_none());
    push(&mut h, &intra(16), 200);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(200))
    );
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}
