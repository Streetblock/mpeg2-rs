//! Hand-built I pictures, independent of the VLC tables and transform code.
#![cfg(feature = "alloc")]

use mpeg2::video::{DecodeError, Decoder, IntraDecoder, MacroblockBits};

mod pictures;
use pictures::{CODING, DC, FLAT, INTRA, pack, picture, sample, sequence};

#[test]
fn oversized_picture_reports_the_parser_limit_and_resets_the_decoder() {
    use mpeg2::video::{MAX_PICTURE_BYTES, Parser, Reject, Step};

    let mut padded = sample();
    padded.resize(MAX_PICTURE_BYTES + 1, 0);
    let mut parser = Parser::with_limit(usize::MAX);
    let Step::Picture(unit) = parser.parse(&padded[..MAX_PICTURE_BYTES], true) else {
        panic!("the exact limit must fit");
    };
    assert_eq!(unit.size, MAX_PICTURE_BYTES);
    assert_eq!(
        parser.parse(&padded, true),
        Step::Skip {
            size: padded.len(),
            reason: Reject::TooLarge,
        }
    );

    let mut decoder = Decoder::new();
    let key = sample();
    decoder.decode(&key).unwrap();
    assert_eq!(
        decoder.decode(&padded).unwrap_err(),
        DecodeError::InvalidPicture
    );
    assert_eq!(
        decoder.decode(&key[unit.picture_offset..]).unwrap_err(),
        DecodeError::InvalidPicture
    );
    assert_eq!(
        decoder.decode(&key).unwrap().y.rows().next().unwrap(),
        [129; 16]
    );
}

#[test]
fn slice_header_alignment_preserves_pixels_and_macroblock_lengths() {
    // H.262 §6.2.4. Each extra_information_slice entry advances nine bits.
    let mut decoder = Decoder::new().check_prediction_counts();
    for extra in 0..8 {
        let header = format!("00010 1 1 0 000000 {}0", "1 10101010 ".repeat(extra));
        let mut data = sequence(64, 16);
        data.extend(picture(1, &[&header, &["1 1", DC].concat().repeat(4)]));
        let frame = decoder.decode(&data).unwrap();
        for (plane, n, levels) in [
            (frame.y, 16, [129, 130, 131, 132]),
            (frame.cb, 8, [130, 132, 134, 136]),
            (frame.cr, 8, [125, 122, 119, 116]),
        ] {
            for row in plane.rows() {
                for (block, level) in row.chunks_exact(n).zip(levels) {
                    assert!(block.iter().all(|&x| x == level));
                }
            }
        }
        let lengths = decoder.macroblock_bits().unwrap();
        assert_eq!((lengths.coded, lengths.maximum), (4, 34));
    }
}

#[test]
fn fractional_dc_preserves_mismatch_before_a_flat_macroblock() {
    let mut decoder = IntraDecoder::new();
    for scan in [0, 0x04] {
        let mut coding = CODING.to_vec();
        coding[6] |= 0x04; // Nine-bit DC precision.
        coding[7] |= scan;
        let mut data = sequence(32, 16);
        data.extend(INTRA);
        data.extend(coding);
        data.extend([0, 0, 1, 1]);
        data.extend(pack(&["00010 0 1 1", DC, "1 1", DC]));
        let frame = decoder.decode(&data).unwrap();
        for (y, row) in frame.y.rows().enumerate() {
            // +1 at this precision gives 128.5. The (7, 7) mismatch
            // term alternates in sign. The next +1 gives exactly 129.
            for (x, &sample) in row[..16].iter().enumerate() {
                assert_eq!(sample, 128 + u8::from((x + y) % 2 == 0));
            }
            assert_eq!(row[16..], [129; 16]);
        }
    }
}

#[test]
fn macroblock_exceptions_are_per_row_across_slice_boundaries() {
    // Six DC codes, 6 × 32 escape-coded AC levels and six EOBs = 4636 bits.
    let mut long = String::new();
    for block in 0..6 {
        long.push_str(if block < 4 { "100" } else { "00" });
        long.push_str(&"000001 000000 000001101011".repeat(32));
        long.push_str("10");
    }
    let mut data = sequence(48, 32);
    data.extend(picture(1, &["00010 0 1 1", &long, "1 1", &long]));
    // The third address starts a new slice in the same row. The three
    // address bits and the intra flag count, the slice header does not.
    data.extend([0, 0, 1, 1]);
    data.extend(pack(&["00010 0 010 1", &long]));
    let partial = data.len();
    data.extend([0, 0, 1, 2]);
    data.extend(pack(&["00010 0 1 1", &long, "1 1", &long, "1 1", FLAT]));

    let mut ordinary = Decoder::new();
    let mut checked = Decoder::new().check_prediction_counts();
    let reference = ordinary.decode(&data).unwrap();
    let frame = checked.decode(&data).unwrap();
    for (plane, expected) in [
        (frame.y, reference.y),
        (frame.cb, reference.cb),
        (frame.cr, reference.cr),
    ] {
        assert_eq!(plane.data(), expected.data());
    }
    assert_eq!(ordinary.macroblock_bits(), None);
    assert_eq!(
        checked.macroblock_bits(),
        Some(MacroblockBits {
            coded: 6,
            maximum: 4640,
            over_limit: 5,
            violations: 1,
        })
    );
    assert_eq!(
        checked.decode(&data[..partial]).unwrap_err(),
        DecodeError::Coverage
    );
    assert_eq!(checked.macroblock_bits(), Some(MacroblockBits::default()));
}

#[test]
fn prediction_continues_across_macroblocks_and_restarts_at_each_slice() {
    // The second row is split into two slices. The second slice starts
    // at column 1, coded as address increment 2 (011).
    let mut input = sequence(30, 26);
    input.extend(picture(1, &["00010 0 1 1", DC, "1 01 00011", DC]));
    input.extend([0, 0, 1, 2]);
    input.extend(pack(&["00010 0 1 1", DC]));
    input.extend([0, 0, 1, 2]);
    input.extend(pack(&["00010 0 011 1", DC]));
    let mut decoder = IntraDecoder::new();
    let f = decoder.decode(&input).unwrap();
    for (p, first, second, side) in [
        (f.y, 129, 130, 16),
        (f.cb, 130, 132, 8),
        (f.cr, 125, 122, 8),
    ] {
        assert_eq!(
            (p.width(), p.height(), p.stride()),
            (30 * side / 16, 26 * side / 16, 2 * side)
        );
        for (i, row) in p.rows().enumerate() {
            assert_eq!(row.len(), p.width());
            assert!(row[..side].iter().all(|&b| b == first));
            assert!(
                row[side..]
                    .iter()
                    .all(|&b| b == if i < side { second } else { first })
            );
        }
    }
}

#[test]
fn concealment_vectors_precede_dc_but_do_not_predict_intra_samples() {
    let mut decoder = IntraDecoder::new();
    let mut header = sequence(16, 16);
    header.extend(INTRA);
    // Forward f_code=(2,3) with one and two residual bits respectively.
    header.extend([0, 0, 1, 0xb5, 0x82, 0x3f, 0xf3, 0x61, 0x80, 0, 0, 1, 1]);
    for vector in ["1 1", "010 1 00000011001 10"] {
        let data = [&header[..], &pack(&["00010 0 1 1", vector, "1", DC])].concat();
        let f = decoder.decode(&data).unwrap();
        assert_eq!(f.y.data(), [129; 256]);
    }
    let bad = [&header[..], &pack(&["00010 0 1 1 1 1 0", DC])].concat();
    assert_eq!(
        decoder.decode(&bad).unwrap_err(),
        DecodeError::InvalidPicture
    );
}

#[test]
fn field_dct_in_a_frame_interleaves_only_the_luma_blocks() {
    let mut input = sequence(16, 32);
    input[17] = 0x82;
    input.extend(INTRA);
    input.extend([0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0, 0]);
    input.extend([0, 0, 1, 1]);
    input.extend(pack(&[
        "00010 0 1 1 1",
        "10010 10010 00110 10010 101010 100010",
    ]));
    input.extend([0, 0, 1, 2]);
    input.extend(pack(&["00010 0 1 1 0", FLAT]));
    let mut decoder = IntraDecoder::new();
    let f = decoder.decode(&input).unwrap();
    for (i, row) in f.y.rows().enumerate() {
        assert_eq!(row, [if i < 16 && i % 2 == 1 { 129 } else { 128 }; 16]);
    }
    for (plane, value) in [(f.cb, 130), (f.cr, 125)] {
        assert!(plane.rows().take(8).flatten().all(|&s| s == value));
    }
}

#[test]
fn matrix_downloads_persist_until_a_new_sequence() {
    // Run 0, level +1, EOB in Table B.14. A larger weight at (0,1)
    // increases the AC contrast on the first luma block only.
    let mut ac = picture(
        1,
        &["00010 0 1 1", "100 110 10 10010 10010 10010 0010 0010"],
    );
    let mut decoder = IntraDecoder::new();
    let seq = sequence(16, 16);
    let mut decode = |input: &[u8]| {
        decoder
            .decode(input)
            .unwrap()
            .y
            .rows()
            .next()
            .unwrap()
            .to_vec()
    };
    let initial = decode(&[&seq[..], &ac].concat());
    let matrix = "00001000".to_owned() + &"10000000".repeat(63);
    let ext = [&[0, 0, 1, 0xb5][..], &pack(&["0011 1", &matrix, "0 0 0"])].concat();
    let offset = INTRA.len() + CODING.len();
    let updated = decode(&[&ac[..offset], &ext, &ac[offset..]].concat());
    assert!(updated[0] > initial[0] && updated[7] < initial[7]);
    assert_eq!(decode(&ac), updated);
    assert_eq!(decode(&[&seq[..], &ac].concat()), initial);
    // Sequence header: the load flag follows 62 bits. The final matrix
    // bit is followed by load_non_intra_quantiser_matrix = 0.
    let mut custom = seq[..11].to_vec();
    custom.extend(pack(&["100000 1", &matrix, "0"]));
    custom.extend(&seq[12..]);
    custom.append(&mut ac);
    assert_eq!(decode(&custom), updated);
}

#[test]
fn malformed_matrix_extensions_never_change_a_later_picture() {
    let mut decoder = IntraDecoder::new();
    let empty = &[0, 0, 1, 0xb5, 0x30];
    let seq = sequence(16, 16);
    let pic = picture(1, &["00010 0 1 1", DC]);
    let offset = INTRA.len() + CODING.len();
    for bad in [
        [&seq[..], empty, &pic].concat(),
        [&seq[..], &pic[..offset], empty, &[0xff], &pic[offset..]].concat(),
        [
            &seq[..],
            &pic[..offset],
            &[0, 0, 1, 0xb5, 0x38, 0x40],
            &pic[offset..],
        ]
        .concat(),
        [&seq[..], &pic, empty].concat(),
    ] {
        assert!(decoder.decode(&bad).is_err());
        assert!(decoder.decode(&sample()).is_ok());
    }
}

#[test]
fn missing_overlapping_and_overlong_macroblocks_never_escape() {
    let mut decoder = IntraDecoder::new();
    let good = sample();
    for i in 0..good.len() {
        assert!(decoder.decode(&good[..i]).is_err(), "accepted {i} bytes");
    }
    let one = picture(1, &["00010 0 1 1", FLAT]);
    for data in [
        [&sequence(32, 16)[..], &one].concat(),
        [&good[..], &[0, 0, 1, 1], &pack(&["00010 0 1 1", DC])].concat(),
        [&good[..], &[0x80]].concat(),
        [&sequence(16, 16)[..], &picture(1, &["00010 0 011 1", DC])].concat(),
    ] {
        assert_eq!(decoder.decode(&data).unwrap_err(), DecodeError::Coverage);
    }
    for fields in [
        "00010 0 1 01 00000",                         // Zero quantiser code.
        "00010 0 1 1 100 000001 111111 000000000001", // AC index 64.
        "00010 0 1 1 1111110 11111111",               // Predicted DC out of range.
    ] {
        let data = [&sequence(16, 16)[..], &picture(1, &[fields, FLAT])].concat();
        assert_eq!(decoder.decode(&data).unwrap_err(), DecodeError::InvalidVlc);
    }
    assert!(decoder.decode(&good).is_ok());
    decoder.reset();
    assert!(decoder.decode(&one).is_err());
    assert!(decoder.decode(&[&good[..], &one].concat()).is_err());
    assert!(decoder.decode(&good).is_ok());
}

#[test]
fn mutations_are_bounded_and_recover_with_a_fresh_intra_sequence() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |x| x.parse::<usize>().unwrap());
    let mut seed = 0x75ed_870d_dc3f_a79d_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut decoder = IntraDecoder::default();
    let good = sample();
    for i in 0..cases {
        let mut bytes = good.clone();
        let base = if i % 2 == 0 { 0 } else { good.len() - 5 };
        for _ in 0..1 + random() % 8 {
            let at = base + random() % (bytes.len() - base);
            bytes[at] ^= random() as u8;
        }
        if i % 7 == 0 {
            bytes.truncate(random() % bytes.len());
        }
        if i % 3 == 0 {
            bytes.extend((0..random() % 64).map(|_| random() as u8));
        }
        if let Ok(frame) = decoder.decode(&bytes) {
            assert!(frame.y.data().len() <= 720 * 576);
            for p in [frame.y, frame.cb, frame.cr] {
                assert_eq!(p.rows().count(), p.height());
                assert!(p.rows().all(|row| row.len() == p.width()));
            }
        }
        let fresh = decoder.decode(&good).unwrap();
        assert_eq!(fresh.y.data(), [129; 256]);
    }
}
