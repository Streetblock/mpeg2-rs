//! Hand-built P pictures. No external decoder or media files required.
#![cfg(feature = "alloc")]

use mpeg2::video::{DecodeError, Decoder, IntraDecoder, PredictionPosition};
mod pictures;
use pictures::{DC, FLAT, pack, picture, sample, sequence};

const P: &[u8] = &[0, 0, 1, 0, 0, 0x57, 0xff, 0xfb, 0x80];
const CODING: &[u8] = &[0, 0, 1, 0xb5, 0x81, 0x1f, 0xf3, 0x41, 0x80];
const COPY: &str = "1 001 1 1"; // address 1, forward only, zero difference
const PLUS: &str = "1 01 1010 10 10"; // implicit zero motion, CBP=32, level +1, EOB

fn predicted(fields: &[&str]) -> Vec<u8> {
    let mut slice = vec!["01000 0"];
    slice.extend_from_slice(fields);
    [P, CODING, &[0, 0, 1, 1], &pack(&slice)].concat()
}

fn three() -> Vec<u8> {
    // Successive macroblocks are Y=129/130/131, Cb=130/132/134, Cr=125/122/119.
    let mut input = sequence(48, 16);
    input.extend(picture(1, &["00010 0 1 1", DC, "1 1", DC, "1 1", DC]));
    input
}

#[test]
fn bit_lengths_include_address_escapes_but_exclude_skipped_positions() {
    let mut dec = Decoder::new().check_prediction_counts();
    dec.decode(&three()).unwrap();
    dec.decode(&predicted(&[COPY, "011 001 1 1"])).unwrap();
    let lengths = dec.macroblock_bits().unwrap();
    assert_eq!((lengths.coded, lengths.maximum), (2, 8));
    assert_eq!(dec.prediction_counts().unwrap().macroblocks, 3);

    let mut wide = sequence(560, 16);
    wide.extend(picture(1, &["01000 0", &["1 1", FLAT].concat().repeat(35)]));
    dec.decode(&wide).unwrap();
    dec.decode(&predicted(&[COPY, "00000001000", COPY]))
        .unwrap();
    let lengths = dec.macroblock_bits().unwrap();
    assert_eq!((lengths.coded, lengths.maximum), (2, 17));
    assert_eq!(dec.prediction_counts().unwrap().macroblocks, 35);
    dec.reset();
    assert_eq!(dec.macroblock_bits(), Some(Default::default()));
}

#[test]
fn prediction_limit_distinguishes_skip_zero_motion_and_intra_at_the_same_position() {
    let mut dec = Decoder::new().check_prediction_counts();
    dec.decode(&three()).unwrap();
    // Keep only the centre macroblock predicted. Repeated headers preserve
    // the reference, and implicit zero motion with a residual also counts.
    let intra = "1 00011";
    let copy = predicted(&[intra, FLAT, COPY, intra, FLAT]);
    let skip = predicted(&[intra, FLAT, "011 00011", FLAT]);
    let residual = predicted(&[intra, FLAT, PLUS, intra, FLAT]);
    for i in 1..=131 {
        dec.decode(&copy).unwrap();
        let report = dec.prediction_counts().unwrap();
        assert_eq!((report.macroblocks, report.maximum), (3, i));
        assert_eq!((report.violations, report.indeterminate), (0, 0));
    }
    dec.decode(&[sequence(48, 16), skip.clone()].concat())
        .unwrap();
    assert_eq!(dec.prediction_counts().unwrap().maximum, 131);
    dec.decode(&residual).unwrap();
    for n in 0..=300 {
        let report = dec.prediction_counts().unwrap();
        assert_eq!((report.maximum, report.violations), (132, 1));
        assert_eq!(
            report.first_violation,
            Some(PredictionPosition {
                column: 1,
                row: 0,
                picture_structure: 3,
            })
        );
        dec.decode(if n == 0 { &skip } else { &copy }).unwrap();
    }
    dec.decode(&predicted(&[COPY, intra, DC, COPY])).unwrap();
    let report = dec.prediction_counts().unwrap();
    assert_eq!(
        (report.maximum, report.violations, report.first_violation),
        (1, 0, None)
    );
}

#[test]
fn prediction_counts_do_not_follow_motion_or_infer_known_history_from_known_pixels() {
    let intra = "1 00011";
    // Start with just the middle position missing. A half-sample shift
    // leaves unknown pixels on the left, while the count at that position
    // is already known.
    let mut d = Decoder::new().check_prediction_counts();
    let start = [sequence(48, 16), predicted(&[intra, DC, COPY, intra, DC])].concat();
    assert_eq!(d.decode(&start).unwrap_err(), DecodeError::MissingReference);
    assert_eq!(d.prediction_counts().unwrap().indeterminate, 1);
    let shifted = predicted(&["1 001 010 1", intra, DC, intra, DC]);
    assert_eq!(
        d.decode(&shifted).unwrap_err(),
        DecodeError::MissingReference
    );
    let report = d.prediction_counts().unwrap();
    assert_eq!((report.maximum, report.indeterminate), (1, 0));
    // The following fully predicted picture has no intra resets.
    assert_eq!(
        d.decode(&predicted(&[COPY, COPY, COPY])).unwrap_err(),
        DecodeError::MissingReference
    );
    assert_eq!(d.prediction_counts().unwrap().maximum, 2);

    // Conversely, replace the missing middle section by predicting from
    // the intact right side. Table B.10, f_code=6 and residual=31 give
    // +32 half-samples. All pixels are available but the count at the
    // middle position still depends on pictures before random access.
    d.reset();
    assert_eq!(d.decode(&start).unwrap_err(), DecodeError::MissingReference);
    let mut from_right = predicted(&[intra, DC, "1 001 010 11111 1", intra, DC]);
    from_right[P.len() + 4] = 0x86;
    d.decode(&from_right).unwrap();
    let report = d.prediction_counts().unwrap();
    assert_eq!((report.maximum, report.indeterminate), (2, 1));
}

#[test]
fn refresh_follows_half_pel_dependencies_across_macroblock_boundaries() {
    let mut d = Decoder::new();
    let mut complete = Decoder::new();
    complete.decode(&three()).unwrap();
    // Start with just the middle column missing. One half-pel shift
    // spreads the gap to the last sample of column 0. Shift it back to
    // the first sample of column 1, then move past that sample entirely.
    let intra = "1 00011";
    let units = [
        [sequence(48, 16), predicted(&[intra, DC, COPY, intra, DC])].concat(),
        predicted(&["1 001 010 1", intra, DC, intra, DC]),
        predicted(&[intra, DC, "1 001 011 1", intra, DC]),
        predicted(&[intra, DC, "1 001 0010 1", intra, DC]),
    ];
    for (i, unit) in units.iter().enumerate() {
        let reference = complete.decode(unit).unwrap();
        let result = d.decode(unit);
        if i < 3 {
            assert_eq!(result.unwrap_err(), DecodeError::MissingReference);
        } else {
            let frame = result.unwrap();
            assert_eq!(frame.y.data(), reference.y.data());
            assert_eq!(frame.cb.data(), reference.cb.data());
            assert_eq!(frame.cr.data(), reference.cr.data());
        }
    }
}

#[test]
fn skips_and_residuals_preserve_missing_samples_until_they_are_replaced() {
    let mut d = Decoder::new();
    let intra = "1 00011";
    let edges = predicted(&[intra, DC, "011 00011", FLAT]);
    let start = [sequence(48, 16), edges.clone()].concat();
    // A skip predicts from the same position, even on the first picture.
    for p in [start, edges.clone(), predicted(&[COPY, PLUS, COPY])] {
        assert_eq!(d.decode(&p).unwrap_err(), DecodeError::MissingReference);
    }
    let middle = predicted(&[COPY, intra, DC, COPY]);
    assert_eq!(d.decode(&middle).unwrap().y.data()[16], 129);
    d.discard_reference();
    assert_eq!(
        d.decode(&middle).unwrap_err(),
        DecodeError::MissingReference
    );
    let recovered = d.decode(&edges).unwrap();
    assert_eq!(recovered.y.data()[16], 129);
    assert_eq!(recovered.cb.data()[8], 130);
    assert_eq!(recovered.cr.data()[8], 125);
}

#[test]
fn stationary_p_run_copies_both_middle_blocks_only_after_refresh() {
    let mut dec = Decoder::new().check_prediction_counts();
    let edges = predicted(&["1 00011", FLAT, "010 00011", FLAT]);
    let start = [sequence(64, 16), edges.clone()].concat();
    for p in [&start, &edges] {
        assert_eq!(dec.decode(p).unwrap_err(), DecodeError::MissingReference);
        assert_eq!(dec.prediction_counts().unwrap().indeterminate, 2);
    }
    let middle = predicted(&[COPY, "1 00011", DC, "1 00011", DC, COPY]);
    dec.decode(&middle).unwrap();
    let frame = dec.decode(&edges).unwrap();
    for (plane, n, first, second) in [
        (frame.y, 16, 129, 130),
        (frame.cb, 8, 130, 132),
        (frame.cr, 8, 125, 122),
    ] {
        for row in plane.rows() {
            for (block, value) in row.chunks_exact(n).zip([128, first, second, 128]) {
                assert!(block.iter().all(|&x| x == value));
            }
        }
    }
    assert_eq!(dec.macroblock_bits().unwrap().coded, 2);
    assert_eq!(dec.prediction_counts().unwrap().indeterminate, 0);
}

#[test]
fn signed_half_pels_and_skipped_macroblocks_reset_motion() {
    let mut dec = Decoder::new();
    for (last, y, cb, cr) in [
        ("011 001 1 1", 131, 134, 119),     // zero after a skip
        ("011 001 00011 1", 130, 133, 121), // -3 after a skip
    ] {
        dec.decode(&three()).unwrap();
        // +3 horizontal luma half samples, +1 chroma half sample.
        let frame = dec.decode(&predicted(&["1 001 00010 1", last])).unwrap();
        for row in frame.y.rows() {
            assert_eq!(row[..14], [129; 14]);
            assert_eq!(row[14..32], [130; 18]);
            assert_eq!(row[32], y);
            assert_eq!(row[33..], [131; 15]);
        }
        for row in frame.cb.rows() {
            assert_eq!((row[6], row[7], row[16]), (130, 131, cb));
            assert_eq!(row[8..16], [132; 8]);
        }
        for row in frame.cr.rows() {
            assert_eq!((row[6], row[7], row[16]), (125, 124, cr));
            assert_eq!(row[8..16], [122; 8]);
        }
    }
}

#[test]
fn motion_continues_across_coded_blocks_and_restarts_at_a_slice() {
    let mut dec = Decoder::new();
    dec.decode(&three()).unwrap();
    // f_code horizontal=2, motion_code=+1 and residual=1 give +2.
    let mut input = predicted(&["1 001 010 1 1", COPY]);
    input[P.len() + 4] = 0x82;
    input.extend([0, 0, 1, 1]);
    input.extend(pack(&["01000 0 010 001 1 1"])); // column 2, fresh predictor
    let f = dec.decode(&input).unwrap();
    for row in f.y.rows() {
        assert_eq!(row[..15], [129; 15]);
        assert_eq!(row[15..31], [130; 16]);
        assert_eq!(row[31..], [131; 17]);
    }
}

#[test]
fn coded_residuals_accumulate_with_clipping_and_swap_two_buffers() {
    let mut dec = Decoder::new();
    let first = dec.decode(&sample()).unwrap().y.data().as_ptr();
    // CBP=32, +1 in luma block 0. Scale 16 gives +3 at every sample.
    let inc = predicted(&[PLUS]);
    let second = dec.decode(&inc).unwrap().y.data().as_ptr();
    assert_ne!(first, second);
    for i in 2..=48 {
        let f = dec.decode(&inc).unwrap();
        assert_eq!(f.y.data().as_ptr(), if i % 2 == 0 { first } else { second });
        for (line, row) in f.y.rows().enumerate() {
            let value = if line < 8 {
                (129 + 3 * i).min(255) as u8
            } else {
                129
            };
            assert_eq!(row[..8], [value; 8]);
            assert_eq!(row[8..], [129; 8]);
        }
        assert_eq!(f.cb.data(), [130; 64]);
        assert_eq!(f.cr.data(), [125; 64]);
    }
    // Quantised forward + pattern, scale 32, CBP=3, opposite chroma signs.
    let chroma = predicted(&["1 00010 10000 1 1 001101 11 10 10 10"]);
    for i in 1..=24 {
        let f = dec.decode(&chroma).unwrap();
        assert_eq!(f.cb.data(), [(130_i16 - i * 6).max(0) as u8; 64]);
        assert_eq!(f.cr.data(), [(125_i16 + i * 6).min(255) as u8; 64]);
    }
}

#[test]
fn intra_macroblocks_in_p_reset_dc_after_prediction_or_skip() {
    let mut dec = Decoder::new();
    for middle in ["1 001 1 1 1", "011"] {
        dec.decode(&three()).unwrap();
        let f = dec
            .decode(&predicted(&["1 00011", DC, middle, "00011", DC]))
            .unwrap();
        for row in f.y.rows() {
            assert_eq!(row[..16], [129; 16]);
            assert_eq!(row[16..32], [130; 16]);
            assert_eq!(row[32..], [129; 16]);
        }
    }
}

#[test]
fn sequence_and_picture_inter_matrices_control_the_next_reference() {
    let mut dec = Decoder::new();
    let inter = "00100000".repeat(64); // weight 32 doubles residuals
    let mut seq = sequence(16, 16);
    seq[11] |= 1;
    seq.splice(12..12, pack(&[&inter]));
    seq.extend(picture(1, &["00010 0 1 1", DC]));
    dec.decode(&seq).unwrap();
    let inc = predicted(&[PLUS]);
    assert_eq!(dec.decode(&inc).unwrap().y.data()[0], 135);
    let mut next = inc.clone();
    let offset = P.len() + CODING.len();
    let matrix = [&[0, 0, 1, 0xb5][..], &pack(&["0011 0 1", &inter, "00"])].concat();
    next.splice(offset..offset, matrix);
    dec.decode(&sample()).unwrap();
    assert_eq!(dec.decode(&inc).unwrap().y.data()[0], 132);
    assert_eq!(dec.decode(&next).unwrap().y.data()[0], 138);
    assert_eq!(dec.decode(&inc).unwrap().y.data()[0], 144);
    // Repeated sequence header resets matrices but preserves the reference.
    assert_eq!(
        dec.decode(&[sequence(16, 16), inc].concat())
            .unwrap()
            .y
            .data()[0],
        147
    );
}

#[test]
fn loss_errors_and_sequence_boundaries_never_reuse_stale_pixels() {
    let mut dec = Decoder::new();
    let copy = predicted(&[COPY]);
    let refresh = predicted(&["1 00011", FLAT]);
    let mut keyframes = IntraDecoder::new();
    keyframes.decode(&sample()).unwrap();
    assert_eq!(keyframes.decode(&copy).unwrap_err(), DecodeError::NotIntra);
    dec.decode(&sample()).unwrap();
    dec.discard_reference();
    assert_eq!(
        dec.decode(&copy).unwrap_err(),
        DecodeError::MissingReference
    );
    assert_eq!(dec.decode(&refresh).unwrap().y.data(), [128; 256]);
    assert_eq!(dec.decode(&copy).unwrap().y.data(), [128; 256]);
    for bad in [
        predicted(&["1 001 011 1"]),                                 // left edge
        predicted(&["1 001 1 010"]),                                 // bottom edge
        predicted(&["1 01 1010 000001 111111 000000000001 110 10"]), // scan overflow
        predicted(&["1 00001 00000"]),                               // zero quantiser
        predicted(&["1 01 000000001"]),                              // CBP zero
        predicted(&["1 01 1010 10"]),                                // missing EOB
        predicted(&[PLUS, COPY]),                                    // excess column
    ] {
        dec.decode(&sample()).unwrap();
        assert!(dec.decode(&bad).is_err());
        assert_eq!(
            dec.decode(&copy).unwrap_err(),
            DecodeError::MissingReference
        );
        assert!(dec.decode(&refresh).is_ok());
    }
    dec.decode(&[&copy[..], &[0, 0, 1, 0xb7]].concat()).unwrap();
    let with_header = [sequence(16, 16).as_slice(), &copy].concat();
    assert_eq!(
        dec.decode(&with_header).unwrap_err(),
        DecodeError::MissingReference
    );
    dec.decode(&sample()).unwrap();
    let resized = [sequence(14, 14).as_slice(), &copy].concat();
    assert_eq!(
        dec.decode(&resized).unwrap_err(),
        DecodeError::MissingReference
    );
    dec.reset();
    assert_eq!(dec.decode(&copy).unwrap_err(), DecodeError::InvalidPicture);
}

#[test]
fn a_new_group_cannot_start_by_copying_the_previous_group() {
    let mut dec = Decoder::new();
    dec.decode(&sample()).unwrap();
    let copy = predicted(&[COPY]);
    let invalid = [pictures::GROUP, &copy].concat();
    assert_eq!(
        dec.decode(&invalid).unwrap_err(),
        DecodeError::InvalidPicture
    );
    assert_eq!(
        dec.decode(&copy).unwrap_err(),
        DecodeError::MissingReference
    );
    dec.decode(&sample()).unwrap();
    assert_eq!(dec.decode(&copy).unwrap().y.data(), [129; 256]);
}

#[test]
fn only_an_ordinary_b_picture_preserves_the_reference() {
    // Two zero motion vectors, no residual.
    let b = [
        0, 0, 1, 0, 0, 0x5f, 0xff, 0xfb, 0xb8, 0, 0, 1, 0xb5, 0x81, 0x11, 0x13, 0x41, 0x80, 0, 0,
        1, 1, 0x13, 0x78,
    ];
    let mut dec = Decoder::new();
    dec.decode(&sample()).unwrap();
    let copy = predicted(&[COPY]);
    // Only the future anchor exists, but this B-picture needs both.
    assert_eq!(dec.decode(&b).unwrap_err(), DecodeError::MissingReference);
    assert_eq!(dec.decode(&copy).unwrap().y.data(), [129; 256]);
    for header in [pictures::GROUP, &sequence(16, 16)] {
        dec.decode(&sample()).unwrap();
        let invalid = [header, &b].concat();
        assert_eq!(
            dec.decode(&invalid).unwrap_err(),
            DecodeError::InvalidPicture
        );
        assert_eq!(
            dec.decode(&copy).unwrap_err(),
            DecodeError::MissingReference
        );
    }
}

#[test]
fn malformed_skips_and_explicit_motion_in_progressive_sequences_fail_closed() {
    let mut dec = Decoder::new();
    for bad in [
        predicted(&[COPY, "010 001 1 1"]), // skips beyond last column
        predicted(&[COPY, "011"]),         // no final coded block
        predicted(&["011 001 1 1", COPY]), // missing first block
        predicted(&[COPY, COPY]),          // missing last block
    ] {
        dec.decode(&three()).unwrap();
        assert!(dec.decode(&bad).is_err());
    }
    for motion_type in ["01", "11"] {
        dec.decode(&sample()).unwrap();
        let mut field = predicted(&["1 001", motion_type, "1 1"]);
        field[P.len() + 7] &= !0x40; // explicit frame_motion_type
        assert_eq!(dec.decode(&field).unwrap_err(), DecodeError::InvalidPicture);
        assert_eq!(
            dec.decode(&predicted(&[COPY])).unwrap_err(),
            DecodeError::MissingReference
        );
    }
}

#[test]
fn mutated_pictures_are_bounded_and_recover_with_a_fresh_sequence() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |x| x.parse::<usize>().unwrap());
    let mut seed = 0x945a_6792_ef23_adc1_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut dec = Decoder::new().check_prediction_counts();
    let key = three();
    let good = predicted(&["1 001 00010 1", PLUS, "1 00011", DC]);
    let skipped = predicted(&[PLUS, "011 001 00011 1"]);
    for i in 0..cases {
        let mut bytes = if i % 2 == 0 {
            good.clone()
        } else {
            skipped.clone()
        };
        let base = if i % 3 == 0 {
            0
        } else {
            P.len() + CODING.len() + 4
        };
        for _ in 0..1 + random() % 6 {
            let at = base + random() % (bytes.len() - base);
            bytes[at] ^= random() as u8;
        }
        if i % 5 == 0 {
            bytes.truncate(random() % bytes.len());
        }
        if i % 7 == 0 {
            bytes.extend((0..random() % 24).map(|_| random() as u8));
        }
        dec.decode(&key).unwrap();
        if let Ok(frame) = dec.decode(&bytes) {
            assert_eq!(frame.y.data().len(), 48 * 16);
            assert_eq!(frame.cb.data().len(), 24 * 8);
            assert_eq!(frame.cr.data().len(), 24 * 8);
        }
        dec.decode(&key).unwrap();
        assert_eq!(dec.decode(&good).unwrap().y.data()[16], 133);
        assert_eq!(dec.prediction_counts().unwrap().maximum, 1);
    }
}
