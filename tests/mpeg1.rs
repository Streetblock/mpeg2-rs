//! MPEG-1 reconstruction and recovery at the public decoder boundary.
#![cfg(feature = "alloc")]
use mpeg2::video::{DecodeError, Decoder, DisplayDecoder, IntraDecoder, Parser, Step};

#[path = "pictures/mpeg1.rs"]
mod mpeg1;
#[allow(dead_code)]
mod pictures;
use mpeg1::{D_ONLY, HEADER, IPB, SPACING, stream};
use pictures::{DC, FLAT, INTRA, pack};

fn header(width: u16, height: u16) -> Vec<u8> {
    let mut seq = pictures::sequence(width, height);
    seq.truncate(12);
    seq[11] |= 4; // constrained_parameters_flag
    seq
}

fn key(columns: usize, rows: usize) -> Vec<u8> {
    let mut data = header(columns as u16 * 16, rows as u16 * 16);
    data.extend(INTRA);
    data.extend([0, 0, 1, 1]);
    let mut fields = vec!["01000 0"];
    for index in 0..columns * rows {
        // Keep Cr in range even at 48 columns. Only Y continues to rise.
        let ramp = if index < 32 {
            DC
        } else {
            "00110 10010 10010 10010 0010 0010"
        };
        fields.extend(["1 1", ramp]);
    }
    data.extend(pack(&fields));
    data
}

fn forward(full_pel: bool, payload: &[&str]) -> Vec<u8> {
    let mut p = IPB.pictures[1][..13].to_vec();
    p[7] |= u8::from(full_pel) << 2;
    p.extend(pack(payload));
    p
}

#[test]
fn own_ipb_and_d_streams_match_all_samples_and_display_tags() {
    for probe in [&IPB, &D_ONLY] {
        let bytes = stream(probe);
        let mut input = bytes.as_slice();
        let mut parser = Parser::new();
        let mut decoder = DisplayDecoder::new().check_prediction_counts();
        let mut expected = probe.expected.iter();
        let mut check = |tag: usize, f: mpeg2::video::Frame<'_>| {
            let &(coded, kind, levels) = expected.next().unwrap();
            assert_eq!(
                (tag, f.picture.coding_type),
                (coded, kind),
                "{}",
                probe.name
            );
            for (p, value) in [f.y, f.cb, f.cr].into_iter().zip(levels) {
                assert!(p.rows().flatten().all(|&sample| sample == value));
            }
        };
        for coded in 0..probe.pictures.len() {
            let Step::Picture(unit) = parser.parse(input, true) else {
                panic!("missing picture")
            };
            let (au, remaining) = input.split_at(unit.size);
            input = remaining;
            if let Some((tag, frame)) = decoder.push(au, coded).unwrap() {
                check(tag, frame);
            }
            assert_eq!(decoder.prediction_counts(), Some(Default::default()));
            assert_eq!(decoder.macroblock_bits(), Some(Default::default()));
            if unit.picture.coding_type == 4 {
                assert!(decoder.pending().is_none());
            }
        }
        if let Some((tag, frame)) = decoder.drain() {
            check(tag, frame);
        }
        assert!(input.is_empty() && expected.next().is_none());
        assert!(decoder.drain().is_none());
    }
}

#[test]
fn d_macroblocks_have_six_dc_codes_and_a_required_end_marker() {
    let mut decoder = IntraDecoder::new();
    let mut picture = header(32, 16);
    picture.extend(&D_ONLY.pictures[0][..12]);
    let first = "01000 0 1 1 001 100 100 100 00 00 1";
    let rest = "1 1 001 100 100 100 00 00";
    for marker in ["0", "1"] {
        let data = [&picture[..], &pack(&[first, rest, marker])].concat();
        if marker == "0" {
            assert_eq!(decoder.decode(&data).unwrap_err(), DecodeError::InvalidVlc);
        } else {
            let frame = decoder.decode(&data).unwrap();
            assert_eq!(&frame.y.data()[..16], &[129; 16]);
            assert_eq!(&frame.y.data()[16..32], &[130; 16]);
        }
    }
}

#[test]
fn full_pel_scales_output_without_doubling_the_predictor() {
    let mut decoder = Decoder::new();
    // +1, keep the predictor, then return to 0 at the right boundary.
    // Cb moves half a sample when luma moves one full pixel.
    for full in [false, true] {
        decoder.decode(&key(3, 1)).unwrap();
        let p = forward(full, &["01000 0 1 001 010 1 1 001 1 1 1 001 011 1"]);
        let frame = decoder.decode(&p).unwrap();
        assert_eq!((frame.y.data()[15], frame.y.data()[31]), (130, 131));
        assert_eq!(frame.cb.data()[7], if full { 131 } else { 130 });
        assert_eq!(frame.cb.data()[15], if full { 133 } else { 132 });
        assert_eq!(frame.cb.data()[23], 134);
    }
}

#[test]
fn backward_full_pel_is_applied_once_to_skipped_b_macroblocks() {
    let mut decoder = Decoder::new();
    decoder.decode(&key(3, 1)).unwrap();
    decoder
        .decode(&forward(false, &["01000 0 1 001 1 1 011 001 1 1"]))
        .unwrap();
    let mut b = IPB.pictures[2][..13].to_vec();
    b[8] |= 0x40; // Only the backward vector is in whole pixels.
    b.extend(pack(&["01000 0 1 010 010 1 011 010 011 1"]));
    let frame = decoder.decode(&b).unwrap();
    // The second macroblock reuses the backward vector. A full-pixel
    // displacement of one luma sample moves chroma by half a sample.
    assert_eq!((frame.cb.data()[7], frame.cb.data()[15]), (131, 133));
    assert_eq!(frame.cb.data()[23], 134);
}

#[test]
fn repeated_mpeg1_headers_before_p_require_continuous_prediction() {
    let mut decoder = Decoder::new();
    let mut input = [
        header(16, 16),
        pictures::GROUP.to_vec(),
        forward(false, &["01000 0 1 001 1 1"]),
    ]
    .concat();
    assert!(decoder.decode(&input).is_err());
    decoder.decode(&key(1, 1)).unwrap();
    assert_eq!(decoder.decode(&input).unwrap().y.data(), [129; 256]);
    decoder.discard_reference();
    assert!(decoder.decode(&input).is_err());
    decoder.decode(&key(1, 1)).unwrap();
    input[19] |= 0x20; // broken_link
    assert!(decoder.decode(&input).is_err());
    input[19] &= !0x20;
    decoder.decode(&key(2, 1)).unwrap();
    assert!(decoder.decode(&input).is_err());
}

#[test]
fn multirow_stuffing_and_skips_cannot_cross_the_picture_boundary() {
    let mut decoder = Decoder::new();
    let start = key(2, 2);
    // One P slice covers two rows. Stuffing is legal before either
    // address. Increment 3 skips the two middle blocks across the row.
    let first = "01000 0 00000001111 1 001 1 1 00000001111";
    let good = forward(false, &[first, "010 001 1 1"]);
    let bad = forward(false, &[first, "0011 001 1 1"]);
    decoder.decode(&start).unwrap();
    assert_eq!(decoder.decode(&bad).unwrap_err(), DecodeError::Coverage);
    let anchor = decoder.decode(&start).unwrap().y.data().to_vec();
    assert_eq!(decoder.decode(&good).unwrap().y.data(), anchor);
    let extra = forward(false, &[first, "010 001 1 1 1 001 1 1"]);
    assert_eq!(decoder.decode(&extra).unwrap_err(), DecodeError::Coverage);
}

#[test]
fn wide_mpeg1_and_mpeg2_sequences_remain_distinct() {
    let mut decoder = Decoder::new();
    let frame = decoder.decode(&key(48, 1)).unwrap();
    assert_eq!(frame.y.width(), 768);
    assert_eq!(frame.y.data()[767], 176);
    assert_eq!(
        decoder.decode(&key(49, 1)).unwrap_err(),
        DecodeError::Unsupported
    );
    let mpeg2 = [
        pictures::sequence(768, 16),
        pictures::picture(1, &["01000 0 1 1", FLAT]),
    ]
    .concat();
    assert_eq!(
        decoder.decode(&mpeg2).unwrap_err(),
        DecodeError::Unsupported
    );
    decoder.decode(&pictures::sample()).unwrap();
    // MPEG-1 motion must never read an MPEG-2 reference of identical size.
    let p = [header(16, 16), forward(false, &["01000 0 1 001 1 1"])].concat();
    assert_eq!(
        decoder.decode(&p).unwrap_err(),
        DecodeError::MissingReference
    );
}

#[test]
fn damaged_mpeg1_inputs_recover_at_a_fresh_sequence() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |x| x.parse::<usize>().unwrap());
    let mut state = 0x502e_c94f_d0a7_30e1_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    let dc = stream(&D_ONLY);
    let ipb = stream(&IPB);
    let d = &dc[..HEADER + SPACING];
    let i = &ipb[..HEADER + SPACING];
    let p = &ipb[i.len()..i.len() + SPACING];
    let b = &ipb[i.len() + SPACING..i.len() + 2 * SPACING];
    let multi = key(2, 2);
    let inputs = [d, i, p, b, &multi];
    let mut decoder = Decoder::new();
    for _ in 0..cases {
        let index = next() % inputs.len();
        if matches!(index, 2 | 3) {
            decoder.decode(i).unwrap();
            if index == 3 {
                decoder.decode(p).unwrap();
            }
        }
        let mut bad = inputs[index].to_vec();
        for _ in 0..1 + next() % 5 {
            let at = next() % bad.len();
            bad[at] ^= next() as u8;
        }
        if next() % 4 == 0 {
            bad.truncate(next() % bad.len());
        }
        let _ = decoder.push(&bad);
        let recovered = decoder.decode(d).unwrap();
        assert_eq!(recovered.y.data(), [129; 256]);
    }
}
