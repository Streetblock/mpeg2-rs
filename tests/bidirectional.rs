//! Frame-based H.262 B-pictures and presentation order, built bit by bit.
#![cfg(feature = "alloc")]

use mpeg2::video::{DecodeError, Decoder, DisplayDecoder, IntraDecoder};
#[allow(dead_code)]
#[path = "pictures/mpeg1.rs"]
mod mpeg1;
mod pictures;
use pictures::{DC, FLAT, GROUP, pack, picture, sample, sequence};

// B, both f_code pairs (1,1), frame prediction, linear scale 16.
const B: &[u8] = &[
    0, 0, 1, 0, 0, 0x5f, 0xff, 0xfb, 0xb8, 0, 0, 1, 0xb5, 0x81, 0x11, 0x13, 0x41, 0x80, 0, 0, 1, 1,
];
const P: &[u8] = &[
    0, 0, 1, 0, 0, 0xd7, 0xff, 0xfb, 0x80, 0, 0, 1, 0xb5, 0x81, 0x1f, 0xf3, 0x41, 0x80, 0, 0, 1, 1,
];
const FORWARD: &str = "0010 1 1";
const BACKWARD: &str = "010 1 1";
const BOTH: &str = "10 1 1 1 1";
const PLUS: &str = "1 01 1010 10 10"; // implicit zero motion, Y0 +3

fn coded(header: &[u8], fields: &[&str]) -> Vec<u8> {
    let mut slice = vec!["01000 0"];
    slice.extend_from_slice(fields);
    [header, &pack(&slice)].concat()
}

fn b(mode: &str) -> Vec<u8> {
    coded(B, &["1", mode])
}

fn plus() -> Vec<u8> {
    coded(P, &[PLUS])
}

#[test]
fn prediction_counts_follow_coded_references_and_ignore_b_pictures() {
    let mut d = DisplayDecoder::new().check_prediction_counts();
    assert!(d.push(&sample(), 0).unwrap().is_none());
    assert_eq!(d.push(&plus(), 3).unwrap().unwrap().0, 0);
    assert_eq!(d.prediction_counts().unwrap().maximum, 1);
    // The returned frame is the older I-picture, but the syntax report
    // already covers the P-picture (address, type, CBP, level and EOB).
    assert_eq!(d.macroblock_bits().unwrap().maximum, 11);
    assert_eq!(d.push(&b(BOTH), 1).unwrap().unwrap().0, 1);
    assert_eq!(d.prediction_counts(), Some(Default::default()));
    let lengths = d.macroblock_bits().unwrap();
    assert_eq!((lengths.coded, lengths.maximum), (1, 7));
    assert_eq!(d.push(&plus(), 6).unwrap().unwrap().0, 3);
    assert_eq!(d.prediction_counts().unwrap().maximum, 2);
    assert_eq!(d.drain().unwrap().0, 6);
    assert_eq!(d.prediction_counts().unwrap().maximum, 2);
}

#[test]
fn reserved_aspect_codes_change_only_metadata_in_playback() {
    let mut key = sample();
    let mut coded = Decoder::new().allow_reserved_aspect_ratio();
    let mut intra = IntraDecoder::new().allow_reserved_aspect_ratio();
    let mut display = DisplayDecoder::new().allow_reserved_aspect_ratio();
    for code in 0..=15 {
        key[7] = code << 4 | 3;
        coded.reset();
        intra.reset();
        display.reset();
        if !(1..=4).contains(&code) {
            assert_eq!(
                Decoder::new().decode(&key).unwrap_err(),
                DecodeError::InvalidPicture
            );
            assert_eq!(
                IntraDecoder::new().decode(&key).unwrap_err(),
                DecodeError::InvalidPicture
            );
            assert_eq!(
                DisplayDecoder::new().push(&key, ()).unwrap_err(),
                DecodeError::InvalidPicture
            );
        }
        if code == 0 {
            assert!(coded.decode(&key).is_err());
            assert!(intra.decode(&key).is_err());
            assert!(display.push(&key, 0).is_err());
            continue;
        }
        for frame in [coded.decode(&key).unwrap(), intra.decode(&key).unwrap()] {
            assert_eq!(frame.sequence.aspect_ratio_code, code);
            assert_eq!(frame.y.data(), [129; 256]);
            assert_eq!(frame.cb.data(), [130; 64]);
            assert_eq!(frame.cr.data(), [125; 64]);
        }
        assert!(display.push(&key, 0).unwrap().is_none());
        let check = |(tag, frame): (u8, mpeg2::video::Frame<'_>), expected| {
            assert_eq!((tag, frame.y.data()[0]), expected);
            assert_eq!(frame.sequence.aspect_ratio_code, code);
            assert_eq!(frame.sequence.pixel_aspect_ratio().is_some(), code <= 4);
        };
        check(display.push(&plus(), 2).unwrap().unwrap(), (0, 129));
        check(display.push(&b(BOTH), 1).unwrap().unwrap(), (1, 131));
        check(display.drain().unwrap(), (2, 132));
        assert!(display.drain().is_none());
    }
}

#[test]
fn directional_prediction_averages_before_adding_signed_residual() {
    let mut dec = Decoder::new();
    dec.decode(&sample()).unwrap();
    dec.decode(&plus()).unwrap();
    for (mode, top) in [
        (FORWARD, 129),
        (BACKWARD, 132),
        (BOTH, 131),                             // round (129 + 132) / 2 up
        ("11 1 1 1 1 1010 11 10", 128),          // CBP=32, -3
        ("00010 10000 1 1 1 1 1010 10 10", 137), // scale 32, +6
    ] {
        let f = dec.decode(&b(mode)).unwrap();
        assert_eq!(f.picture.coding_type, 3);
        for (i, row) in f.y.rows().enumerate() {
            assert_eq!(row[..8], [if i < 8 { top } else { 129 }; 8]);
            assert_eq!(row[8..], [129; 8]);
        }
        assert_eq!(f.cb.data(), [130; 64]);
        assert_eq!(f.cr.data(), [125; 64]);
    }
    // B pictures never replace the P reference, even if all MBs are intra.
    let f = dec.decode(&coded(B, &["1 00011", FLAT])).unwrap();
    assert_eq!(f.y.data(), [128; 256]);
    assert_eq!(dec.decode(&plus()).unwrap().y.data()[0], 135);
    let mut keys = IntraDecoder::new();
    keys.decode(&sample()).unwrap();
    assert_eq!(keys.decode(&b(BOTH)).unwrap_err(), DecodeError::NotIntra);
}

fn three() -> Vec<u8> {
    let mut key = sequence(48, 16);
    key.extend(picture(1, &["01000 0 1 1", DC, "1 1", DC, "1 1", DC]));
    key
}

#[test]
fn stationary_skip_runs_match_individually_coded_macroblocks() {
    let mut key = sequence(64, 32);
    key.extend(picture(1, &["01000 0", &["1 1", FLAT].concat().repeat(4)]));
    let second = &[0, 0, 1, 2];
    key.extend(coded(second, &[&["1 1", DC].concat().repeat(4)]));
    let mut decoder = Decoder::new().check_prediction_counts();
    decoder.decode(&key).unwrap();
    // Both rows and both references must be distinguishable.
    let anchor = [coded(P, &[PLUS; 4]), coded(second, &[PLUS; 4])].concat();
    decoder.decode(&anchor).unwrap();
    let pixels = |f: mpeg2::video::Frame<'_>| [f.y.data(), f.cb.data(), f.cr.data()].concat();
    for mode in [FORWARD, BACKWARD, BOTH] {
        let rows = |fields: &[&str]| [coded(B, fields), coded(second, fields)].concat();
        // Address increment three skips both middle blocks in each row.
        let skipped = rows(&["1", mode, "010", mode]);
        let actual = pixels(decoder.decode(&skipped).unwrap());
        assert_eq!(decoder.macroblock_bits().unwrap().coded, 4);
        let explicit = rows(&["1", mode, "1", mode, "1", mode, "1", mode]);
        assert_eq!(actual, pixels(decoder.decode(&explicit).unwrap()));
    }
    let overrun = coded(B, &["1", FORWARD, "0011", FORWARD]);
    assert_eq!(decoder.decode(&overrun).unwrap_err(), DecodeError::Coverage);
}

#[test]
fn skipped_b_blocks_repeat_direction_and_nonzero_vectors() {
    let mut dec = Decoder::new();
    dec.decode(&three()).unwrap();
    dec.decode(&coded(P, &[PLUS, PLUS, PLUS])).unwrap();
    // An increment of two (011) skips the middle macroblock. Its first
    // sample distinguishes all three prediction modes. Its right edge
    // distinguishes a repeated +2 half-pel displacement from a zero vector.
    for (mode, start, edge) in [
        ("0010 0010 1", 130, 131),
        ("010 0010 1", 133, 134),
        ("10 0010 1 0010 1", 132, 133),
    ] {
        let f = dec
            .decode(&coded(B, &["1", mode, "011 00011", FLAT]))
            .unwrap();
        let row = f.y.rows().next().unwrap();
        assert_eq!((row[16], row[31]), (start, edge));
        assert_eq!(row[32..], [128; 16]);
    }
    // A skip after an intra-coded B macroblock has no prediction to repeat.
    let invalid = coded(B, &["1 00011", FLAT, "011", BOTH]);
    assert_eq!(dec.decode(&invalid).unwrap_err(), DecodeError::Coverage);
}

#[test]
fn unused_motion_predictors_survive_direction_changes() {
    let mut dec = Decoder::new();
    dec.decode(&three()).unwrap();
    dec.decode(&coded(P, &[PLUS, PLUS, PLUS])).unwrap();
    // The first vector is +2 half samples. The second MB uses only the
    // opposite direction. A delta of -2 on the third must yield zero.
    for (first, middle, last, expected) in [
        ("0010 0010 1", BACKWARD, "0010 0011 1", 131),
        ("010 0010 1", FORWARD, "010 0011 1", 134),
    ] {
        let input = coded(B, &["1", first, "1", middle, "1", last]);
        let f = dec.decode(&input).unwrap();
        assert_eq!(f.y.data()[32], expected);
    }
}

fn group(flags: u8) -> Vec<u8> {
    let mut gop = GROUP.to_vec();
    gop[7] = flags;
    let mut anchor = picture(1, &["01000 0 1 1", FLAT]);
    anchor[5] |= 0x40; // temporal_reference 1, leading B at 0
    [sequence(16, 16), gop, anchor].concat()
}

#[test]
fn closed_and_broken_groups_exclude_the_preceding_reference_only() {
    for flags in [0x00, 0x20, 0x40, 0x60] {
        let mut dec = Decoder::new();
        dec.decode(&sample()).unwrap();
        dec.decode(&plus()).unwrap();
        dec.decode(&group(flags)).unwrap();
        for direction in [FORWARD, BOTH, BACKWARD] {
            let mut input = b(direction);
            input[5] &= !0x40;
            let result = dec.decode(&input);
            if flags != 0 && direction != BACKWARD {
                assert_eq!(result.unwrap_err(), DecodeError::MissingReference);
            } else {
                let top = match direction {
                    FORWARD => 132,
                    BOTH => 130,
                    _ => 128,
                };
                assert_eq!(result.unwrap().y.data()[0], top);
            }
        }
        // The next P-picture anchors a new, usable prediction interval.
        dec.decode(&plus()).unwrap();
        assert_eq!(dec.decode(&b(BOTH)).unwrap().y.data()[0], 130);
    }
}

#[test]
fn tags_follow_display_order_through_temporal_reference_wrap_and_eos() {
    let mut dec = DisplayDecoder::new();
    let mut i = sample();
    let header = sequence(16, 16).len() + GROUP.len();
    i[header + 4] = 0xff;
    i[header + 5] |= 0x80; // 1022
    let mut p = plus();
    p[5] &= 0x3f; // 0
    let mut between = b(BOTH);
    between[4] = 0xff;
    between[5] |= 0xc0; // 1023
    between.extend([0, 0, 1, 0xb7]);
    assert!(dec.push(&i, String::from("I")).unwrap().is_none());
    let (tag, first) = dec.push(&p, String::from("P")).unwrap().unwrap();
    assert_eq!(
        (tag.as_str(), first.picture.temporal_reference),
        ("I", 1022)
    );
    let (tag, mid) = dec.push(&between, String::from("B")).unwrap().unwrap();
    assert_eq!((tag.as_str(), mid.picture.temporal_reference), ("B", 1023));
    assert_eq!(mid.y.data()[0], 131);
    assert_eq!(dec.pending().map(String::as_str), Some("P"));
    let (tag, last) = dec.drain().unwrap();
    assert_eq!((tag.as_str(), last.picture.temporal_reference), ("P", 0));
    assert_eq!(last.y.data()[0], 132);
    assert!(dec.drain().is_none());
    assert_eq!(
        dec.push(&p, String::new()).unwrap_err(),
        DecodeError::InvalidPicture
    );
}

#[test]
fn failed_picture_never_overwrites_pending_output_or_becomes_a_reference() {
    let mut dec = DisplayDecoder::new();
    dec.push(&sample(), 1).unwrap();
    dec.push(&plus(), 2).unwrap();
    let bad_b = b("10 1 1 010 1"); // illegal backward reference past right edge
    assert_eq!(
        dec.push(&bad_b, 3).unwrap_err(),
        DecodeError::InvalidPicture
    );
    assert_eq!(dec.push(&b(BOTH), 4).unwrap().unwrap().1.y.data()[0], 131);
    // Fails after writing a predicted macroblock to the scratch buffer.
    let bad_p = coded(P, &[PLUS, PLUS]);
    assert_eq!(dec.push(&bad_p, 5).unwrap_err(), DecodeError::Coverage);
    assert_eq!(
        dec.push(&plus(), 6).unwrap_err(),
        DecodeError::MissingReference
    );
    assert_eq!(dec.pending(), Some(&2));
    let (tag, last) = dec.drain().unwrap();
    assert_eq!((tag, last.y.data()[0]), (2, 132));
    assert!(dec.drain().is_none());
    dec.push(&sample(), 7).unwrap();
    dec.discard_reference();
    assert_eq!(dec.drain().unwrap().0, 7);
    dec.push(&sample(), 8).unwrap();
    dec.reset();
    assert!(dec.pending().is_none() && dec.drain().is_none());
}

#[test]
fn changed_geometry_drains_old_layout_and_never_predicts_across_sizes() {
    let mut dec = DisplayDecoder::new();
    dec.push(&sample(), 0).unwrap();
    let (tag, previous) = dec.push(&three(), 1).unwrap().unwrap();
    assert_eq!(
        (tag, previous.y.stride(), previous.y.data().len()),
        (0, 16, 256)
    );
    let bad = coded(B, &["1", FORWARD, "011", FORWARD]);
    assert_eq!(
        dec.push(&bad, 2).unwrap_err(),
        DecodeError::MissingReference
    );
    assert_eq!(dec.drain().unwrap().1.y.stride(), 48);
    dec.push(&sample(), 3).unwrap();
    assert_eq!(dec.push(&[], 4).unwrap_err(), DecodeError::InvalidPicture);
    assert_eq!(dec.drain().unwrap().1.y.data(), [129; 256]);
}

#[test]
fn switching_to_low_delay_or_d_pictures_makes_two_frames_ready() {
    let mut low_delay = sample();
    low_delay[21] |= 0x80;
    let d = mpeg1::stream(&mpeg1::D_ONLY);
    let (first_d, next_d) = d.split_at(mpeg1::HEADER + mpeg1::SPACING);
    for (first, next, kind) in [
        (low_delay.as_slice(), plus().as_slice(), 1),
        (first_d, next_d, 4),
    ] {
        let mut dec = DisplayDecoder::new();
        assert!(dec.push(&sample(), 0).unwrap().is_none());
        let (tag, old) = dec.push(first, 1).unwrap().unwrap();
        assert_eq!(
            (tag, old.sequence.low_delay, old.picture.coding_type),
            (0, false, 1)
        );
        assert_eq!(dec.pending_sequence().unwrap().low_delay, kind == 1);
        assert_eq!(dec.pending_picture().unwrap().coding_type, kind);
        let (tag, ready) = dec.drain().unwrap();
        assert_eq!((tag, ready.picture.coding_type), (1, kind));
        assert_eq!(dec.push(next, 2).unwrap().unwrap().0, 2);
        assert!(dec.drain().is_none());
    }
}

#[test]
fn low_delay_outputs_immediately_and_rejects_b_pictures() {
    let mut dec = DisplayDecoder::new();
    let mut key = sample();
    key[21] |= 0x80; // low_delay, first bit of the last sequence extension byte
    assert_eq!(dec.push(&key, 1).unwrap().unwrap().0, 1);
    assert_eq!(dec.push(&plus(), 2).unwrap().unwrap().0, 2);
    assert_eq!(
        dec.push(&b(BOTH), 3).unwrap_err(),
        DecodeError::InvalidPicture
    );
    assert!(dec.drain().is_none());
}

#[test]
fn mutations_of_reordered_pictures_recover_at_a_fresh_sequence() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |x| x.parse::<usize>().unwrap());
    let mut seed = 0xb630_491d_860a_d173_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut dec = DisplayDecoder::new();
    let key = sample();
    let reference = plus();
    let valid = b(BOTH);
    let residual = b("11 1 1 1 1 1010 11 10");
    for i in 0..cases {
        let mut input = if i % 2 == 0 {
            valid.clone()
        } else {
            residual.clone()
        };
        let base = if i % 3 == 0 { 0 } else { B.len() };
        for _ in 0..1 + random() % 6 {
            let at = base + random() % (input.len() - base);
            input[at] ^= random() as u8;
        }
        if i % 5 == 0 {
            input.truncate(random() % input.len());
        }
        if i % 7 == 0 {
            input.extend((0..random() % 24).map(|_| random() as u8));
        }
        dec.reset();
        dec.push(&key, 0).unwrap();
        dec.push(&reference, 1).unwrap();
        if let Ok(Some((_, frame))) = dec.push(&input, 2) {
            assert_eq!(frame.y.data().len(), 256);
            assert_eq!(frame.cb.data().len(), 64);
            assert_eq!(frame.cr.data().len(), 64);
        }
        if let Some((_, frame)) = dec.drain() {
            assert_eq!(frame.y.width(), 16);
        }
        assert!(dec.drain().is_none());
        dec.push(&key, 3).unwrap();
        assert_eq!(dec.drain().unwrap().1.y.data(), [129; 256]);
    }
}
