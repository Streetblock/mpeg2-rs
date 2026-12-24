use mpeg2::ts::pes::{PesAssembler, PesError, PesEvent, PesHeader};
use mpeg2ts_reader::pes::{PesContents, PesHeader as Reader, PtsDts};

const PLAIN: &[u8] = &[0, 0, 1, 0xe0, 0, 6, 0x80, 0, 0, 1, 2, 3];
const UNBOUNDED: &[u8] = &[0, 0, 1, 0xe0, 0, 0, 0x80, 0, 0, 4];

fn timestamp(prefix: u64, ticks: u64) -> [u8; 5] {
    let encoded = (prefix << 36)
        | ((ticks >> 30) << 33)
        | (((ticks >> 15) & 0x7fff) << 17)
        | ((ticks & 0x7fff) << 1)
        | 0x0100010001;
    encoded.to_be_bytes()[3..].try_into().unwrap()
}

fn timed(pts: u64, dts: Option<u64>) -> Vec<u8> {
    let mut packet = vec![0, 0, 1, 0xe1, 0, 0, 0x84, 0x80, 5];
    if let Some(dts) = dts {
        packet[7] = 0xc0;
        packet[8] = 10;
        packet.extend(timestamp(3, pts));
        packet.extend(timestamp(1, dts));
    } else {
        packet.extend(timestamp(2, pts));
    }
    packet.extend([0, 0, 1, 0xb3]);
    packet[5] = (packet.len() - 6) as u8;
    packet
}

#[derive(Default, Debug, Eq, PartialEq)]
struct Output {
    headers: Vec<PesHeader>,
    data: Vec<u8>,
    ends: usize,
    errors: Vec<PesError>,
}

impl Output {
    fn record(&mut self, event: PesEvent<'_>) {
        match event {
            PesEvent::Start(header) => self.headers.push(header),
            PesEvent::Data(data) => {
                assert!(!data.is_empty());
                self.data.extend_from_slice(data);
            }
            PesEvent::End => self.ends += 1,
            PesEvent::Error(error) => self.errors.push(error),
        }
    }
}

fn collect<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> Output {
    let mut pes = PesAssembler::new();
    let mut output = Output::default();
    for (i, chunk) in chunks.into_iter().enumerate() {
        pes.push(i == 0, chunk, |event| {
            if let PesEvent::Data(data) = event {
                assert!(chunk.as_ptr_range().contains(&data.as_ptr()));
            }
            output.record(event);
        });
    }
    pes.finish(|event| output.record(event));
    pes.finish(|_| panic!("duplicate completion"));
    assert!(!pes.is_active());
    output
}

#[test]
fn timestamps_and_payload_match_reader_for_every_split() {
    let max = (1 << 33) - 1;
    for pts in [0, 1, 90_000, 1 << 30, (1 << 32) + 77, max] {
        for dts in [None, Some(max), Some(0), Some(123_456)] {
            let bytes = timed(pts, dts);
            let PesContents::Parsed(Some(reference)) =
                Reader::from_bytes(&bytes).unwrap().contents()
            else {
                panic!("bad test fixture")
            };
            let clocks = match reference.pts_dts().unwrap() {
                PtsDts::PtsOnly(p) => (p.unwrap().value(), None),
                PtsDts::Both { pts, dts } => (pts.unwrap().value(), Some(dts.unwrap().value())),
                _ => panic!("missing timestamps"),
            };
            assert_eq!(clocks, (pts, dts));
            let expected = Output {
                headers: vec![PesHeader {
                    stream_id: 0xe1,
                    pts: Some(pts),
                    dts,
                    data_alignment_indicator: true,
                    payload_len: Some(4),
                }],
                data: reference.payload().to_vec(),
                ends: 1,
                errors: vec![],
            };
            for i in 0..=bytes.len() {
                assert_eq!(collect([&bytes[..i], &bytes[i..]]), expected, "split {i}");
            }
            assert_eq!(collect(bytes.chunks(1)), expected);
        }
    }
}

#[test]
fn special_stream_ids_have_no_optional_header() {
    for id in [0xbc, 0xbe, 0xbf, 0xf0, 0xf1, 0xf2, 0xf8, 0xff] {
        let bytes = [0, 0, 1, id, 0, 2, 0xff, 0x00, 0x77];
        let out = collect(bytes.chunks(1));
        assert_eq!(out.headers[0].stream_id, id);
        assert_eq!(out.headers[0].payload_len, Some(2));
        assert_eq!(out.data, [0xff, 0]);
        assert_eq!(out.ends, 1);
        assert!(out.errors.is_empty());
    }
}

#[test]
fn zero_and_maximum_payload_limits_are_not_confused_with_unbounded_packets() {
    let bytes = [0, 0, 1, 0xe0, 0, 3, 0x80, 0, 0, 0xaa];
    let out = collect([bytes.as_slice()]);
    assert_eq!(out.headers[0].payload_len, Some(0));
    assert_eq!(out.ends, 1);
    assert!(out.data.is_empty());

    let payload = vec![0x42; 70_000];
    for (length, expected) in [(0u16, payload.len()), (u16::MAX, 65_532)] {
        let [hi, lo] = length.to_be_bytes();
        let header = [0, 0, 1, 0xe0, hi, lo, 0x80, 0, 0];
        let out = collect([header.as_slice(), payload.as_slice()]);
        assert_eq!(out.data, payload[..expected]);
        assert_eq!(out.ends, 1);
        assert!(out.errors.is_empty());
    }
}

#[test]
fn unknown_length_uses_start_indicator_or_finish_and_never_scans_payload() {
    let mut pes = PesAssembler::new();
    let mut events = Vec::new();
    pes.push(false, PLAIN, |_| panic!("unexpected continuation"));
    pes.push(true, UNBOUNDED, |e| events.push(e));
    assert!(pes.is_active());
    pes.push(false, PLAIN, |e| events.push(e));
    pes.push(true, UNBOUNDED, |e| events.push(e));
    assert!(matches!(
        events.as_slice(),
        [
            PesEvent::Start(PesHeader {
                payload_len: None,
                ..
            }),
            PesEvent::Data([4]),
            PesEvent::Data(PLAIN),
            PesEvent::End,
            PesEvent::Start(_),
            PesEvent::Data([4]),
        ]
    ));
    let mut out = Output::default();
    pes.finish(|e| out.record(e));
    assert_eq!(out.ends, 1);
    assert!(!pes.is_active());
    pes.push(true, UNBOUNDED, |_| {});
    pes.reset();
    pes.finish(|_| panic!("reset must discard without emitting"));
}

#[test]
fn truncated_headers_and_payloads_report_once_then_resume() {
    let bytes = timed(777, Some(770));
    for n in 0..bytes.len() {
        let out = collect([&bytes[..n]]);
        assert_eq!(out.errors, [PesError::Truncated]);
        assert_eq!(out.ends, 0);
        let mut pes = PesAssembler::new();
        pes.push(true, &bytes[..n], |_| {});
        let mut events = Vec::new();
        pes.push(true, PLAIN, |e| events.push(e));
        assert!(matches!(
            events.as_slice(),
            [
                PesEvent::Error(PesError::Truncated),
                PesEvent::Start(_),
                PesEvent::Data([1, 2, 3]),
                PesEvent::End,
            ]
        ));
        assert!(!pes.is_active());
    }
}

fn rejects(bytes: &[u8], error: PesError) {
    let out = collect(bytes.chunks(1));
    assert_eq!(
        out,
        Output {
            errors: vec![error],
            ..Output::default()
        }
    );
}

#[test]
fn malformed_headers_never_expose_payload() {
    use PesError::*;
    let packet = timed(0, Some(0));
    for (index, value, error) in [
        (2, 2, InvalidStart),
        (3, 0xbb, InvalidStart),
        (5, 2, InvalidLength),
        (5, 12, InvalidLength),
        (6, 0x40, InvalidHeader),
        (6, 0xb0, Scrambled(3)),
        (7, 0x40, InvalidTimestamp),
        (8, 9, InvalidTimestamp),
        (9, 0x21, InvalidTimestamp),
        (14, 0x31, InvalidTimestamp),
    ] {
        let mut bytes = packet.clone();
        bytes[index] = value;
        rejects(&bytes, error);
    }
    for i in [9, 11, 13, 14, 16, 18] {
        let mut bytes = packet.clone();
        bytes[i] &= 0xfe;
        rejects(&bytes, InvalidTimestamp);
    }
}

#[test]
fn checks_declared_optional_lengths_before_reading_any_payload() {
    for (flag, size) in [(0x20, 6), (0x10, 3), (8, 1), (4, 1), (2, 2), (1, 1)] {
        let mut bytes = PLAIN.to_vec();
        bytes[7] = flag;
        bytes[8] = size - 1;
        bytes[5] = size + 5;
        bytes.extend([0xff; 9]);
        rejects(&bytes, PesError::InvalidHeader);
    }
    for option in [0x80, 0x40, 0x20, 0x10, 0x01] {
        rejects(
            &[0, 0, 1, 0xe0, 0, 7, 0x80, 1, 2, option, 0xff, 0xff, 0xff],
            PesError::InvalidHeader,
        );
    }
    let mut bytes = vec![0, 0, 1, 0xe0, 1, 3, 0x80, 0, 255];
    bytes.extend([0xff; 255]);
    bytes.push(0x55);
    let out = collect(bytes.chunks(1));
    assert_eq!(out.data, [0x55]);
    assert!(out.errors.is_empty());
    assert_eq!(out.ends, 1);
}

#[test]
fn arbitrary_fragment_sizes_do_not_change_malformed_packet_results() {
    let mut state = 0x8a70_69e3u32;
    let mut random = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 24) as u8
    };
    for _ in 0..4096 {
        let mut data = vec![0, 0, 1, 0xe0, 0, 0, 0x80, random(), random()];
        data.extend((0..270).map(|_| random()));
        let len = usize::from(random()) + usize::from(random() & 15);
        let pos = usize::from(random()) % 9;
        data[pos] ^= random();
        let data = &data[..len];
        let whole = collect([data]);
        if !data.is_empty() {
            assert_eq!(collect(data.chunks(1 + usize::from(random() % 30))), whole);
        }
    }
}
