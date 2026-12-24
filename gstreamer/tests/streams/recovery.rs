//! Recovery across transport, picture framing and decoding without external codecs.
use super::{CAPS, PAT, PMT, init, packet, pes, pes_at, push_packets};
use gst::{ClockTime, event};
use gst_check::Harness;
use gst_video::prelude::*;

#[path = "../../../tests/pictures/refresh.rs"]
mod refresh;

const VIDEO: u8 = 0x41;
const END: &[u8] = &[0, 0, 1, 0xb7];
// Y, Cb and Cr of the three constant macroblocks in the refresh fixture.
const GRAY: [u8; 3] = [128; 3];
const LEFT: [u8; 3] = [129, 130, 125];
const RIGHT: [u8; 3] = [130, 126, 131];

fn pipeline() -> Harness {
    init();
    // The parser sink is also unlinked until the PMT arrives. Explicitly
    // expose the transport sink to the harness.
    let bin = gst::parse::bin_from_description(
        "rsmpeg2tsdemux name=d d.video_0041 ! rsmpeg2videoparse ! rsmpeg2videodec name=v",
        false,
    )
    .unwrap();
    for (element, name) in [("d", "sink"), ("v", "src")] {
        let target = bin.by_name(element).unwrap().static_pad(name).unwrap();
        let pad = gst::GhostPad::builder_with_target(&target)
            .unwrap()
            .name(name)
            .build();
        bin.add_pad(&pad).unwrap();
    }
    let mut h = Harness::with_element(&bin, Some("sink"), Some("src"));
    h.set_src_caps_str(CAPS);
    h
}

fn low_delay() -> Vec<u8> {
    let mut key = refresh::key();
    key[21] |= 0x80;
    key
}

fn pes_payload(ts: &[u8; 188]) -> &[u8] {
    // Skip the TS header, adaptation_field_length and adaptation field.
    &ts[5 + usize::from(ts[4])..]
}

fn feed(h: &mut Harness, input: &[[u8; 188]]) {
    push_packets(h, input);
    // The synchronizer needs the next sync byte to confirm the final
    // video packet before transport EOS. Supply an ordinary null packet.
    let mut null = [0xff; 188];
    null[..4].copy_from_slice(&[0x47, 0x1f, 0xff, 0x10]);
    push_packets(h, &[null]);
}

// The PMT advertises two tracks. Without PCR the demuxer reserves
// one second of headroom for a possibly earlier first audio timestamp.
fn expect(h: &mut Harness, index: u64, left: [u8; 3], right: [u8; 3]) {
    let pts = ClockTime::from_mseconds(1000 + index * 40);
    let out = h
        .try_pull()
        .unwrap_or_else(|| panic!("missing frame at {pts}"));
    assert_eq!(out.pts(), Some(pts));
    assert_eq!(out.duration(), Some(ClockTime::from_mseconds(40)));
    let map = out.map_readable().unwrap();
    assert_eq!(map.len(), 32 * 16 * 3 / 2);
    let (y, chroma) = map.split_at(32 * 16);
    let (cb, cr) = chroma.split_at(16 * 8);
    for (i, plane) in [y, cb, cr].into_iter().enumerate() {
        let width = if i == 0 { 32 } else { 16 };
        for row in plane.chunks_exact(width) {
            let (a, b) = row.split_at(width / 2);
            assert!(a.iter().all(|&sample| sample == left[i]));
            assert!(b.iter().all(|&sample| sample == right[i]));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    Loss,
    BadSync,
    TransportError,
    DamagedSlice,
}

#[test]
fn broken_video_pes_or_slice_cannot_seed_subsequent_predictions() {
    for fault in [
        Fault::None,
        Fault::Loss,
        Fault::BadSync,
        Fault::TransportError,
        Fault::DamagedSlice,
    ] {
        let mut h = pipeline();
        let mut v = vec![
            packet(0, 0, PAT),
            packet(0x20, 0, PMT),
            pes(VIDEO, 0, &low_delay()),
            pes(VIDEO, 1, &refresh::left(1)),
        ];

        // Split one valid PES across three TS packets. Perturb only
        // the middle packet or damage a macroblock in the final packet.
        let mut p = refresh::right(2);
        let split = 24; // Inside the slice, after the first prediction.
        if fault == Fault::DamagedSlice {
            p[split..].fill(0);
        }
        let whole = pes(VIDEO, 2, &p);
        let payload = pes_payload(&whole);
        let header = payload.len() - p.len();
        v.push(packet(VIDEO, 2, &payload[..header + 12]));
        if fault != Fault::Loss {
            let mut middle = packet(VIDEO, 3, &p[12..split]);
            middle[1] = 0; // continuation
            match fault {
                Fault::BadSync => middle[0] = 0x46,
                Fault::TransportError => middle[1] = 0x80,
                _ => {}
            }
            v.push(middle);
        }
        let mut tail = packet(VIDEO, 4, &p[split..]);
        tail[1] = 0;
        v.push(tail);
        // Keep PTS independent of transport packet numbering.
        v.extend([
            pes_at(VIDEO, 5, 90_000 + 3 * 3600, &refresh::copy(3)),
            pes_at(VIDEO, 6, 90_000 + 4 * 3600, &low_delay()),
            pes_at(
                VIDEO,
                7,
                90_000 + 5 * 3600,
                &[refresh::right(1).as_slice(), END].concat(),
            ),
        ]);
        feed(&mut h, &v);
        expect(&mut h, 0, GRAY, GRAY);
        expect(&mut h, 1, LEFT, GRAY);
        if fault == Fault::None {
            expect(&mut h, 2, LEFT, RIGHT);
            expect(&mut h, 3, LEFT, RIGHT);
        }
        expect(&mut h, 4, GRAY, GRAY);
        expect(&mut h, 5, GRAY, RIGHT);
        assert!(h.push_event(event::Eos::new()));
        assert!(h.try_pull().is_none(), "{fault:?}");
    }
}

#[test]
fn flush_discards_pending_transport_picture_and_anchor_before_restart() {
    let mut h = pipeline();
    let decoder = h
        .find_element("rsmpeg2videodec")
        .unwrap()
        .downcast::<gst_video::VideoDecoder>()
        .unwrap();
    // The fourth PES is incomplete. The parser holds the third picture
    // while the decoder still delays the second reference.
    let whole = pes(VIDEO, 3, &refresh::copy(3));
    let payload = pes_payload(&whole);
    feed(
        &mut h,
        &[
            packet(0, 0, PAT),
            packet(0x20, 0, PMT),
            pes(VIDEO, 0, &refresh::key()),
            pes(VIDEO, 1, &refresh::left(1)),
            pes(VIDEO, 2, &refresh::right(2)),
            packet(VIDEO, 3, &payload[..payload.len() - 5]),
        ],
    );
    expect(&mut h, 0, GRAY, GRAY);
    assert!(h.try_pull().is_none());
    assert_eq!(decoder.frames().len(), 1);
    assert!(h.push_event(event::FlushStart::new()));
    assert!(h.push_event(event::FlushStop::new(true)));
    assert!(decoder.frames().is_empty());
    let segment = gst::FormattedSegment::<gst::format::Bytes>::new();
    assert!(h.push_event(event::Segment::new(&segment)));
    feed(
        &mut h,
        &[
            packet(0, 0, PAT),
            packet(0x20, 0, PMT),
            pes_at(VIDEO, 0, 900_000, &low_delay()),
            pes_at(
                VIDEO,
                1,
                903_600,
                &[refresh::right(1).as_slice(), END].concat(),
            ),
        ],
    );
    expect(&mut h, 0, GRAY, GRAY);
    expect(&mut h, 1, GRAY, RIGHT);
    assert!(h.push_event(event::Eos::new()));
    assert!(h.try_pull().is_none());
    assert!(decoder.frames().is_empty());
}
