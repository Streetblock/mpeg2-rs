//! Hand-built ISO/IEC 11172-2 streams. No files or external codecs needed.
use gst::{Buffer, BufferFlags, ClockTime, Fraction, event};
use gst_check::Harness;
use gst_video::{VideoChromaSite, VideoFormat, VideoInfo, prelude::*};
use std::sync::Once;

#[path = "../../tests/pictures/mpeg1.rs"]
mod mpeg1;
use mpeg1::{D_ONLY, END, HEADER, IPB, SPACING, stream};

const CAPS: &str = "video/mpeg,mpegversion=1,systemstream=false,parsed=false";

fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        gst::init().unwrap();
        gstmpeg2rs::plugin_register_static().unwrap();
    });
}

fn push(h: &mut Harness, input: &[u8], ms: u64) {
    let mut buffer = Buffer::from_mut_slice(input.to_vec());
    let data = buffer.get_mut().unwrap();
    data.set_pts(ClockTime::from_mseconds(ms));
    data.set_duration(ClockTime::from_mseconds(40));
    h.push(buffer).unwrap();
}

fn check_pixels(buf: &Buffer, levels: [u8; 3]) {
    let map = buf.map_readable().unwrap();
    assert_eq!(map.len(), 16 * 16 + 2 * 8 * 8);
    for (plane, level) in [&map[..256], &map[256..320], &map[320..]]
        .into_iter()
        .zip(levels)
    {
        assert!(plane.iter().all(|&pixel| pixel == level));
    }
    assert_eq!(buf.duration(), Some(ClockTime::from_mseconds(40)));
    assert!(!buf.flags().contains(BufferFlags::DELTA_UNIT));
}

#[test]
fn parser_marks_d_pictures_as_sync_points_and_applies_pel_aspect_ratio() {
    init();
    let mut h = Harness::new("rsmpeg2videoparse");
    h.set_src_caps_str(CAPS);
    let mut input = stream(&D_ONLY);
    input[7] = 0xc3; // MPEG-1 pel height / width = 1.0950, 25 Hz.
    for &byte in &input {
        h.push(Buffer::from_mut_slice(vec![byte])).unwrap();
    }
    assert!(h.push_event(event::Eos::new()));
    let (a, b) = input.split_at(HEADER + SPACING);
    for bytes in [a, b] {
        let buffer = h.try_pull().unwrap();
        assert_eq!(buffer.map_readable().unwrap().as_slice(), bytes);
        assert!(buffer.flags().contains(BufferFlags::MARKER));
        assert!(!buffer.flags().contains(BufferFlags::DELTA_UNIT));
    }
    assert!(h.try_pull().is_none());
    let caps = h.sinkpad().unwrap().current_caps().unwrap();
    let s = caps.structure(0).unwrap();
    assert_eq!(s.get::<i32>("mpegversion").unwrap(), 1);
    assert!(s.get::<bool>("parsed").unwrap());
    assert_eq!(s.get::<&str>("interlace-mode").unwrap(), "progressive");
    assert!(!s.has_field("profile") && !s.has_field("level"));
    assert_eq!(
        s.get::<Fraction>("pixel-aspect-ratio").unwrap(),
        Fraction::new(200, 219)
    );
}

#[test]
fn pipeline_preserves_mpeg1_samples_presentation_order_and_chroma_location() {
    init();
    for probe in [&IPB, &D_ONLY] {
        let mut h = Harness::new_parse("rsmpeg2videoparse ! rsmpeg2videodec");
        h.set_src_caps_str(CAPS);
        let mut input = stream(probe);
        input[7] = 0xc3;
        let mut start = 0;
        for i in 0..probe.pictures.len() {
            let time = probe
                .expected
                .iter()
                .position(|&(coded, _, _)| coded == i)
                .unwrap();
            let end = HEADER
                + (i + 1) * SPACING
                + if i + 1 == probe.pictures.len() {
                    END.len()
                } else {
                    0
                };
            push(&mut h, &input[start..end], 1000 + time as u64 * 40);
            start = end;
        }
        assert!(h.push_event(event::Eos::new()));
        for (i, &(_, _, levels)) in probe.expected.iter().enumerate() {
            let buf = h
                .try_pull()
                .unwrap_or_else(|| panic!("{} frame {i}", probe.name));
            assert_eq!(
                buf.pts(),
                Some(ClockTime::from_mseconds(1000 + i as u64 * 40))
            );
            check_pixels(&buf, levels);
        }
        assert!(h.try_pull().is_none());
        let caps = h.sinkpad().unwrap().current_caps().unwrap();
        let info = VideoInfo::from_caps(&caps).unwrap();
        assert_eq!((info.width(), info.height()), (16, 16));
        assert_eq!(info.format(), VideoFormat::I420);
        assert_eq!(info.par(), Fraction::new(200, 219));
        assert_eq!(info.chroma_site(), VideoChromaSite::JPEG);
    }
}

#[test]
fn sequence_end_or_new_d_sequence_releases_the_old_anchor_without_delay() {
    init();
    for ended in [false, true] {
        check_d_transition(ended);
    }
}

fn check_d_transition(ended: bool) {
    let mut h = Harness::new("rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=1,systemstream=false,parsed=true");
    let dec = h
        .element()
        .unwrap()
        .downcast::<gst_video::VideoDecoder>()
        .unwrap();
    let mut anchor = stream(&IPB)[..HEADER + SPACING].to_vec();
    if ended {
        anchor.extend_from_slice(END);
    }
    push(&mut h, &anchor, 0);
    if ended {
        let out = h.try_pull().unwrap();
        assert_eq!(out.pts(), Some(ClockTime::ZERO));
        check_pixels(&out, [129, 130, 125]);
    }
    assert!(h.try_pull().is_none());
    let sequence = stream(&D_ONLY);
    let (a, b) = sequence.split_at(HEADER + SPACING);
    push(&mut h, a, 40);
    let expected: &[u64] = if ended { &[40] } else { &[0, 40] };
    for &time in expected {
        let buf = h.try_pull().unwrap();
        assert_eq!(buf.pts(), Some(ClockTime::from_mseconds(time)));
        check_pixels(&buf, [129, 130, 125]);
    }
    assert!(h.try_pull().is_none());
    assert_eq!(dec.latency(), (ClockTime::ZERO, Some(ClockTime::ZERO)));
    assert!(dec.frames().is_empty());
    push(&mut h, b, 80);
    check_pixels(&h.try_pull().unwrap(), [128; 3]);
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

#[test]
fn bad_d_block_marker_drops_one_picture_and_keeps_the_sequence() {
    init();
    let mut h = Harness::new("rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=1,systemstream=false,parsed=true");
    let mut bytes = stream(&D_ONLY);
    // Clear the last marker after the six DC values. The next picture
    // has no sequence header and needs no prediction from the bad one.
    bytes[HEADER + D_ONLY.pictures[0].len() - 1] &= !0x08;
    let (a, b) = bytes.split_at(HEADER + SPACING);
    push(&mut h, a, 0);
    assert!(h.try_pull().is_none());
    push(&mut h, b, 40);
    let frame = h.try_pull().unwrap();
    assert_eq!(frame.pts(), Some(ClockTime::from_mseconds(40)));
    check_pixels(&frame, [128; 3]);
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

#[allow(dead_code)]
#[path = "../../tests/pictures/mod.rs"]
mod pictures;

#[test]
fn switching_versions_drains_each_sequence_and_renegotiates_chroma() {
    init();
    let mut h = Harness::new_parse("rsmpeg2videoparse ! rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let mut mpeg2 = pictures::sample();
    mpeg2.extend_from_slice(END);
    push(&mut h, &mpeg2, 0);
    push(&mut h, &stream(&D_ONLY), 40);
    push(&mut h, &mpeg2, 120);
    assert!(h.push_event(event::Eos::new()));
    let mut sites = vec![];
    while let Some(event) = h.try_pull_event() {
        if let gst::EventView::Caps(caps) = event.view() {
            // Check the actual caps as well as a downstream consumer's interpretation.
            let raw = caps.caps().structure(0).unwrap();
            assert_eq!(raw.get::<&str>("colorimetry").unwrap(), "bt601");
            let site = VideoInfo::from_caps(caps.caps()).unwrap().chroma_site();
            assert_eq!(raw.get::<&str>("chroma-site").unwrap(), site.to_string());
            sites.push(site);
        }
    }
    use VideoChromaSite as Site;
    assert_eq!(sites, [Site::MPEG2, Site::JPEG, Site::MPEG2]);
    for time in [0, 40, 80, 120] {
        let out = h.try_pull().unwrap();
        assert_eq!(out.pts(), Some(ClockTime::from_mseconds(time)));
        check_pixels(
            &out,
            if time == 80 {
                [128; 3]
            } else {
                [129, 130, 125]
            },
        );
    }
    assert!(h.try_pull().is_none());
}
