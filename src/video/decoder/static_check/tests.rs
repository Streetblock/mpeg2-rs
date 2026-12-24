use super::*;
use alloc::vec;

#[allow(dead_code)]
#[path = "../../../../tests/pictures/mpeg1.rs"]
mod mpeg1;
#[path = "../../../../tests/pictures/mod.rs"]
mod pictures;
use pictures::{DC, FLAT, INTRA, pack, picture, sample, sequence};

const P: &[u8] = &[0, 0, 1, 0, 0, 0x17, 0xff, 0xfb, 0x80];
const B: &[u8] = &[0, 0, 1, 0, 0, 0x1f, 0xff, 0xfb, 0xb8];
const COPY: &str = "1 001 1 1";
const PLUS: &str = "1 01 1010 10 10";

fn unit(header: &[u8], structure: u8, bits: &[&str]) -> Vec<u8> {
    let code = if header == P {
        [0x81, 0x1f, 0xf0]
    } else if header == B {
        [0x81, 0x11, 0x10]
    } else {
        [0x8f, 0xff, 0xf0]
    };
    let mut data = header.to_vec();
    data.extend([0, 0, 1, 0xb5, code[0], code[1], code[2] | structure]);
    data.extend(if structure == 3 { [0x41, 0x80] } else { [0, 0] });
    data.extend([0, 0, 1, 1]);
    let mut fields = vec!["01000 0"];
    fields.extend_from_slice(bits);
    data.extend(pack(&fields));
    data
}

fn next(parser: &mut Parser, bytes: &[u8]) -> AccessUnit {
    let Step::Picture(unit) = parser.parse(bytes, true) else {
        panic!("expected picture")
    };
    assert_eq!(unit.size, bytes.len());
    unit
}

#[test]
pub(super) fn controlled_prediction_chain() {
    let mut c = Check::new(false);
    let mut parser = Parser::new();
    let key = sample();
    let first = next(&mut parser, &key);
    c.tested.push(&key).unwrap();
    c.comparison.push(&key).unwrap();
    // Simulate an error in the decoder under test. We must observe it
    // once, then both prediction paths must use the altered anchor.
    c.tested.latest[0] = 137;
    c.compare(first);
    assert_eq!(c.report.first_failure, Some((0, 0, 0, 0)));
    assert_eq!(c.comparison.latest[0], 137);
    let p = unit(P, 3, &[PLUS]);
    c.push(&p, next(&mut parser, &p)).unwrap();
    assert_eq!(c.tested.latest[0], 140);
    let b = unit(B, 3, &["1 10 1 1 1 1"]);
    c.push(&b, next(&mut parser, &b)).unwrap();
    assert_eq!(c.comparison.b_pixels[0], 139);
    let copy = unit(P, 3, &[COPY]);
    c.push(&copy, next(&mut parser, &copy)).unwrap();
    assert_eq!(c.tested.latest[0], 140);
    assert_eq!(c.report.anchors, 3);
    assert_eq!(c.report.exact.different, 1);
    assert_eq!(c.report.idct.different, 0);
    assert_eq!(c.report.idct.samples, 64);
    assert_eq!(c.report.exact.samples, 4 * 384 - 64);
}

#[test]
fn data_range_and_output_errors_are_separate() {
    let mut range = Range::default();
    for v in [-385, -384, 383, 384] {
        range.record(v);
    }
    assert_eq!(range.outside, 2);
    assert_eq!(range.extrema, Some((-385, 384)));
    let mut data = sequence(16, 16);
    // An extreme AC term must still participate in the picture check.
    data.extend(picture(
        1,
        &["11111 0 1 1 100 000001 000000 011111111111 10 10010 10010 10010 0010 0010"],
    ));
    let r = run(&data, false).unwrap();
    assert!(r.range.outside > 0);
    assert_eq!(r.first_failure, None);
    assert_eq!(r.idct.samples, 64);
}

#[test]
fn first_field_is_checked_then_intercepted_before_its_partner() {
    for parity in [1, 2] {
        let mut start = sequence(14, 26);
        start[17] &= !8;
        start.extend(unit(INTRA, parity, &["1 1", DC]));
        let mut c = Check::new(false);
        let mut parser = Parser::new();
        let first = next(&mut parser, &start);
        c.tested.push(&start).unwrap();
        c.comparison.push(&start).unwrap();
        // Last padded chroma sample of the first field.
        let row = 14 + usize::from(parity - 1);
        c.tested.previous[640 + 8 * row + 7] = 55;
        c.compare(first);
        assert_eq!(c.report.first_failure, Some((0, 2, 7, row)));
        let copy = if parity == 1 {
            "1 001 01 0 1 1"
        } else {
            "1 001 01 1 1 1"
        };
        let partner = unit(P, 3 - parity, &[copy]);
        c.push(&partner, next(&mut parser, &partner)).unwrap();
        assert_eq!(c.tested.latest[640 + 8 * (row ^ 1) + 7], 55);
        assert_eq!(c.report.exact.different, 1);
        assert_eq!(c.report.exact.samples, 768);
        assert_eq!(c.report.fields, 2);
        assert_eq!(
            run(&start, false).unwrap_err(),
            DecodeError::NeedSecondField
        );
        assert!(run(&[start.clone(), start].concat(), false).is_err());
    }
}

#[test]
fn intra_first_p_field_is_a_valid_partner_without_an_older_anchor() {
    let mut seq = sequence(16, 32);
    seq[17] &= !8;
    for (first, good, bad) in [
        (1, "1 001 01 0 1 1", "1 001 01 1 1 1"),
        (2, "1 001 01 1 1 1", "1 001 01 0 1 1"),
    ] {
        let start = [seq.clone(), unit(P, first, &["1 00011", FLAT])].concat();
        let pair = [start.clone(), unit(P, 3 - first, &[good])].concat();
        let r = run(&pair, false).unwrap();
        assert_eq!((r.fields, r.exact.samples, r.exact.different), (2, 768, 0));
        let broken = [start, unit(P, 3 - first, &[bad])].concat();
        assert_eq!(
            run(&broken, false).unwrap_err(),
            DecodeError::MissingReference
        );
    }
}

#[test]
fn peak_limit_only_applies_to_the_transformed_block() {
    let key = sample();
    let coded = unit(P, 3, &[PLUS]);
    for (x, delta, fail) in [(0, 2, false), (0, 3, true), (8, 1, true)] {
        let mut c = Check::new(false);
        let mut parser = Parser::new();
        c.push(&key, next(&mut parser, &key)).unwrap();
        c.tested.push(&coded).unwrap();
        c.comparison.push(&coded).unwrap();
        c.tested.latest[x] += delta;
        c.compare(next(&mut parser, &coded));
        assert_eq!(c.report.first_failure.is_some(), fail);
        assert_eq!(c.report.idct.peak[0], if x < 8 { delta } else { 0 });
    }
}

#[test]
fn field_dct_uses_distinct_limits_on_adjacent_lines() {
    let mut data = sequence(16, 32);
    data[17] &= !8;
    data.extend(INTRA);
    data.extend([0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0, 0, 0, 0, 1, 1]);
    data.extend(pack(&[
        "01000 0 1 1 1",
        "100 110 10 10010 10010 10010 0010 0010",
    ]));
    data.extend([0, 0, 1, 2]);
    data.extend(pack(&["01000 0 1 1 0", FLAT]));
    let mut c = Check::new(false);
    c.tested.push(&data).unwrap();
    c.comparison.push(&data).unwrap();
    c.tested.latest[0] += 1;
    c.tested.latest[16] += 1;
    c.compare(next(&mut Parser::new(), &data));
    assert_eq!(c.report.first_failure, Some((0, 0, 0, 1)));
    assert_eq!((c.report.idct.samples, c.report.idct.different), (64, 1));
    assert_eq!(c.report.exact.different, 1);
}

#[test]
fn b_fields_do_not_replace_either_controlled_anchor() {
    let mut seq = sequence(16, 32);
    seq[17] &= !8;
    let mut c = Check::new(false);
    let mut parser = Parser::new();
    let both = "1 10 01 1 1 1 0 1 1";
    for data in [
        [seq, unit(INTRA, 1, &["1 1", DC])].concat(),
        unit(INTRA, 2, &["1 1", FLAT]),
        unit(P, 2, &["1 001 01 0 1 1"]),
        unit(P, 1, &["1 001 01 0 1 1"]),
        unit(B, 1, &[both]),
        unit(B, 2, &[both]),
    ] {
        c.push(&data, next(&mut parser, &data)).unwrap();
    }
    assert_eq!((c.report.fields, c.report.anchors), (6, 4));
    assert_eq!(c.report.first_failure, None);
    assert_eq!(c.report.exact.samples, 3 * 768);
    assert_eq!(c.comparison.previous[16], 128);
    assert_eq!(c.comparison.latest[16], 129);
    for (plane, level) in planes(&c.comparison.b_pixels).iter().zip([129, 129, 127]) {
        assert!(plane.iter().all(|&value| value == level));
    }
}

#[test]
fn skipped_macroblocks_and_intra_ac_cover_the_entire_grid() {
    let mut data = sequence(48, 16);
    data.extend(picture(
        1,
        &[
            "01000 0 1 1 100 110 10 10010 10010 10010 0010 0010",
            "1 1",
            DC,
            "1 1",
            FLAT,
        ],
    ));
    data.extend(unit(P, 3, &["1 001 00010 1", "011 001 00011 1"]));
    let r = run(&data, false).unwrap();
    assert_eq!(r.first_failure, None);
    assert_eq!(r.idct.samples, 64);
    assert_eq!(r.exact.samples, 2 * 3 * 384 - 64);
}

#[test]
fn mpeg1_including_d_pictures_and_trailing_stuffing() {
    for probe in [&mpeg1::IPB, &mpeg1::D_ONLY] {
        let mut data = mpeg1::stream(probe);
        data.extend([0; 7]);
        let r = run(&data, false).unwrap();
        assert_eq!(r.first_failure, None);
        assert_eq!(r.exact.samples, 384 * probe.pictures.len() as u64);
        assert_eq!(r.anchors, if probe.constrained { 2 } else { 0 });
    }
}

#[test]
fn missing_references_bad_data_and_playback_are_explicit() {
    let mut key = sample();
    key[7] = 0x83;
    assert!(run(&key, false).is_err());
    assert_eq!(run(&key, true).unwrap().pictures, 1);
    assert!(run(&[], false).is_err());
    assert!(run(&[0; 10], false).is_err());
    assert!(run(&sample()[..sample().len() - 1], false).is_err());
    let start = [sequence(16, 16), unit(P, 3, &[COPY])].concat();
    assert_eq!(
        run(&start, false).unwrap_err(),
        DecodeError::MissingReference
    );
}
