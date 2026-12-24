//! Hand-built MPEG-1 and MPEG-2 fields in wire order, independent of the bit reader.
use mpeg2::video::{
    Color, Error, Gop, Parser, Reject, Step, display_extension, gop, picture, picture_extension,
    sequence, sequence_extension, slice,
};

const PAL: [u8; 8] = [0x2d, 0x02, 0x40, 0x23, 0xff, 0xff, 0xe0, 0x00];
const INTRA: [u8; 4] = [0, 0x0f, 0xff, 0xf8];

fn pack(fields: &[(u32, usize)]) -> Vec<u8> {
    let mut bits = Vec::new();
    for &(value, width) in fields {
        assert!(value < 1 << width);
        for shift in (0..width).rev() {
            bits.push(((value >> shift) & 1) as u8);
        }
    }
    bits.chunks(8)
        .map(|group| {
            group
                .iter()
                .enumerate()
                .fold(0, |v, (i, b)| v | (b << (7 - i)))
        })
        .collect()
}

fn truncated(input: &[u8], mut parse: impl FnMut(&[u8]) -> Result<(), Error>) {
    for n in 0..input.len() {
        assert_eq!(parse(&input[..n]), Err(Error::Truncated), "cut at {n}");
    }
}

#[test]
fn sequence_sizes_rate_and_marker() {
    truncated(&PAL, |v| sequence(v).map(drop));
    let mut s = sequence(&PAL).unwrap();
    assert_eq!((s.width, s.height), (720, 576));
    assert_eq!(s.frame_rate, (25, 1));
    assert_eq!(s.pixel_aspect_ratio(), Some((16, 15)));
    let ext = pack(&[
        (1, 4),
        (0x48, 8),
        (0, 1),
        (2, 2),
        (1, 2),
        (2, 2),
        (3, 12),
        (1, 1),
        (4, 8),
        (1, 1),
        (1, 2),
        (2, 5),
    ]);
    let original = s;
    truncated(&ext, |v| sequence_extension(v, &mut s));
    assert_eq!(s, original);
    let mut bad = ext.clone();
    bad[3] &= !1;
    assert_eq!(sequence_extension(&bad, &mut s), Err(Error::InvalidMarker));
    assert_eq!(s, original);
    sequence_extension(&ext, &mut s).unwrap();
    assert_eq!(s.profile_and_level, Some(0x48));
    assert_eq!((s.width, s.height), (4816, 8768));
    assert_eq!(s.frame_rate, (50, 3));
    assert_eq!(s.bit_rate_value, 0xfffff);
    assert_eq!(s.vbv_buffer_size, 4096);
    assert!(s.low_delay && !s.progressive_sequence);
    assert_eq!(s.chroma_format, 2);
    assert_eq!(
        sequence_extension(&ext, &mut s),
        Err(Error::InvalidExtension)
    );
}

#[test]
fn matrices_and_reserved_fields() {
    let mut bytes = PAL.to_vec();
    bytes[7] |= 3; // First matrix follows at bit 63.
    bytes.extend([0xff; 128]);
    truncated(&bytes, |v| sequence(v).map(drop));
    assert_eq!(sequence(&bytes), sequence(&PAL));
    bytes[24..26].fill(0);
    assert_eq!(sequence(&bytes), Err(Error::InvalidValue));
    let mut bad = PAL;
    bad[6] &= !0x20;
    assert_eq!(sequence(&bad), Err(Error::InvalidMarker));
    for code in [0x03, 0x20, 0x29, 0x53] {
        bad = PAL;
        bad[3] = code;
        assert_eq!(sequence(&bad), Err(Error::InvalidValue));
    }
}

#[test]
fn display_aperture_drives_pixel_aspect_ratio() {
    let mut s = sequence(&PAL).unwrap();
    let display = pack(&[
        (0x25, 8),
        (1, 8),
        (1, 8),
        (5, 8),
        (704, 14),
        (1, 1),
        (576, 14),
    ]);
    let original = s;
    truncated(&display, |v| display_extension(v, &mut s));
    assert_eq!(s, original);
    display_extension(&display, &mut s).unwrap();
    assert_eq!(s.display_size, Some((704, 576)));
    assert_eq!(s.pixel_aspect_ratio(), Some((12, 11)));
    assert_eq!(
        s.color,
        Some(Color {
            primaries: 1,
            transfer: 1,
            matrix: 5
        })
    );
    let without_color = pack(&[(0x24, 8), (720, 14), (1, 1), (576, 14)]);
    display_extension(&without_color, &mut s).unwrap();
    assert_eq!(s.color, None);
    assert_eq!(s.pixel_aspect_ratio(), Some((16, 15)));
    let mut bad = without_color;
    bad[2] &= !2;
    assert_eq!(display_extension(&bad, &mut s), Err(Error::InvalidMarker));
}

#[test]
fn time_code_and_random_access_flags() {
    let mut clock = pack(&[
        (1, 1),
        (23, 5),
        (59, 6),
        (1, 1),
        (56, 6),
        (24, 6),
        (1, 1),
        (0, 1),
    ]);
    truncated(&clock, |v| gop(v).map(drop));
    assert_eq!(
        gop(&clock),
        Ok(Gop {
            drop_frame: true,
            hours: 23,
            minutes: 59,
            seconds: 56,
            pictures: 24,
            closed: true,
            broken_link: false,
        })
    );
    clock[1] &= !8;
    assert_eq!(gop(&clock), Err(Error::InvalidMarker));
}

#[test]
fn picture_coding_flags_and_optional_composite_parameters() {
    let mut p = picture(&INTRA).unwrap();
    assert_eq!(p.coding_type, 1);
    assert_eq!(p.vbv_delay, 0xffff);
    let ext = pack(&[
        (8, 4),
        (0xffff, 16),
        (2, 2),
        (3, 2),
        (0b11010111, 8),
        (1, 1),
        (1, 1),
        (0xbcdef, 20),
    ]);
    let original = p;
    truncated(&ext, |v| picture_extension(v, &mut p));
    assert_eq!(p, original);
    picture_extension(&ext, &mut p).unwrap();
    assert_eq!(p.picture_structure, 3);
    assert!(p.top_field_first && p.repeat_first_field && p.progressive_frame);
    assert!(p.q_scale_type && p.alternate_scan && !p.intra_vlc_format);
    assert_eq!(p.intra_dc_precision, 2);
    for structure in 0..=2 {
        let field = pack(&[(8, 4), (0xffff, 16), (0, 2), (structure, 2), (0, 10)]);
        if structure == 0 {
            assert_eq!(picture_extension(&field, &mut p), Err(Error::InvalidValue));
        } else {
            picture_extension(&field, &mut p).unwrap();
            assert_eq!(p.picture_structure, structure as u8);
            assert!(!p.progressive_frame && !p.repeat_first_field);
        }
    }
}

#[test]
fn variable_picture_header_and_extra_information() {
    for coding in 1..=3 {
        let mut fields = vec![(1023, 10), (coding, 3), (123, 16)];
        for _ in 1..coding {
            fields.push((7, 4));
        }
        fields.extend([(1, 1), (0xff, 8), (1, 1), (0x10, 8), (0, 1)]);
        let bytes = pack(&fields);
        truncated(&bytes, |v| picture(v).map(drop));
        let p = picture(&bytes).unwrap();
        assert_eq!(p.temporal_reference, 1023);
        assert_eq!(p.coding_type, coding as u8);
        assert_eq!(p.vbv_delay, 123);
    }
    assert_eq!(picture(&[0; 8]), Err(Error::InvalidValue));
    assert_eq!(picture(&[0, 0x0f, 0xff, 0xff]), Err(Error::Truncated));
}

#[test]
fn version_selects_the_aspect_table_before_header_validation() {
    let mut header = PAL;
    for (code, ratio) in [
        (1, (1, 1)),
        (2, (2000, 1347)),
        (8, (10000, 9157)),
        (12, (200, 219)),
        (14, (2000, 2403)),
    ] {
        header[3] = code << 4 | 3;
        let data = [
            &[0, 0, 1, 0xb3][..],
            &header,
            &[0, 0, 1, 0],
            &INTRA,
            &[0, 0, 1, 1, 0x2a],
        ]
        .concat();
        let Step::Picture(unit) = Parser::new().parse(&data, true) else {
            panic!("code {code}")
        };
        assert_eq!(unit.sequence.mpeg1_pixel_aspect_ratio(), Some(ratio));
        if code > 4 {
            assert_eq!(sequence(&header), Err(Error::InvalidValue));
            let extended = [
                &data[..12],
                &[0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1, 0, 0],
                &data[12..],
            ]
            .concat();
            assert!(matches!(
                Parser::new().parse(&extended, true),
                Step::Skip {
                    reason: Reject::Header(Error::InvalidValue),
                    ..
                }
            ));
        }
    }
    for code in [0, 15, 255] {
        let mut seq = sequence(&PAL).unwrap();
        seq.aspect_ratio_code = code;
        assert_eq!(seq.mpeg1_pixel_aspect_ratio(), None);
    }
}

#[test]
fn mpeg1_motion_fields_and_extra_information_are_picture_local() {
    let mut parser = Parser::new();
    let b = pack(&[
        (3, 10),
        (3, 3),
        (0xffff, 16),
        (1, 1),
        (6, 3),
        (0, 1),
        (2, 3),
        (1, 1),
        (0xaa, 8),
        (0, 1),
    ]);
    let extra = pack(&[(5, 5), (1, 1), (0xfe, 8), (1, 1), (0x78, 8), (0, 1), (1, 1)]);
    let data = [
        &[0, 0, 1, 0xb3][..],
        &PAL,
        &[0, 0, 1, 0],
        &b,
        &[0, 0, 1, 1],
        &extra,
    ]
    .concat();
    let Step::Picture(u) = parser.parse(&data, true) else {
        panic!()
    };
    assert_eq!(u.mpeg1.unwrap().full_pel, [true, false]);
    assert_eq!(u.picture.f_code, [[6; 2], [2; 2]]);
    for code in [0, 1, 7] {
        let p = pack(&[(4, 10), (2, 3), (0xffff, 16), (0, 1), (code, 3), (0, 1)]);
        let data = [&[0, 0, 1, 0][..], &p, &[0, 0, 1, 1, 0x2a]].concat();
        let step = parser.parse(&data, true);
        if code == 0 {
            assert!(matches!(
                step,
                Step::Skip {
                    reason: Reject::Header(Error::InvalidValue),
                    ..
                }
            ));
        } else {
            let Step::Picture(u) = step else { panic!() };
            assert_eq!(u.picture.f_code, [[code as u8; 2], [15; 2]]);
            assert_eq!(u.mpeg1.unwrap().full_pel, [false; 2]);
        }
    }
    let cut = [&[0, 0, 1, 0][..], &INTRA, &[0, 0, 1, 1, 0x2f]].concat();
    assert!(matches!(
        parser.parse(&cut, true),
        Step::Skip {
            reason: Reject::Header(Error::Truncated),
            ..
        }
    ));
}

#[test]
fn extended_slice_position_and_picture_id() {
    let mut s = sequence(&PAL).unwrap();
    let ordinary = slice(11, &[0x2a], &s).unwrap();
    assert_eq!((ordinary.vertical_position, ordinary.header_bits), (11, 6));
    assert_eq!(ordinary.quantiser_scale_code, 5);
    assert_eq!(slice(1, &[0], &s), Err(Error::InvalidValue));
    assert_eq!(slice(0xb0, &[0x2a], &s), Err(Error::InvalidValue));
    s.height = 4098;
    let data = pack(&[
        (1, 3),
        (31, 5),
        (1, 1),
        (1, 1),
        (1, 1),
        (35, 6),
        (1, 1),
        (0x88, 8),
        (0, 1),
    ]);
    truncated(&data, |v| slice(128, v, &s).map(drop));
    let header = slice(128, &data, &s).unwrap();
    assert_eq!(header.vertical_position, 256);
    assert_eq!(header.quantiser_scale_code, 31);
    assert!(header.intra_slice);
    assert_eq!(header.picture_id, Some(35));
    assert_eq!(header.header_bits, 27);
    assert_eq!(slice(129, &data, &s), Err(Error::InvalidValue));
}
