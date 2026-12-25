//! Hand-built H.262 pictures, independent of an encoder.
use gst::{Buffer, BufferFlags, ClockTime, Fraction, event};
use gst_check::Harness;
use gst_video::{VideoBufferFlags as Flags, prelude::*};
use std::sync::Once;

mod dynamic;
#[path = "../../tests/pictures/refresh.rs"]
mod refresh;

const DECODER_CAPS: &str =
    "video/mpeg,mpegversion=2,systemstream=false,parsed=true,colorimetry=bt709";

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

fn low_delay(side: u8) -> Vec<u8> {
    let mut unit = intra(side);
    unit[21] |= 0x80; // low_delay in sequence_extension()
    unit
}

fn instance(h: &Harness) -> gst_video::VideoDecoder {
    h.element().unwrap().downcast().unwrap()
}

fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        gst::init().unwrap();
        gstmpeg2rs::plugin_register_static().unwrap();
    });
}

fn decoder() -> Harness {
    init();
    let mut h = Harness::new("rsmpeg2videodec");
    h.set_src_caps_str(DECODER_CAPS);
    h
}

fn push(h: &mut Harness, input: &[u8], ms: u64) {
    push_with_flags(h, input, ms, BufferFlags::empty());
}

fn push_with_flags(h: &mut Harness, input: &[u8], ms: u64, flags: BufferFlags) {
    push_timed(h, input, ms, 40, flags);
}

fn push_timed(h: &mut Harness, input: &[u8], ms: u64, duration: u64, flags: BufferFlags) {
    let mut buf = Buffer::from_mut_slice(input.to_vec());
    let data = buf.get_mut().unwrap();
    data.set_flags(flags);
    data.set_pts(ClockTime::from_mseconds(ms));
    data.set_duration(ClockTime::from_mseconds(duration));
    h.push(buf).unwrap();
}

fn pull(h: &mut Harness, ms: u64) -> Buffer {
    let out = h
        .try_pull()
        .unwrap_or_else(|| panic!("missing picture at {ms} ms"));
    assert_eq!(out.pts(), Some(ClockTime::from_mseconds(ms)));
    assert_eq!(out.duration(), Some(ClockTime::from_mseconds(40)));
    assert!(!out.flags().contains(BufferFlags::DELTA_UNIT));
    out
}

#[test]
fn presentation_uses_each_frames_own_pts_and_drains_the_last_reference_once() {
    let mut h = decoder();
    let dec = instance(&h);
    push(&mut h, &intra(16), 0);
    assert!(h.try_pull().is_none());
    assert_eq!(dec.frames().len(), 1);
    push_with_flags(&mut h, PREDICTED, 80, BufferFlags::DELTA_UNIT);
    let anchor = pull(&mut h, 0);
    let period = ClockTime::from_mseconds(40);
    assert_eq!(dec.latency(), (period, Some(period)));

    let mut next = PREDICTED.to_vec();
    next[5] = 0xd7; // temporal_reference 3
    for (input, pts, ms, top_left) in [
        (Some(BIDIRECTIONAL), 40, 40, 131), // rounded average of 129 and 132
        (Some(&next[..]), 120, 80, 132),
        (None, 0, 120, 135),
    ] {
        if let Some(input) = input {
            push_with_flags(&mut h, input, pts, BufferFlags::DELTA_UNIT);
            assert_eq!(dec.frames().len(), 1);
        } else {
            assert!(h.push_event(event::Eos::new()));
            assert!(dec.frames().is_empty());
        }
        let out = pull(&mut h, ms);
        let mut expected = anchor.map_readable().unwrap().as_slice().to_vec();
        for row in expected[..128].as_chunks_mut::<16>().0 {
            row[..8].fill(top_left);
        }
        assert_eq!(out.map_readable().unwrap().as_slice(), expected);
        assert!(h.try_pull().is_none());
    }
}

#[test]
fn playback_ignores_guessed_upstream_par_for_reserved_codes_only() {
    let mut strict = decoder();
    let mut playback = Harness::new_parse("rsmpeg2videodec allow-reserved-aspect-ratio=true");
    playback.set_src_caps_str(
        "video/mpeg,mpegversion=2,parsed=true,systemstream=false,pixel-aspect-ratio=10000/9157",
    );
    for (i, code) in [2, 8, 15, 0, 3].into_iter().enumerate() {
        let mut unit = low_delay(16);
        unit[7] = code << 4 | 3;
        let ms = i as u64 * 40;
        push(&mut strict, &unit, ms);
        push(&mut playback, &unit, ms);
        if matches!(code, 2 | 3) {
            pull(&mut strict, ms);
        }
        assert!(strict.try_pull().is_none());
        if code != 0 {
            assert_eq!(pull(&mut playback, ms).map_readable().unwrap()[0], 129);
            let caps = playback.sinkpad().unwrap().current_caps().unwrap();
            let par = gst_video::VideoInfo::from_caps(&caps).unwrap().par();
            assert_eq!(
                par,
                match code {
                    2 => Fraction::new(4, 3),
                    3 => Fraction::new(16, 9),
                    _ => Fraction::new(1, 1),
                }
            );
        }
        assert!(playback.try_pull().is_none());
    }
}

#[test]
fn playback_is_opt_in_at_both_stages_and_keeps_reordered_pictures() {
    init();
    let mut h = Harness::new_parse(
        "rsmpeg2videoparse allow-reserved-aspect-ratio=true ! \
         rsmpeg2videodec allow-reserved-aspect-ratio=true",
    );
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let mut key = intra(16);
    key[7] = 0x83;
    push(&mut h, &key, 0);
    push(&mut h, PREDICTED, 80);
    let last = [BIDIRECTIONAL, &[0, 0, 1, 0xb7, 0]].concat();
    push(&mut h, &last, 40);
    assert!(h.push_event(event::Eos::new()));
    for (ms, luma) in [(0, 129), (40, 131), (80, 132)] {
        assert_eq!(pull(&mut h, ms).map_readable().unwrap()[0], luma);
    }
    assert!(h.try_pull().is_none());
}

#[test]
fn zero_padding_after_sequence_end_preserves_the_final_b_picture() {
    for padding in [0, 1, 3, 128] {
        let mut h = decoder();
        push(&mut h, &intra(16), 0);
        push(&mut h, PREDICTED, 80);
        let mut last = BIDIRECTIONAL.to_vec();
        last.extend([0, 0, 1, 0xb7]);
        last.resize(last.len() + padding, 0);
        push(&mut h, &last, 40);
        // A live input may pause indefinitely after sequence_end_code.
        // Both pictures must be available before a separate transport EOS.
        for (ms, luma) in [(0, 129), (40, 131), (80, 132)] {
            assert_eq!(pull(&mut h, ms).map_readable().unwrap()[0], luma);
        }
        assert!(h.push_event(event::Eos::new()));
        assert!(h.try_pull().is_none());
        assert!(instance(&h).frames().is_empty());
    }
}

#[test]
fn nonzero_data_or_a_partial_prefix_after_sequence_end_still_drops_the_picture() {
    for tail in [&[7][..], &[0, 7, 0], &[0, 0, 1], &[0, 0, 1, 0]] {
        let mut h = decoder();
        let mut coded = low_delay(16);
        coded.extend([0, 0, 1, 0xb7]);
        coded.extend_from_slice(tail);
        push(&mut h, &coded, 0);
        assert!(h.try_pull().is_none(), "{tail:?}");
        assert!(instance(&h).frames().is_empty());
    }
}

#[test]
#[ignore = "requires GStreamer's mpegvideoparse"]
fn stock_parser_can_include_zero_padding_in_the_last_picture_buffer() {
    init();
    let mut h = Harness::new_parse("mpegvideoparse ! rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let mut stream = intra(16);
    stream.extend_from_slice(PREDICTED);
    stream.extend_from_slice(BIDIRECTIONAL);
    stream.extend([0, 0, 1, 0xb7, 0]);
    h.push(Buffer::from_mut_slice(stream)).unwrap();
    assert!(h.push_event(event::Eos::new()));
    for luma in [129, 131, 132] {
        let out = h.try_pull().expect("missing decoded picture");
        assert_eq!(out.map_readable().unwrap()[0], luma);
    }
    assert!(h.try_pull().is_none());
}

#[test]
fn low_delay_frames_are_immediate_and_never_queued_again_at_eos() {
    let mut h = decoder();
    let dec = instance(&h);
    push(&mut h, &low_delay(16), 0);
    pull(&mut h, 0);
    push(&mut h, PREDICTED, 40);
    pull(&mut h, 40);
    assert!(dec.frames().is_empty());
    assert_eq!(dec.latency(), (ClockTime::ZERO, Some(ClockTime::ZERO)));
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

#[test]
fn low_delay_switch_without_new_caps_updates_latency_and_drains_in_order() {
    let mut h = decoder();
    let dec = instance(&h);
    let period = ClockTime::from_mseconds(40);
    let zero = ClockTime::ZERO;
    push(&mut h, &intra(16), 0);
    assert_eq!(dec.latency(), (period, Some(period)));
    push(&mut h, &low_delay(16), 40);
    pull(&mut h, 0);
    pull(&mut h, 40);
    assert!(dec.frames().is_empty());
    assert_eq!(dec.latency(), (zero, Some(zero)));
    push(&mut h, PREDICTED, 80);
    pull(&mut h, 80);
    push(&mut h, &intra(16), 120);
    assert!(h.try_pull().is_none());
    assert_eq!(dec.latency(), (period, Some(period)));
    assert!(h.push_event(event::Eos::new()));
    pull(&mut h, 120);
    assert!(dec.frames().is_empty());
}

#[test]
fn flush_and_discontinuity_discard_the_queued_anchor_and_headers() {
    for flush in [true, false] {
        let mut h = decoder();
        let dec = instance(&h);
        push(&mut h, &intra(16), 0);
        assert_eq!(dec.frames().len(), 1);
        if flush {
            assert!(h.push_event(event::FlushStart::new()));
            assert!(h.push_event(event::FlushStop::new(true)));
            assert!(h.push_event(event::Segment::new(
                &gst::FormattedSegment::<ClockTime>::new()
            )));
            push(&mut h, PREDICTED, 40);
        } else {
            push_with_flags(&mut h, PREDICTED, 40, BufferFlags::DISCONT);
        }
        assert!(dec.frames().is_empty());
        assert!(h.try_pull().is_none());
        push(&mut h, &intra(16), 80);
        assert!(h.push_event(event::Eos::new()));
        pull(&mut h, 80);
        assert!(h.try_pull().is_none());
        assert!(dec.frames().is_empty());
    }
}

#[test]
fn damaged_b_picture_does_not_replace_or_release_the_reference_early() {
    let mut h = decoder();
    let mut future = PREDICTED.to_vec();
    future[5] = 0xd7; // temporal_reference 3
    push(&mut h, &intra(16), 0);
    push(&mut h, &future, 120);
    pull(&mut h, 0);
    // Keep the headers and truncate only the macroblock in the first B.
    push(&mut h, &BIDIRECTIONAL[..BIDIRECTIONAL.len() - 1], 40);
    assert!(h.try_pull().is_none());
    let mut second = BIDIRECTIONAL.to_vec();
    second[5] = 0x9f; // temporal_reference 2
    push(&mut h, &second, 80);
    // Recover both anchors to reconstruct the next B, then use the newer
    // anchor for a P-picture without predicting from either B.
    assert_eq!(pull(&mut h, 80).map_readable().unwrap()[0], 131);
    let mut next = PREDICTED.to_vec();
    next[4] = 1;
    next[5] = 0x17; // temporal_reference 4
    push(&mut h, &next, 160);
    assert_eq!(pull(&mut h, 120).map_readable().unwrap()[0], 132);
    assert!(h.push_event(event::Eos::new()));
    assert_eq!(pull(&mut h, 160).map_readable().unwrap()[0], 135);
    assert!(instance(&h).frames().is_empty());
}

#[test]
fn gradual_refresh_after_random_access_matches_continuous_playback() {
    let mut continuous = decoder();
    push(&mut continuous, &refresh::key(), 0);
    push(&mut continuous, &refresh::left(1), 40);
    pull(&mut continuous, 0);
    push(&mut continuous, &refresh::right(2), 80);
    pull(&mut continuous, 40);
    assert!(continuous.push_event(event::Eos::new()));
    let expected = pull(&mut continuous, 80);

    let mut h = decoder();
    let dec = instance(&h);
    let first = [refresh::sequence(), refresh::left(1)].concat();
    push_with_flags(&mut h, &first, 40, BufferFlags::DELTA_UNIT);
    assert!(dec.frames().is_empty());
    assert!(h.try_pull().is_none());
    push_with_flags(&mut h, &refresh::right(2), 80, BufferFlags::DELTA_UNIT);
    assert_eq!(dec.frames().len(), 1);
    assert!(h.try_pull().is_none());
    push_with_flags(&mut h, &refresh::copy(3), 120, BufferFlags::DELTA_UNIT);
    for ms in [80, 120] {
        if ms == 120 {
            assert!(h.push_event(event::Eos::new()));
        }
        let frame = pull(&mut h, ms);
        assert_eq!(
            frame.map_readable().unwrap().as_slice(),
            expected.map_readable().unwrap().as_slice()
        );
        assert!(h.try_pull().is_none());
    }
    assert!(dec.frames().is_empty());
}

#[test]
fn gradual_refresh_in_low_delay_pipeline_outputs_only_the_first_complete_picture() {
    init();
    let mut h = Harness::new_parse("rsmpeg2videoparse ! rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let mut start = refresh::sequence();
    start[21] |= 0x80; // low_delay
    start.extend(refresh::left(0));
    push(&mut h, &start, 1000);
    let mut last = refresh::right(1);
    last.extend([0, 0, 1, 0xb7]);
    push(&mut h, &last, 1040);
    // The sequence end completes the parser's second unit before EOS.
    let output = pull(&mut h, 1040);
    let data = output.map_readable().unwrap();
    assert_eq!((data[0], data[16]), (129, 130));
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

fn signal_loss(h: &mut Harness, input: &[u8], ms: u64, flags: Option<BufferFlags>) {
    if let Some(flags) = flags {
        push_with_flags(h, input, ms, flags);
    } else {
        assert!(h.push_event(event::Gap::new(
            ClockTime::from_mseconds(ms),
            ClockTime::from_mseconds(40),
        )));
    }
}

#[test]
fn gradual_refresh_after_loss_never_combines_halves_across_a_second_gap() {
    for flags in [Some(BufferFlags::CORRUPTED), Some(BufferFlags::GAP), None] {
        let mut h = decoder();
        let dec = instance(&h);
        push(&mut h, &refresh::key(), 0);
        signal_loss(&mut h, &refresh::copy(1), 40, flags);
        pull(&mut h, 0);
        push(&mut h, &refresh::left(2), 80);
        assert!(h.try_pull().is_none());
        assert!(dec.frames().is_empty());
        signal_loss(&mut h, &refresh::copy(3), 120, flags);
        push(&mut h, &refresh::right(4), 160);
        assert!(h.try_pull().is_none());
        assert!(dec.frames().is_empty());
        push(&mut h, &refresh::left(5), 200);
        assert!(h.push_event(event::Eos::new()));
        let frame = pull(&mut h, 200);
        let data = frame.map_readable().unwrap();
        assert_eq!((data[0], data[16]), (129, 130));
        assert!(dec.frames().is_empty());
        assert!(h.try_pull().is_none());
    }
}

#[test]
fn gradual_refresh_starts_over_on_flush_stream_change_or_discontinuity() {
    for reset in ["flush", "stream", "discont"] {
        let mut h = decoder();
        let dec = instance(&h);
        push(
            &mut h,
            &[refresh::sequence(), refresh::left(1)].concat(),
            40,
        );
        let next = [refresh::sequence(), refresh::right(2)].concat();
        match reset {
            "flush" => {
                assert!(h.push_event(event::FlushStart::new()));
                assert!(h.push_event(event::FlushStop::new(true)));
                assert!(h.push_event(event::Segment::new(
                    &gst::FormattedSegment::<ClockTime>::new()
                )));
                push(&mut h, &next, 80);
            }
            "stream" => {
                assert!(h.push_event(event::StreamStart::new("new-refresh")));
                h.set_src_caps_str(DECODER_CAPS);
                push(&mut h, &next, 80);
            }
            "discont" => push_with_flags(&mut h, &next, 80, BufferFlags::DISCONT),
            _ => unreachable!(),
        }
        assert!(dec.frames().is_empty(), "{reset}");
        assert!(h.try_pull().is_none(), "{reset}");
        push(&mut h, &refresh::left(3), 120);
        assert!(h.push_event(event::Eos::new()));
        pull(&mut h, 120);
        assert!(dec.frames().is_empty(), "{reset}");
        assert!(h.try_pull().is_none(), "{reset}");
    }
}

#[test]
fn upstream_damage_and_gaps_invalidate_unrefreshed_prediction() {
    for flags in [Some(BufferFlags::CORRUPTED), Some(BufferFlags::GAP), None] {
        let mut h = decoder();
        push(&mut h, &intra(16), 0);
        assert!(h.try_pull().is_none());
        signal_loss(&mut h, PREDICTED, 40, flags);
        pull(&mut h, 0);
        push(&mut h, PREDICTED, 80);
        assert!(h.try_pull().is_none());
        push(&mut h, PICTURE, 120);
        push(&mut h, PREDICTED, 160);
        assert!(h.push_event(event::Eos::new()));
        for ms in [120, 160] {
            assert_eq!(
                h.try_pull().unwrap().pts(),
                Some(ClockTime::from_mseconds(ms))
            );
        }
    }
}

#[test]
fn raw_caps_prefer_sequence_color_and_keep_input_color_for_unusable_matrices() {
    for (matrix, expected) in [(6, "bt601"), (2, "bt709"), (0, "bt709")] {
        let mut h = decoder(); // Upstream signals BT.709.
        let mut key = low_delay(16);
        // H.262 §6.2.2.4. A 16 × 16 display with SMPTE 170M primaries
        // and transfer. An unspecified or RGB matrix cannot describe I420.
        key.splice(
            22..22,
            [0, 0, 1, 0xb5, 0x23, 6, 6, matrix, 0, 0x42, 0, 0x80],
        );
        push(&mut h, &key, 0);
        let caps = h.sinkpad().unwrap().current_caps().unwrap();
        let raw = caps.structure(0).unwrap();
        assert_eq!(raw.get::<&str>("colorimetry").unwrap(), expected);
        assert_eq!(raw.get::<&str>("chroma-site").unwrap(), "mpeg2");
    }
}

#[test]
fn picture_timing_and_visible_planes_follow_sequence_changes() {
    let mut h = decoder();
    for (side, ms) in [(16, 1000), (10, 1040)] {
        push(&mut h, &low_delay(side), ms);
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
    push(&mut h, &low_delay(16), 0);
    assert!(h.try_pull().is_some());
    push(&mut h, PICTURE, 40);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(40))
    );
    push_with_flags(&mut h, PREDICTED, 80, BufferFlags::DISCONT);
    push(&mut h, PICTURE, 100);
    assert!(h.try_pull().is_none());
    push(&mut h, &low_delay(16), 120);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(120))
    );
}

#[test]
fn damaged_pictures_break_prediction_and_flush_forgets_headers() {
    let mut h = decoder();
    push(&mut h, &low_delay(16), 0);
    assert!(h.try_pull().is_some());
    push(&mut h, &PREDICTED[..PREDICTED.len() - 1], 40);
    push(&mut h, PREDICTED, 80);
    assert!(h.try_pull().is_none());
    push(&mut h, &low_delay(16), 120);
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
    push(&mut h, &low_delay(16), 200);
    assert_eq!(
        h.try_pull().unwrap().pts(),
        Some(ClockTime::from_mseconds(200))
    );
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
}

#[test]
fn damaged_reference_cannot_suppress_an_earlier_delayed_picture() {
    let mut h = decoder();
    push(&mut h, &intra(16), 0);
    push(&mut h, &PREDICTED[..PREDICTED.len() - 1], 40);
    push(&mut h, PREDICTED, 80);
    push(&mut h, &intra(16), 120);
    pull(&mut h, 0);
    assert!(h.push_event(event::Eos::new()));
    pull(&mut h, 120);
    assert!(h.try_pull().is_none());
    assert!(instance(&h).frames().is_empty());
}

#[test]
fn caps_change_drains_old_image_before_new_output_negotiation() {
    let mut h = decoder();
    push(&mut h, &intra(16), 0);
    h.set_src_caps_str(
        "video/mpeg,mpegversion=2,systemstream=false,parsed=true,width=32,height=32,framerate=25/1",
    );
    assert_eq!(pull(&mut h, 0).size(), 16 * 16 * 3 / 2);
    assert!(instance(&h).frames().is_empty());
    push(&mut h, &intra(10), 40);
    assert!(h.push_event(event::Eos::new()));
    // GstVideoInfo pads the width to 12 and each chroma stride to 8.
    assert_eq!(pull(&mut h, 40).size(), 12 * 10 + 2 * 8 * 5);
    assert!(h.try_pull().is_none());
}

// H.262 §6.3.10. One field has one macroblock, making a 16 × 32 pair.
// The top and bottom luma DC differences have opposite signs.
fn field(top: bool) -> Vec<u8> {
    let mut pic = PICTURE.to_vec();
    pic[14] = if top { 0xf1 } else { 0xf2 };
    pic[15..17].fill(0);
    if !top {
        pic[22] ^= 0x20;
    }
    pic
}

fn start_fields(top: bool, low_delay: bool) -> Vec<u8> {
    let mut seq = intra(16);
    seq.truncate(22);
    seq[6] = 32;
    seq[17] = 0x82; // progressive_sequence = 0
    if low_delay {
        seq[21] |= 0x80;
    }
    seq.extend(field(top));
    seq
}

fn check_pair(h: &mut Harness, ms: u64, top_first: bool) {
    let out = pull(h, ms);
    let flags = out.video_flags();
    assert!(flags.contains(Flags::INTERLACED));
    assert_eq!(flags.contains(Flags::TFF), top_first);
    assert!(!flags.intersects(Flags::ONEFIELD | Flags::RFF));
    let samples = out.map_readable().unwrap();
    assert_eq!(samples.size(), 16 * 32 * 3 / 2);
    for (row, pixels) in samples[..16 * 32].as_chunks::<16>().0.iter().enumerate() {
        assert_eq!(*pixels, [if row % 2 == 0 { 129 } else { 127 }; 16]);
    }
}

#[test]
fn field_pairs_keep_first_pts_and_release_both_input_frames() {
    for top in [true, false] {
        for low_delay in [true, false] {
            let mut h = decoder();
            let dec = instance(&h);
            push_timed(
                &mut h,
                &start_fields(top, low_delay),
                100,
                20,
                BufferFlags::empty(),
            );
            assert!(h.try_pull().is_none());
            assert_eq!(dec.frames().len(), 1);
            push_timed(&mut h, &field(!top), 120, 20, BufferFlags::empty());
            if !low_delay {
                assert!(h.try_pull().is_none());
                assert_eq!(dec.frames().len(), 1);
                assert!(h.push_event(event::Eos::new()));
            }
            check_pair(&mut h, 100, top);
            assert!(dec.frames().is_empty());
            assert!(h.try_pull().is_none());
        }
    }
}

#[test]
fn paired_b_picture_keeps_the_delayed_anchor_and_its_own_timing() {
    let mut h = decoder();
    let dec = instance(&h);
    for (pts, top) in [(0, true), (20, false), (80, false), (100, true)] {
        let mut unit = if pts == 0 {
            start_fields(top, false)
        } else {
            field(top)
        };
        if pts >= 80 {
            unit[5] |= 0x80; // temporal_reference 2
        }
        push_timed(&mut h, &unit, pts, 20, BufferFlags::empty());
        if pts == 80 {
            assert_eq!(dec.frames().len(), 2);
            assert!(h.try_pull().is_none());
        }
    }
    check_pair(&mut h, 0, true);
    for (pts, structure) in [(40, 1), (60, 2)] {
        let mut unit = BIDIRECTIONAL[..18].to_vec();
        unit[15] = 0x10 | structure;
        unit[16..18].fill(0);
        // Intra macroblock (00011 in Table B.4), same DC values as PICTURE.
        unit.extend([0, 0, 1, 1, 0x12, 0x33, 0x4a, 0x52, 0xaa, 0x20]);
        push_timed(&mut h, &unit, pts, 20, BufferFlags::DELTA_UNIT);
    }
    let b = pull(&mut h, 40);
    assert!(b.video_flags().contains(Flags::INTERLACED | Flags::TFF));
    assert_eq!(dec.frames().len(), 1);
    assert!(h.push_event(event::Eos::new()));
    check_pair(&mut h, 80, false);
    assert!(dec.frames().is_empty());
}

#[test]
fn partial_field_is_released_on_loss_drain_flush_and_sequence_change() {
    for case in ["flush", "truncated", "gap", "end", "switch", "discont"] {
        let mut h = decoder();
        let dec = instance(&h);
        push(&mut h, &start_fields(false, false), 0);
        assert_eq!(dec.frames().len(), 1);
        match case {
            "flush" => {
                assert!(h.push_event(event::FlushStart::new()));
                assert!(h.push_event(event::FlushStop::new(true)));
                assert!(h.push_event(event::Segment::new(
                    &gst::FormattedSegment::<ClockTime>::new()
                )));
            }
            "truncated" => push(&mut h, &field(true)[..23], 20),
            "gap" => push_with_flags(&mut h, &field(true), 20, BufferFlags::GAP),
            "end" => assert!(h.push_event(event::Eos::new())),
            "switch" => {
                push(&mut h, &low_delay(16), 40);
                assert_eq!(pull(&mut h, 40).size(), 16 * 16 * 3 / 2);
            }
            "discont" => push_with_flags(&mut h, &field(true), 20, BufferFlags::DISCONT),
            _ => unreachable!(),
        }
        assert!(dec.frames().is_empty(), "{case}");
        assert!(h.try_pull().is_none(), "{case}");
    }
}

#[test]
fn one_buffer_can_hold_a_field_pair_but_never_two_frames() {
    for top in [true, false] {
        let mut h = decoder();
        let dec = instance(&h);
        let mut pair = Buffer::from_mut_slice([start_fields(top, false), field(!top)].concat());
        pair.get_mut()
            .unwrap()
            .set_pts(ClockTime::from_mseconds(100));
        h.push(pair).unwrap(); // no explicit duration
        assert_eq!(dec.frames().len(), 1);
        for bad in [
            [field(top), field(top)].concat(),
            [intra(16), PICTURE.to_vec()].concat(),
            [start_fields(!top, false), field(top), field(!top)].concat(),
        ] {
            push(&mut h, &bad, 140);
            assert_eq!(dec.frames().len(), 1);
            assert!(h.try_pull().is_none());
        }
        assert!(h.push_event(event::Eos::new()));
        check_pair(&mut h, 100, top);
        assert!(dec.frames().is_empty());
        assert!(h.try_pull().is_none());
    }
}

#[test]
fn coded_repeat_overrides_nominal_duration_but_regular_frames_keep_input_timing() {
    let mut h = decoder();
    for (flags, duration) in [(0, 41), (0x02, 80), (0x82, 120)] {
        let mut unit = low_delay(16);
        unit[22 + 15] |= flags;
        push_timed(
            &mut h,
            &unit,
            u64::from(flags) * 100,
            41,
            BufferFlags::empty(),
        );
        let out = h.try_pull().unwrap();
        assert_eq!(out.duration(), Some(ClockTime::from_mseconds(duration)));
    }
}

#[test]
fn parser_and_decoder_preserve_field_order_and_repeat_cadence() {
    check_cadence("rsmpeg2videoparse");
}

#[test]
#[ignore = "requires GStreamer's mpegvideoparse"]
fn stock_parser_can_bundle_field_pairs_and_supply_nominal_repeat_durations() {
    check_cadence("mpegvideoparse");
}

fn check_cadence(parser: &str) {
    init();
    // H.262 §6.3.10. A repeated first field spans three display periods
    // in a mixed sequence, four or six in a progressive sequence.
    for (progressive, top, repeat, duration) in [
        (false, true, false, 40),
        (false, false, false, 40),
        (false, false, true, 60),
        (false, true, true, 60),
        (true, false, true, 80),
        (true, true, true, 120),
    ] {
        let mut h = Harness::new_parse(&format!("{parser} ! rsmpeg2videodec"));
        h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
        let mut unit = low_delay(16);
        if repeat {
            unit[22 + 15] |= 0x02 | if top { 0x80 } else { 0 };
            if !progressive {
                unit[6] = 32;
                unit[17] = 0x82;
                unit.extend([0, 0, 1, 2]);
                unit.extend_from_slice(&PICTURE[21..]);
            }
        } else {
            unit = [start_fields(top, true), field(!top)].concat();
        }
        let mut input = Buffer::from_mut_slice(unit);
        input
            .get_mut()
            .unwrap()
            .set_pts(ClockTime::from_mseconds(100));
        h.push(input).unwrap();
        assert!(h.push_event(event::Eos::new()));
        let raw = h.try_pull().expect("missing decoded picture");
        assert_eq!(raw.pts(), Some(ClockTime::from_mseconds(100)));
        assert_eq!(raw.duration(), Some(ClockTime::from_mseconds(duration)));
        let flags = raw.video_flags();
        assert_eq!(flags.contains(Flags::TFF), top);
        assert_eq!(flags.contains(Flags::RFF), repeat);
        assert_eq!(flags.contains(Flags::INTERLACED), !repeat);
        assert!(!flags.contains(Flags::ONEFIELD));
        assert!(h.try_pull().is_none());
    }
}

#[test]
fn missing_timestamps_follow_previous_duration_across_repeat_and_rate_change() {
    init();
    let mut h = Harness::new_parse("rsmpeg2videoparse ! rsmpeg2videodec");
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let mut first = low_delay(16);
    first[22 + 15] |= 0x02; // repeat for two 25 Hz frame periods
    let mut second = low_delay(16);
    second[7] = 0x14; // 30000/1001 Hz
    let mut input = Buffer::from_mut_slice([first, second, PICTURE.to_vec()].concat());
    input.get_mut().unwrap().set_dts(ClockTime::ZERO);
    h.push(input).unwrap();
    assert!(h.push_event(event::Eos::new()));
    for (pts, duration) in [
        (0, 80_000_000),
        (80_000_000, 33_366_666),
        (113_366_666, 33_366_667),
    ] {
        let out = h.try_pull().unwrap();
        assert_eq!(out.pts(), Some(ClockTime::from_nseconds(pts)));
        assert_eq!(out.duration(), Some(ClockTime::from_nseconds(duration)));
    }
}
