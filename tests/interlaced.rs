//! Independent, hand-packed H.262 fields. Keep these separate from the
//! encoder writer and from the external libav comparisons.
#![cfg(feature = "alloc")]

use mpeg2::video::{
    DecodeError, Decoder, DisplayDecoder, Frame, IntraDecoder, PredictionCounts, PredictionPosition,
};
mod pictures;
use pictures::{DC, FLAT, INTRA, pack, sample, sequence};

const END: &[u8] = &[0, 0, 1, 0xb7];
const TOP: &str = "1 001 01 0 1 1";
const BOTTOM: &str = "1 001 01 1 1 1";
const SPLIT: &str = "1 001 10 0 1 1 1 1 1";
const FRAME_COPY: &str = "1 001 10 1 1";

fn seq(width: u16) -> Vec<u8> {
    let mut seq = sequence(width, 32);
    seq[17] &= !8;
    seq
}

// One slice in a field. Changing the structure to 3 requires a second row.
fn unit(kind: u8, structure: u8, blocks: &[&str]) -> Vec<u8> {
    let rows = [blocks; 2];
    unit_rows(kind, structure, &rows[..if structure == 3 { 2 } else { 1 }])
}

fn unit_rows(kind: u8, structure: u8, rows: &[&[&str]]) -> Vec<u8> {
    let (header, codes): (&[u8], _) = match kind {
        1 => (INTRA, [0x8f, 0xff, 0xf0]),
        2 => (&[0, 0, 1, 0, 0, 0x17, 0xff, 0xfb, 0x80], [0x81, 0x1f, 0xf0]),
        3 => (&[0, 0, 1, 0, 0, 0x1f, 0xff, 0xfb, 0xb8], [0x81, 0x11, 0x10]),
        _ => unreachable!(),
    };
    let mut data = header.to_vec();
    data.extend([
        0,
        0,
        1,
        0xb5,
        codes[0],
        codes[1],
        codes[2] | structure,
        0,
        0,
    ]);
    for (row, blocks) in rows.iter().enumerate() {
        let mut slice = vec!["01000 0"];
        slice.extend_from_slice(blocks);
        data.extend([0, 0, 1, row as u8 + 1]);
        data.extend(pack(&slice));
    }
    data
}

fn key(structure: u8) -> Vec<u8> {
    [seq(16), unit(1, structure, &["1 1", DC])].concat()
}

fn expect_lines(frame: Frame<'_>, top: bool) {
    assert_eq!(frame.picture.picture_structure, 3);
    assert_eq!(frame.picture.top_field_first, top);
    assert!(!frame.picture.progressive_frame);
    assert!(!frame.picture.repeat_first_field);
    for (plane, level) in [(frame.y, 129), (frame.cb, 130), (frame.cr, 125)] {
        for (i, row) in plane.rows().enumerate() {
            let expected = if (i % 2 == 0) == top { level } else { 128 };
            assert!(row.iter().all(|&v| v == expected), "line {i}");
        }
    }
}

#[test]
fn separate_intra_fields_weave_all_three_planes_in_either_order() {
    for first in [1, 2] {
        let start = key(first);
        let last = unit(1, 3 - first, &["1 1", FLAT]);
        let mut i = IntraDecoder::new();
        assert_eq!(i.decode(&start).unwrap_err(), DecodeError::NeedSecondField);
        expect_lines(i.decode(&last).unwrap(), first == 1);
        let mut dec = Decoder::new();
        assert!(dec.push(&start).unwrap().is_none());
        expect_lines(dec.push(&last).unwrap().unwrap(), first == 1);
        assert_eq!(
            dec.decode(&start).unwrap_err(),
            DecodeError::NeedSecondField
        );
        expect_lines(dec.decode(&last).unwrap(), first == 1);
    }
}

#[test]
fn ip_can_only_predict_from_its_own_first_field() {
    for first in [1, 2] {
        let second = 3 - first;
        let copy = if first == 1 { TOP } else { BOTTOM };
        let mut dec = Decoder::new();
        assert!(dec.push(&key(first)).unwrap().is_none());
        let last = unit(2, second, &[copy]);
        let f = dec.decode(&last).unwrap();
        assert_eq!(f.picture.coding_type, 1);
        for (plane, value) in [(f.y, 129), (f.cb, 130), (f.cr, 125)] {
            assert!(plane.data().iter().all(|&v| v == value));
        }
        let mut i = IntraDecoder::new();
        assert!(i.push(&key(first)).unwrap().is_none());
        assert_eq!(i.push(&last).unwrap_err(), DecodeError::NotIntra);
        // Even when a complete preceding anchor exists, an I/P pair
        // cannot use it, including via implicit motion or dual prime.
        for bad in [
            if first == 1 { BOTTOM } else { TOP },
            "1 01 1010 10 10",
            "1 001 11 1 0 1 0",
        ] {
            dec.push(&key(first)).unwrap();
            assert!(dec.push(&unit(2, second, &[bad])).is_err());
            // After the bad pair this could be the first field of a new
            // P/P pair. Neither field may borrow the abandoned I-field.
            assert!(dec.push(&last).unwrap().is_none());
            assert_eq!(
                dec.push(&unit(2, first, &[copy])).unwrap_err(),
                DecodeError::MissingReference
            );
            dec.push(&key(first)).unwrap();
            dec.decode(&last).unwrap();
        }
    }
}

#[test]
fn prediction_counts_merge_both_frame_rows_and_both_field_parities() {
    // H.262 §§6.3.3, 7.6. A height of 34 pads to four frame rows. Only
    // the right macroblock in one of the last two rows reaches 130.
    let mut start = seq(32);
    start[6] = 34;
    start.extend(unit_rows(1, 3, &[&["1 1 0", FLAT, "1 1 0", FLAT][..]; 4]));
    let reset = &["1 00011 0", FLAT, "1 00011 0", FLAT][..];
    let partial = &["1 00011 0", FLAT, FRAME_COPY][..];
    let copy = unit_rows(2, 3, &[&[FRAME_COPY, FRAME_COPY][..]; 4]);
    for rows in [
        [reset, reset, partial, reset],
        [reset, reset, reset, partial],
    ] {
        let p = unit_rows(2, 3, &rows);
        for (first, same) in [(1, TOP), (2, BOTTOM)] {
            let a = unit_rows(2, first, &[&[same, same][..]; 2]);
            let b = unit_rows(2, 3 - first, &[&["1 00011", FLAT, "1 00011", FLAT][..]; 2]);
            for bundled in [false, true] {
                let mut d = Decoder::new().check_prediction_counts();
                d.decode(&start).unwrap();
                for _ in 0..130 {
                    d.decode(&p).unwrap();
                }
                if bundled {
                    d.decode(&[&a[..], &b].concat()).unwrap();
                } else {
                    assert!(d.push(&a).unwrap().is_none());
                    assert_eq!(d.prediction_counts().unwrap().maximum, 131);
                    d.decode(&b).unwrap();
                }
                assert_eq!(
                    d.prediction_counts().unwrap(),
                    PredictionCounts {
                        macroblocks: if bundled { 8 } else { 4 },
                        maximum: if bundled { 131 } else { 0 },
                        ..Default::default()
                    }
                );
                // The second field reset every position. The last two rows
                // must still inherit 131 on the right from the first field.
                d.decode(&copy).unwrap();
                assert_eq!(
                    d.prediction_counts().unwrap(),
                    PredictionCounts {
                        macroblocks: 8,
                        maximum: 132,
                        violations: 2,
                        indeterminate: 0,
                        first_violation: Some(PredictionPosition {
                            column: 1,
                            row: 2,
                            picture_structure: 3,
                        }),
                    }
                );
            }
        }
    }
}

#[test]
fn prediction_counts_follow_coded_fields_across_ip_and_pp_pairs() {
    for (first, same, other) in [(1, TOP, BOTTOM), (2, BOTTOM, TOP)] {
        let a = key(first);
        let b = unit(2, 3 - first, &[same]);
        let first_p = unit(2, first, &[same]);
        let second_p = unit(2, 3 - first, &[other]);
        let pair = [&first_p[..], &second_p].concat();
        for bundled in [false, true] {
            let mut d = DisplayDecoder::new().check_prediction_counts();
            if bundled {
                d.push(&[&a[..], &b].concat(), ()).unwrap();
            } else {
                d.push(&a, ()).unwrap();
                assert_eq!(d.prediction_counts().unwrap(), PredictionCounts::default());
                assert_eq!(d.macroblock_bits().unwrap().coded, 1);
                d.push(&b, ()).unwrap();
            }
            assert_eq!(
                d.macroblock_bits().unwrap().coded,
                if bundled { 2 } else { 1 }
            );
            assert_eq!(
                d.prediction_counts().unwrap(),
                PredictionCounts {
                    macroblocks: 1,
                    maximum: 1,
                    ..Default::default()
                }
            );
            // This time the second field holds the larger value. The
            // report describes the input even when output is delayed.
            let (_, prior) = d.push(&unit(2, 3, &[FRAME_COPY]), ()).unwrap().unwrap();
            assert_eq!(prior.picture.coding_type, 1);
            assert_eq!(d.prediction_counts().unwrap().maximum, 2);
            // Each P-field selects its own parity in the previous frame.
            // Counts still advance once per field in coded order.
            for _ in 0..64 {
                d.push(&pair, ()).unwrap();
            }
            assert_eq!(d.prediction_counts().unwrap().maximum, 130);
            if bundled {
                d.push(&pair, ()).unwrap();
            } else {
                assert!(d.push(&first_p, ()).unwrap().is_none());
                assert_eq!(d.prediction_counts().unwrap().maximum, 131);
                d.push(&second_p, ()).unwrap();
            }
            assert_eq!(
                d.prediction_counts().unwrap(),
                PredictionCounts {
                    macroblocks: if bundled { 2 } else { 1 },
                    maximum: 132,
                    violations: 1,
                    indeterminate: 0,
                    first_violation: Some(PredictionPosition {
                        column: 0,
                        row: 0,
                        picture_structure: 3 - first,
                    }),
                }
            );
        }
    }
}

#[test]
fn gradual_refresh_uses_the_selected_parity_in_separate_and_bundled_fields() {
    for (first, same, other) in [(1, TOP, BOTTOM), (2, BOTTOM, TOP)] {
        let a = [seq(32), unit(2, first, &["1 00011", DC, same])].concat();
        let b = unit(2, 3 - first, &[same, "1 00011", FLAT]);
        for bundled in [false, true] {
            let mut d = Decoder::new();
            let result = if bundled {
                d.push(&[&a[..], &b].concat())
            } else {
                assert!(d.push(&a).unwrap().is_none());
                d.push(&b)
            };
            // Only the second field is complete. Predicting from the
            // original first field still cannot provide its right half.
            assert_eq!(result.unwrap_err(), DecodeError::MissingReference);
            assert!(d.push(&unit(2, first, &[same, same])).unwrap().is_none());
            assert_eq!(
                d.push(&unit(2, 3 - first, &[other, other])).unwrap_err(),
                DecodeError::MissingReference
            );
            let top = unit(2, first, &[other, other]);
            let bottom = unit(2, 3 - first, &[same, same]);
            let frame = if bundled {
                d.decode(&[top, bottom].concat()).unwrap()
            } else {
                assert!(d.push(&top).unwrap().is_none());
                d.decode(&bottom).unwrap()
            };
            assert_eq!(frame.picture.top_field_first, first == 1);
            for (p, value) in [(frame.y, 129), (frame.cb, 130), (frame.cr, 125)] {
                let half = p.width() / 2;
                for row in p.rows() {
                    assert!(row[..half].iter().all(|&x| x == value));
                    assert!(row[half..].iter().all(|&x| x == 128));
                }
            }
        }
    }
}

#[test]
fn split_field_prediction_needs_both_halves_of_the_source() {
    let mut d = Decoder::new();
    let top = [seq(16), unit(2, 1, &[TOP])].concat();
    assert!(d.push(&top).unwrap().is_none());
    assert_eq!(
        d.push(&unit(2, 2, &["1 00011", DC])).unwrap_err(),
        DecodeError::MissingReference
    );
    // SPLIT reads the unavailable top half and the known bottom half.
    // A second field that references its new partner must inherit the gap.
    assert!(d.push(&unit(2, 1, &[SPLIT])).unwrap().is_none());
    assert_eq!(
        d.push(&unit(2, 2, &[TOP])).unwrap_err(),
        DecodeError::MissingReference
    );
    assert!(d.push(&unit(2, 1, &["1 00011", FLAT])).unwrap().is_none());
    let recovered = d.decode(&unit(2, 2, &[TOP])).unwrap();
    assert_eq!(recovered.y.data(), [128; 512]);
}

#[test]
fn split_prediction_selects_previous_and_current_fields_independently() {
    let mut dec = Decoder::new();
    dec.push(&key(1)).unwrap();
    dec.decode(&unit(1, 2, &["1 1", FLAT])).unwrap();
    // The top field copies the old bottom, adding +3 to its first 8×8.
    dec.push(&unit(2, 1, &["1 1 01 1 1 1 1010 10 10"])).unwrap();
    let f = dec.decode(&unit(2, 2, &[SPLIT])).unwrap();
    for (i, row) in f.y.rows().enumerate() {
        assert_eq!(row[..8], [if i < 16 { 131 } else { 128 }; 8]);
        assert_eq!(row[8..], [128; 8]);
    }
    // A P frame uses distinct fields for even/odd lines of each macroblock.
    let f = dec.decode(&unit(2, 3, &["1 001 01 1 1 1 0 1 1"])).unwrap();
    assert_eq!(f.y.rows().next().unwrap()[..8], [131; 8]);
    assert_eq!(f.y.rows().nth(16).unwrap(), [128; 16]);
}

#[test]
fn b_fields_reorder_by_first_tag_and_reference_both_complete_anchors() {
    let mut d = DisplayDecoder::new();
    d.push(&key(1), 0).unwrap();
    assert_eq!(d.pending_field(), Some(&0));
    d.push(&unit(1, 2, &["1 1", FLAT]), 1).unwrap();
    d.push(&unit(2, 2, &[TOP]), 4).unwrap();
    assert_eq!((d.pending(), d.pending_field()), (Some(&0), Some(&4)));
    let (tag, prior) = d.push(&unit(2, 1, &[TOP]), 5).unwrap().unwrap();
    assert_eq!(tag, 0);
    expect_lines(prior, true);
    // Both B fields read the past bottom and future top. The second
    // must not use the already reconstructed first B field.
    let both = ["1 10 01 1 1 1 0 1 1"];
    assert!(d.push(&unit(3, 1, &both), 2).unwrap().is_none());
    let (tag, f) = d.push(&unit(3, 2, &both), 3).unwrap().unwrap();
    assert_eq!(tag, 2);
    for (plane, level) in [(f.y, 129), (f.cb, 129), (f.cr, 127)] {
        assert!(plane.data().iter().all(|&v| v == level));
    }
    let (tag, future) = d.drain().unwrap();
    assert_eq!(tag, 4);
    assert!(!future.picture.top_field_first);
    assert_eq!(future.cr.data(), [125; 128]);
    assert!(d.drain().is_none());
}

#[test]
fn wrong_partner_truncation_and_sequence_changes_never_publish_partial_pixels() {
    let start = key(1);
    let last = unit(1, 2, &["1 1", FLAT]);
    let mut wrong_time = last.clone();
    wrong_time[5] |= 0x40;
    let mut d = DisplayDecoder::new();
    for bad in [
        wrong_time,
        unit(1, 1, &["1 1", DC]),
        unit(3, 2, &["1 010 01 0 1 1"]),
        last[..last.len() - 1].to_vec(),
        unit(1, 3, &["1 1 0", FLAT]),
    ] {
        d.push(&sample(), 1).unwrap();
        d.push(&start, 2).unwrap();
        assert!(d.push(&bad, 3).is_err());
        assert!(d.pending_field().is_none());
        let (tag, f) = d.drain().unwrap();
        assert_eq!((tag, f.y.height()), (1, 16));
        assert!(d.drain().is_none());
    }
    assert!(d.push(&[start.as_slice(), END].concat(), 4).is_err());
    d.push(&start, 5).unwrap();
    assert!(d.drain().is_none());
    assert_eq!(d.pending_field(), None);
    d.push(&start, 6).unwrap();
    d.discard_reference();
    assert_eq!(d.pending_field(), None);
    d.push(&start, 7).unwrap();
    d.push(&sample(), 8).unwrap();
    assert_eq!(d.drain().unwrap().0, 8);
    d.push(&start, 9).unwrap();
    d.reset();
    assert!(d.push(&last, 10).is_err());
    d.push(&start, 11).unwrap();
    d.push(&[last.as_slice(), END].concat(), 12).unwrap();
    let (tag, f) = d.drain().unwrap();
    assert_eq!(tag, 11);
    expect_lines(f, true);
}

#[test]
fn invalid_field_modes_and_out_of_bounds_filter_footprints_fail_closed() {
    let mut d = Decoder::new();
    for flag in [0x01, 0x40, 0x80] {
        let mut bad = key(1);
        bad[22 + INTRA.len() + 7] |= flag;
        assert_eq!(d.push(&bad).unwrap_err(), DecodeError::InvalidPicture);
    }
    let mut invalid_top_first = sample();
    invalid_top_first[22 + pictures::GROUP.len() + INTRA.len() + 7] |= 0x80;
    assert_eq!(
        d.push(&invalid_top_first).unwrap_err(),
        DecodeError::InvalidPicture
    );
    for (kind, mode) in [
        (2, "1 001 00 1 1"),
        (3, "1 010 11 1 0 1 0"),
        (2, "1 001 01 1 1 010"),
        (2, "1 001 10 0 011 1 1 1 1"),
    ] {
        d.push(&key(1)).unwrap();
        d.decode(&unit(1, 2, &["1 1", FLAT])).unwrap();
        assert_eq!(
            d.push(&unit(kind, 1, &[mode])).unwrap_err(),
            DecodeError::InvalidPicture
        );
    }
}

#[test]
fn mutated_pairs_recover_on_an_independent_sequence() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |x| x.parse::<usize>().unwrap());
    let mut state = 0xc98d_f8e7_2c59_7bd1_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    let inputs = [
        key(1),
        unit(1, 2, &["1 1", FLAT]),
        unit(2, 1, &[SPLIT]),
        unit(2, 2, &[SPLIT]),
        unit(3, 1, &["1 10 01 1 1 1 0 1 1"]),
        unit(3, 2, &["1 10 01 1 1 1 0 1 1"]),
        unit(2, 3, &["1 001 11 1 0 1 0"]),
    ];
    let mut d = DisplayDecoder::new().check_prediction_counts();
    for _ in 0..cases {
        let index = next() % inputs.len();
        for (i, data) in inputs[..index].iter().enumerate() {
            d.push(data, i).unwrap();
        }
        let mut bad = inputs[index].clone();
        for _ in 0..1 + next() % 5 {
            let i = next() % bad.len();
            bad[i] ^= next() as u8;
        }
        if next().is_multiple_of(3) {
            bad.truncate(next() % bad.len());
        }
        if index.is_multiple_of(2) && index < 6 && next().is_multiple_of(2) {
            bad.extend(&inputs[index + 1]);
        }
        let _ = d.push(&bad, index);
        d.push(&inputs[0], 10).unwrap();
        d.push(&inputs[1], 11).unwrap();
        assert_eq!(d.prediction_counts(), Some(Default::default()));
        let (tag, frame) = d.drain().unwrap();
        assert_eq!(tag, 10);
        assert_eq!(frame.cr.data()[..8], [125; 8]);
    }
}

#[test]
fn paired_buffers_are_atomic_and_never_combine_multiple_frames() {
    let a = key(1);
    let b = unit(1, 2, &["1 1", FLAT]);
    let pair = [a.as_slice(), &b].concat();
    let mut dec = Decoder::new();
    expect_lines(dec.decode(&pair).unwrap(), true);
    let mut intra = IntraDecoder::new();
    expect_lines(intra.decode(&pair).unwrap(), true);
    let mut d = DisplayDecoder::new().check_prediction_counts();
    d.push(&a, 1).unwrap();
    // Independently headed pair replaces a prior incomplete first field.
    assert!(d.push(&pair, 2).unwrap().is_none());
    assert_eq!(d.pending(), Some(&2));
    assert_eq!(d.pending_field(), None);
    let predicted = [unit(2, 1, &[TOP]), unit(2, 2, &[BOTTOM])].concat();
    let (tag, f) = d.push(&predicted, 3).unwrap().unwrap();
    assert_eq!(tag, 2);
    expect_lines(f, true);
    assert_eq!(d.prediction_counts().unwrap().macroblocks, 2);
    let same = unit(1, 1, &["1 1", FLAT]);
    for invalid in [
        // A valid first P-field alone must not publish a report for a
        // bundled pair rejected because both fields have the same parity.
        [unit(2, 1, &[TOP]), unit(2, 1, &[TOP])].concat(),
        [&a[..], &same].concat(),
        [&a[..], &b[..b.len() - 1]].concat(),
        [&pair[..], &b].concat(),
        [sample(), sample()].concat(),
        [&a[..], END, &b].concat(),
        [&a[..], &pair].concat(),
    ] {
        assert!(d.push(&invalid, 4).is_err());
        assert_eq!(d.prediction_counts(), Some(Default::default()));
        assert_eq!(d.macroblock_bits(), Some(Default::default()));
        assert_eq!(d.pending_field(), None);
        assert_eq!(d.pending(), Some(&3));
    }
    let (tag, f) = d.drain().unwrap();
    assert_eq!(tag, 3);
    expect_lines(f, true);
}
