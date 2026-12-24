//! A byte-paced stream with independently prescribed arrival, removal and
//! presentation times. See H.262 §§6.3.9, 7.12 and Annex C.3–C.12.
use super::*;
use std::collections::VecDeque;
use std::sync::mpsc;

const BYTES: usize = 200;
const NS_PER_BYTE: u64 = 200_000; // 40 kbit/s, 18 ticks per byte at 90 kHz
const CAPACITY: usize = 2048;

pub(super) fn stream() -> [Vec<u8>; 4] {
    let mut first = intra(16);
    // 48 kbit/s maximum, marker, one 16-kbit VBV unit, default matrices.
    first[8..12].copy_from_slice(&((120u32 << 14) | (1 << 13) | 8).to_be_bytes());
    let mut last = PREDICTED.to_vec();
    temporal_reference(&mut last, 3);
    let mut units = [first, PREDICTED.to_vec(), BIDIRECTIONAL.to_vec(), last];
    for (i, unit) in units.iter_mut().enumerate() {
        let start = if i == 0 { 22 } else { 0 };
        // First removal at 80 ms, then 40 ms per picture. vbv_delay
        // starts when the last bit of picture_start_code has arrived.
        let delay = 7200 - (start + 4) * 18;
        unit[start + 5] = (unit[start + 5] & 0xf8) | (delay >> 13) as u8;
        unit[start + 6] = (delay >> 5) as u8;
        unit[start + 7] = (unit[start + 7] & 7) | ((delay & 31) << 3) as u8;
        unit.resize(BYTES, 0);
        if i == 3 {
            unit[BYTES - 4..].copy_from_slice(&[0, 0, 1, 0xb7]);
        }
    }
    units
}

#[test]
fn controlled_delivery_releases_reordered_pictures_before_deadlines() {
    init();
    let mut parser = Harness::new("rsmpeg2videoparse");
    parser.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let mut dec = decoder();
    parser.use_testclock();
    dec.use_testclock();
    let clock = dec.testclock().unwrap();
    let (tx, rx) = mpsc::channel();
    dec.sinkpad()
        .unwrap()
        .add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            let _ = tx.send(clock.time());
            gst::PadProbeReturn::Ok
        });

    let units = stream();
    let bytes = units.concat();
    let mut ready = VecDeque::new();
    let mut supplied = 0;
    let mut removed = 0;
    let mut peak = 0;
    let mut actual = Vec::new();
    // Five bytes each millisecond. Picture prefixes can straddle deliveries.
    // The parser sees bytes as they arrive. A completed AU waits until its
    // removal instant before the decoder gets it.
    for ms in 1..=200 {
        let now = ClockTime::from_mseconds(ms);
        parser.set_time(now).unwrap();
        dec.set_time(now).unwrap();
        if supplied < bytes.len() {
            let end = supplied + 5;
            let pts = (supplied == 0).then_some(ClockTime::from_mseconds(120));
            parser
                .push(timed(bytes[supplied..end].to_vec(), pts))
                .unwrap();
            supplied = end;
            peak = peak.max(supplied - removed);
            assert!(supplied - removed <= CAPACITY);
            while let Some(buf) = parser.try_pull() {
                ready.push_back(buf);
            }
        }
        if ms >= 80 && ms % 40 == 0 {
            let i = removed / BYTES;
            let buf = ready.pop_front().expect("access unit not ready at removal");
            assert_eq!(buf.map_readable().unwrap().as_slice(), units[i]);
            assert_eq!(buf.pts(), (i == 0).then_some(ClockTime::from_mseconds(120)));
            let offset = if i == 0 { 22 } else { 0 };
            let header = &units[i][offset + 5..offset + 8];
            let delay =
                u64::from(u32::from_be_bytes([0, header[0], header[1], header[2]]) >> 3 & 0xffff);
            let marker_ns = (removed + offset + 4) as u64 * NS_PER_BYTE;
            assert_eq!((now.nseconds() - marker_ns) * 90_000, delay * 1_000_000_000);
            assert!(supplied - removed >= buf.size());
            removed += buf.size();
            dec.push(buf).unwrap();
        }
        while let Some(out) = dec.try_pull() {
            let released = rx.try_recv().unwrap();
            let pts = out.pts().unwrap();
            assert!(released <= pts, "missed presentation deadline");
            assert_eq!(out.duration(), Some(ClockTime::from_mseconds(40)));
            actual.push((
                released.nseconds(),
                pts.nseconds(),
                out.map_readable().unwrap()[0],
            ));
        }
    }
    assert_eq!((peak, removed, supplied), (400, bytes.len(), bytes.len()));
    assert!(ready.is_empty());
    // Both elements must release the final picture on the in-band
    // sequence end, even when the transport stays open.
    assert!(parser.push_event(event::Eos::new()));
    assert!(parser.try_pull().is_none());
    assert_eq!(
        actual,
        [
            (120_000_000, 120_000_000, 129), // I0 released by P2
            (160_000_000, 160_000_000, 131), // B1
            (200_000_000, 200_000_000, 132), // P2 released by P3
            (200_000_000, 240_000_000, 135), // P3 released by sequence end
        ]
    );
    assert!(dec.push_event(event::Eos::new()));
    assert!(dec.try_pull().is_none());
    assert!(rx.try_recv().is_err());
}

#[test]
#[ignore = "requires GStreamer's libav plugin"]
fn independent_decoder_confirms_order_and_pts_on_the_same_stream() {
    init();
    let mut h = Harness::new_parse("avdec_mpeg2video max-threads=1");
    h.set_src_caps_str(
        "video/mpeg,mpegversion=2,systemstream=false,parsed=true,width=16,height=16,framerate=25/1",
    );
    for (data, pts) in stream().into_iter().zip([120, 200, 160, 240]) {
        h.push(timed(data, Some(ClockTime::from_mseconds(pts))))
            .unwrap();
    }
    assert!(h.push_event(event::Eos::new()));
    for (ms, y) in [(120, 129), (160, 131), (200, 132), (240, 135)] {
        let out = h.try_pull().expect("missing external reference");
        assert_eq!(out.pts(), Some(ClockTime::from_mseconds(ms)));
        assert_eq!(out.map_readable().unwrap()[0], y);
    }
    assert!(h.try_pull().is_none());
}
