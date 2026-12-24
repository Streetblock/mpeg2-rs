//! Hand-built I pictures, independent of the VLC tables and transform code.
#![cfg(feature = "alloc")]

use mpeg2::video::{DecodeError, IntraDecoder};

const GROUP: &[u8] = &[0, 0, 1, 0xb8, 0, 8, 0, 0x40];
const INTRA: &[u8] = &[0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8];
const CODING: &[u8] = &[0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80];
// Four luma blocks (+1 then unchanged), Cb +2 and Cr -3.
const DC: &str = "00110 10010 10010 10010 101010 100010";
const FLAT: &str = "10010 10010 10010 10010 0010 0010";

fn pack(fields: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (i, b) in fields
        .iter()
        .flat_map(|f| f.bytes())
        .filter(|&b| b != b' ')
        .enumerate()
    {
        assert!(matches!(b, b'0' | b'1'));
        if i % 8 == 0 {
            bytes.push(0);
        }
        bytes[i / 8] |= (b - b'0') << (7 - i % 8);
    }
    bytes
}

fn sequence(width: u16, height: u16) -> Vec<u8> {
    vec![
        0,
        0,
        1,
        0xb3,
        (width >> 4) as u8,
        ((width << 4) | (height >> 8)) as u8,
        height as u8,
        0x13,
        9,
        0xc4,
        0x23,
        0x80,
        0,
        0,
        1,
        0xb5,
        0x14,
        0x8a,
        0,
        1,
        0,
        0,
    ]
}

fn picture(row: u8, payload: &[&str]) -> Vec<u8> {
    [INTRA, CODING, &[0, 0, 1, row], &pack(payload)].concat()
}

fn sample() -> Vec<u8> {
    [
        sequence(16, 16).as_slice(),
        GROUP,
        &picture(1, &["00010 0 1 1", DC]),
    ]
    .concat()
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
