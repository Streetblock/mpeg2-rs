//! Streaming invariants and recovery for MPEG-1 and non-scalable H.262 framing.
use mpeg2::video::{AccessUnit, Error, Parser, Reject, Step, start_code};

#[path = "pictures/mpeg1.rs"]
mod mpeg1;

const SEQ: &[u8] = &[0, 0, 1, 0xb3, 0x2d, 2, 0x40, 0x23, 9, 0xc4, 0x23, 0x80];
const EXT: &[u8] = &[0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1, 0, 0];
const GROUP: &[u8] = &[0, 0, 1, 0xb8, 0, 8, 0, 0x40];
const INTRA: &[u8] = &[0, 0, 1, 0, 0, 0xf, 0xff, 0xf8];
const CODING: &[u8] = &[0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80];
const SLICE: &[u8] = &[0, 0, 1, 1, 0x2b, 0x5a];
const END: &[u8] = &[0, 0, 1, 0xb7];

fn first() -> Vec<u8> {
    [SEQ, EXT, GROUP, INTRA, CODING, SLICE].concat()
}

// Compare absolute spans and metadata, allowing different skip chunk sizes.
fn scan(data: &[u8], chunk: usize, limit: usize) -> Vec<(usize, AccessUnit)> {
    scan_with(Parser::with_limit(limit), data, chunk, limit)
}

fn scan_with(
    mut parser: Parser,
    data: &[u8],
    chunk: usize,
    limit: usize,
) -> Vec<(usize, AccessUnit)> {
    let mut pictures = Vec::new();
    let mut offset = 0;
    let mut end = 0;
    while end < data.len() {
        end = end.saturating_add(chunk).min(data.len());
        while offset < end {
            let input = &data[offset..end];
            let size = match parser.parse(input, end == data.len()) {
                Step::NeedMore => {
                    assert!(end < data.len());
                    assert!(input.len() < limit.max(1) + 4);
                    assert_eq!(parser.parse(input, false), Step::NeedMore);
                    break;
                }
                Step::Picture(unit) => {
                    assert!(unit.size <= limit && unit.slices > 0);
                    assert_eq!(start_code(&input[unit.picture_offset..]), Some((0, 0)));
                    pictures.push((offset, unit));
                    unit.size
                }
                Step::Skip { size, .. } => size,
            };
            assert!((1..=input.len()).contains(&size));
            offset += size;
        }
    }
    assert_eq!(offset, data.len());
    pictures
}

#[test]
fn playback_keeps_reserved_mpeg2_codes_without_reinterpreting_mpeg1() {
    for code in 0..=15 {
        let mut data = first();
        data[7] = code << 4 | 3;
        let defined = (1..=4).contains(&code);
        assert_eq!(mpeg2::video::sequence(&data[4..12]).is_ok(), defined);
        assert_eq!(scan(&data, 1, 1024).len(), usize::from(defined));
        let mut parser = Parser::with_limit(data.len()).allow_reserved_aspect_ratio();
        parser.reset();
        let frames = scan_with(parser, &data, 1, data.len());
        assert_eq!(frames.len(), usize::from(code != 0), "MPEG-2 code {code}");
        if let Some((_, unit)) = frames.first() {
            assert!(unit.mpeg1.is_none());
            assert_eq!(unit.sequence.aspect_ratio_code, code);
            assert_eq!(unit.sequence.pixel_aspect_ratio().is_some(), defined);
        }

        let mut legacy = mpeg1::stream(&mpeg1::IPB);
        legacy[7] = code << 4 | 3;
        let strict = scan(&legacy, 3, 1024);
        let playback = scan_with(
            Parser::with_limit(1024).allow_reserved_aspect_ratio(),
            &legacy,
            1,
            1024,
        );
        assert_eq!(strict, playback, "MPEG-1 code {code}");
        assert_eq!(strict.is_empty(), matches!(code, 0 | 15));
    }
}

#[test]
fn playback_still_checks_limits_extensions_and_sequence_replacement() {
    let mut reserved = first();
    reserved[7] = 0xf3;
    let mut small = Parser::with_limit(reserved.len() - 1).allow_reserved_aspect_ratio();
    small.reset();
    assert!(matches!(
        small.parse(&reserved, true),
        Step::Skip {
            reason: Reject::TooLarge,
            ..
        }
    ));
    let mut parser = Parser::new().allow_reserved_aspect_ratio();
    assert!(matches!(parser.parse(&reserved, true), Step::Picture(_)));
    reserved[SEQ.len() + 7] = 0; // clear the mandatory sequence extension marker
    assert!(matches!(
        parser.parse(&reserved, true),
        Step::Skip {
            reason: Reject::Header(Error::InvalidMarker),
            ..
        }
    ));
    let orphan = [INTRA, CODING, SLICE].concat();
    assert!(matches!(
        parser.parse(&orphan, true),
        Step::Skip {
            reason: Reject::Incomplete,
            ..
        }
    ));
    assert!(
        matches!(parser.parse(&first(), true), Step::Picture(u) if u.sequence.pixel_aspect_ratio() == Some((16, 15)))
    );
}

#[test]
fn word_search_handles_borrows_alignment_and_short_tails() {
    for pos in 0..32 {
        for fill in [0, 1, 2, 0x80, 0xff] {
            let mut data = vec![fill; pos];
            data.extend_from_slice(SEQ);
            for n in 0..=data.len() {
                let expected = (n >= pos + 4).then_some((pos, 0xb3));
                assert_eq!(start_code(&data[..n]), expected);
            }
        }
    }
}

#[test]
fn headers_follow_the_next_picture_and_sequence_end_closes_the_last() {
    let unknown = &[0, 0, 1, 0xb5, 0xf0, 0x34];
    let user = &[0, 0, 1, 0xb2, 0x52];
    let a = [
        SEQ,
        EXT,
        user,
        GROUP,
        INTRA,
        CODING,
        unknown,
        SLICE,
        &[0, 0, 1, 2, 0x2b],
    ]
    .concat();
    let b = [INTRA, CODING, SLICE, END].concat();
    let bytes = [&[0xff, 0][..], &a, &b, &b, &first()].concat();
    let units = scan(&bytes, bytes.len(), 1024);
    assert_eq!(units.len(), 3);
    assert_eq!((units[0].0, units[0].1.size), (2, a.len()));
    assert_eq!(
        units[0].1.picture_offset,
        SEQ.len() + EXT.len() + user.len() + GROUP.len()
    );
    assert_eq!(units[0].1.slices, 2);
    assert!(units[0].1.gop.unwrap().closed);
    assert_eq!(units[1].1.sequence, units[0].1.sequence);
    assert_eq!(units[1].1.picture_offset, 0);
    assert_eq!(units[1].1.gop, None);
    assert_eq!((units[1].0, units[1].1.size), (2 + a.len(), b.len()));
    assert_eq!(units[2].0, 2 + a.len() + 2 * b.len());
    for chunk in 1..bytes.len() {
        assert_eq!(scan(&bytes, chunk, 1024), units, "chunk {chunk}");
    }
}

#[test]
fn mpeg1_syntax_survives_fragmentation_and_changes_at_sequence_boundaries() {
    let mut input = first();
    for probe in [&mpeg1::IPB, &mpeg1::D_ONLY] {
        let bytes = mpeg1::stream(probe);
        let units = scan(&bytes, 1, 1024);
        assert_eq!(units.len(), probe.expected.len(), "{}", probe.name);
        for (index, (pos, unit)) in units.into_iter().enumerate() {
            let header = if index == 0 { mpeg1::HEADER } else { 0 };
            let end = if index + 1 == probe.pictures.len() {
                END.len()
            } else {
                0
            };
            assert_eq!(pos + header, mpeg1::HEADER + index * mpeg1::SPACING);
            assert_eq!(unit.size, header + mpeg1::SPACING + end);
            assert_eq!(unit.picture_offset, header);
            assert_eq!(unit.sequence.profile_and_level, None);
            assert_eq!(
                unit.mpeg1.unwrap().constrained_parameters,
                probe.constrained
            );
            assert_eq!(unit.mpeg1.unwrap().full_pel, [false; 2]);
            assert_eq!(
                unit.picture.coding_type,
                probe.expected.iter().find(|p| p.0 == index).unwrap().1
            );
        }
        input.extend(bytes);
    }
    input.extend(first());
    let expected = scan(&input, input.len(), 1024);
    assert_eq!(expected.len(), 8);
    assert!(expected[0].1.mpeg1.is_none() && expected[7].1.mpeg1.is_none());
    for chunk in 1..input.len() {
        assert_eq!(scan(&input, chunk, 1024), expected, "chunk {chunk}");
    }
}

#[test]
fn d_pictures_cannot_mix_with_other_types_or_carry_mpeg2_extensions() {
    let d = mpeg1::D_ONLY.pictures[0];
    for (first, next) in [(d, mpeg1::IPB.pictures[0]), (mpeg1::IPB.pictures[0], d)] {
        let mut parser = Parser::new();
        let start = [SEQ, GROUP, first].concat();
        assert!(matches!(parser.parse(&start, true), Step::Picture(_)));
        assert!(matches!(
            parser.parse(next, true),
            Step::Skip {
                reason: Reject::Header(Error::InvalidValue),
                ..
            }
        ));
        assert!(matches!(parser.parse(first, true), Step::Picture(_)));
        parser.reset();
        assert!(matches!(parser.parse(first, true), Step::Skip { .. }));
    }
    for damaged in [
        [SEQ, EXT, d].concat(),
        [SEQ, &d[..8], CODING, &d[8..]].concat(),
        [SEQ, &EXT[..6], INTRA, SLICE].concat(),
        [SEQ, EXT, INTRA, SLICE].concat(),
    ] {
        assert!(scan(&damaged, 1, 1024).is_empty());
    }
}

#[test]
fn malformed_headers_and_slices_are_never_reported_as_pictures() {
    let mut bad_frame = CODING.to_vec();
    bad_frame[8] = 0; // Interlaced frame in a progressive sequence.
    let bad_value = Reject::Header(Error::InvalidValue);
    let user = &[0, 0, 1, 0xb2, 0x52];
    for (input, reason) in [
        (
            [SEQ, user, EXT, INTRA, CODING, SLICE].concat(),
            Reject::Incomplete,
        ),
        (
            [SEQ, EXT, INTRA, user, CODING, SLICE].concat(),
            Reject::Incomplete,
        ),
        ([SEQ, INTRA, CODING, SLICE].concat(), Reject::Incomplete),
        ([SEQ, EXT, INTRA, SLICE].concat(), Reject::Incomplete),
        ([SEQ, EXT, INTRA, CODING].concat(), Reject::Incomplete),
        (
            [SEQ, EXT, INTRA, CODING, CODING, SLICE].concat(),
            Reject::Incomplete,
        ),
        ([SEQ, EXT, INTRA, &bad_frame, SLICE].concat(), bad_value),
        (
            [SEQ, EXT, INTRA, CODING, &[0, 0, 1, 37, 0x2b]].concat(),
            bad_value,
        ),
        (
            [SEQ, EXT, INTRA, CODING, &[0, 0, 1, 1, 0x28, 0]].concat(),
            Reject::Incomplete,
        ),
        (
            [SEQ, EXT, &[0, 0, 1, 0xb5, 0x50], INTRA, CODING, SLICE].concat(),
            Reject::UnsupportedScalability,
        ),
        (
            [SEQ, EXT, &INTRA[..6]].concat(),
            Reject::Header(Error::Truncated),
        ),
    ] {
        assert!(
            matches!(Parser::new().parse(&input, true), Step::Skip { reason: r, .. } if r == reason)
        );
        let stream = [input.as_slice(), &first()].concat();
        let recovered = scan(&stream, 1, 1024);
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].0, input.len());
    }
}

#[test]
fn bounded_lookahead_and_trailing_prefix() {
    let unit = first();
    let size = unit.len();
    let mut parser = Parser::with_limit(size);
    let stream = [unit.as_slice(), &unit].concat();
    for split in size..size + 4 {
        assert_eq!(parser.parse(&stream[..split], false), Step::NeedMore);
    }
    assert!(matches!(parser.parse(&stream, false), Step::Picture(u) if u.size == size));
    let trailing = [&unit[..], &[0, 0, 1]].concat();
    assert_eq!(parser.parse(&trailing, false), Step::NeedMore);
    assert!(matches!(parser.parse(&trailing, true), Step::Picture(u) if u.size == size));
    assert_eq!(
        parser.parse(&trailing[size..], true),
        Step::Skip {
            size: 3,
            reason: Reject::Unsynchronized
        }
    );
    let padded = [unit.as_slice(), &[0x55; 15], &unit].concat();
    assert!(matches!(
        parser.parse(&padded, false),
        Step::Skip {
            reason: Reject::TooLarge,
            ..
        }
    ));
    let units = scan(&padded, 1, size);
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].0, size + 15);
}

#[test]
fn reset_forgets_the_sequence_and_partial_headers() {
    let mut p = Parser::default();
    let unit = first();
    let later = [INTRA, CODING, SLICE].concat();
    assert!(matches!(p.parse(&unit, true), Step::Picture(_)));
    assert_eq!(p.parse(&later, false), Step::NeedMore);
    p.discard_partial();
    assert!(matches!(p.parse(&later, true), Step::Picture(_)));
    p.reset();
    assert!(matches!(p.parse(&later, true), Step::Skip { .. }));
    assert!(matches!(p.parse(&unit, true), Step::Picture(_)));
    let broken = [&SEQ[..6], &later].concat();
    assert!(matches!(p.parse(&broken, true), Step::Skip { size: 6, .. }));
    assert!(matches!(p.parse(&later, true), Step::Skip { .. }));
}

#[test]
fn mutations_preserve_chunk_independence_and_forward_progress() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |s| s.parse::<usize>().unwrap());
    let mut seed = 0x8170_d822_1496_6335_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut reserved = first();
    reserved[7] = 0x83;
    let originals = [
        [first().as_slice(), INTRA, CODING, SLICE, END, &first()].concat(),
        [mpeg1::stream(&mpeg1::IPB), mpeg1::stream(&mpeg1::D_ONLY)].concat(),
        [reserved.as_slice(), INTRA, CODING, SLICE, END, &first()].concat(),
    ];
    for i in 0..cases {
        let mut data = originals[(i / 2) % originals.len()].clone();
        for _ in 0..1 + random() % 12 {
            let at = random() % data.len();
            match random() % 5 {
                0 => data.insert(at, 0),
                1 => {
                    data.remove(at);
                }
                2 => data[at] = 1,
                _ => data[at] ^= random() as u8,
            }
        }
        if i % 2 == 0 {
            data.truncate(random() % data.len());
        }
        let start = random() % (data.len() + 1);
        let suffix = &data[start..];
        let reference = suffix
            .windows(4)
            .position(|w| w[..3] == [0, 0, 1])
            .map(|pos| (pos, suffix[pos + 3]));
        assert_eq!(start_code(suffix), reference);
        let limit = random() % 140;
        let chunk = 1 + random() % 32;
        for playback in [false, true] {
            let parser = || {
                let p = Parser::with_limit(limit);
                if playback {
                    p.allow_reserved_aspect_ratio()
                } else {
                    p
                }
            };
            let expected = scan_with(parser(), &data, data.len(), limit);
            assert_eq!(
                scan_with(parser(), &data, chunk, limit),
                expected,
                "case {i}, limit {limit}, playback {playback}, input {data:02x?}"
            );
        }
    }
}
