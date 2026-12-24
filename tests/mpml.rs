//! Decoder capability probes for H.262 §§8.2–8.6, Tables 8-5 to 8-15.
//! These exercise signalling and reconstruction. The small synthetic streams
//! do not exercise sustained peak throughput or a full VBV buffer.
#![cfg(feature = "alloc")]

use mpeg2::video::{DisplayDecoder, Frame, Parser, Picture, Sequence, Step};

#[path = "../src/video/encoder.rs"]
mod encoder;
use encoder::BitWriter;

const MP_ML: u8 = 0x48;
const MP_LL: u8 = 0x4a;
const SP_ML: u8 = 0x58;
const RATES: [(u32, u32); 5] = [(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1)];

// The exact 25 and 30 Hz cases hit the ML sample-rate ceiling at two
// different resolutions. At 30 Hz, 352 × 288 reaches the LL ceiling.
fn sequence(point: u8, rate: usize, progressive: bool) -> Sequence {
    let low = point == MP_LL;
    Sequence {
        width: if low { 352 } else { 720 },
        height: if low {
            288
        } else if RATES[rate] == (25, 1) {
            576
        } else {
            480
        },
        aspect_ratio_code: 1 + (rate % 3) as u8,
        frame_rate: RATES[rate],
        profile_and_level: Some(point),
        chroma_format: 1,
        progressive_sequence: progressive,
        bit_rate_value: (if low { 4_000_000 } else { 15_000_000 }) / 400,
        vbv_buffer_size: if low { 29 } else { 112 },
        low_delay: false,
        display_size: None,
        color: None,
    }
}

fn picture(seq: Sequence, kind: u8, time: u16, structure: u8, precision: u8) -> Picture {
    let low = seq.profile_and_level == Some(MP_LL);
    let frame = structure == 3;
    let max = [if low { 7 } else { 8 }, 4 + u8::from(frame) - u8::from(low)];
    Picture {
        temporal_reference: time,
        coding_type: kind,
        vbv_delay: 0xffff,
        f_code: match kind {
            1 => [[15; 2]; 2],
            2 => [max, [15; 2]],
            3 => [[1; 2], max],
            _ => unreachable!(),
        },
        intra_dc_precision: precision,
        picture_structure: structure,
        top_field_first: false,
        frame_pred_frame_dct: frame,
        concealment_motion_vectors: false,
        q_scale_type: false,
        intra_vlc_format: false,
        alternate_scan: false,
        repeat_first_field: false,
        chroma_420_type: frame,
        progressive_frame: frame,
    }
}

// One step of the reference ramp is ±1 Y, ±2 Cb and ∓2 Cr, at all three
// precisions. Each slice resets its predictors. Tables B.12–B.14.
fn intra(w: &mut BitWriter<'_>, pic: Picture, row: u16) {
    w.write(1, 1).unwrap();
    // Reverse the ramp between rows to expose vertical displacement.
    let positive = (pic.picture_structure != 2) == (row % 2 == 1);
    let shift = pic.intra_dc_precision;
    let (width, code) = [(2, 0b00), (2, 0b01), (3, 0b101)][usize::from(shift)];
    w.write(width, code).unwrap();
    w.write(shift + 1, (1 << shift) - u32::from(!positive))
        .unwrap();
    w.write(2, 0b10).unwrap();
    for _ in 0..3 {
        w.write(5, 0b10010).unwrap(); // same DC, EOB
    }
    for up in [positive, !positive] {
        let size = shift + 2;
        w.write(size, (1 << size) - 2).unwrap();
        w.write(size, (1 << (size - 1)) - u32::from(!up)).unwrap();
        w.write(2, 0b10).unwrap();
    }
}

fn predicted(w: &mut BitWriter<'_>, pic: Picture, x: u16, last_row: bool) {
    let b = pic.coding_type == 3;
    if b {
        w.write(2, 0b10).unwrap(); // forward and backward
    } else {
        w.write(3, 0b001).unwrap(); // forward only
    }
    let field = pic.picture_structure != 3;
    if field {
        w.write(2, 0b01).unwrap(); // whole-field prediction
    }
    for (direction, codes) in pic
        .f_code
        .into_iter()
        .take(if b { 2 } else { 1 })
        .enumerate()
    {
        if field {
            w.write(1, u32::from(pic.picture_structure - 1)).unwrap();
        }
        // Table B.10. Move the first macroblock right and down, then
        // undo the displacement. Consume *all* residual bits of both
        // maximum f_codes. B forward motion uses the minimum codes.
        for (axis, code) in codes.into_iter().enumerate() {
            if x > 1 || (b && direction == 0) || (axis == 1 && last_row) {
                w.write(1, 1).unwrap();
            } else {
                w.write(3, if x == 0 { 0b010 } else { 0b011 }).unwrap();
                w.write(code - 1, (1 << (code - 1)) - 1).unwrap();
            }
        }
    }
}

fn encode(seq: Sequence, pic: Picture, first: bool, last: bool) -> Vec<u8> {
    let mut buffer = vec![0; 16 * 1024];
    let mut w = BitWriter::new(&mut buffer);
    if first {
        w.sequence(&seq).unwrap();
    }
    w.picture(&pic).unwrap();
    let rows = seq.height / if seq.progressive_sequence { 16 } else { 32 };
    for row in 1..=rows {
        w.slice(row as u8, 8).unwrap();
        for x in 0..seq.width / 16 {
            w.write(1, 1).unwrap(); // address increment
            if pic.coding_type == 1 {
                intra(&mut w, pic, row);
            } else {
                predicted(&mut w, pic, x, row == rows);
            }
        }
    }
    if last {
        w.start_code(0xb7).unwrap();
    }
    w.finish().to_vec()
}

fn check(frame: Frame<'_>, seq: Sequence, top_first: bool, kind: u8, time: u16) {
    assert_eq!(frame.sequence, seq);
    assert_eq!(frame.picture.temporal_reference, time);
    assert_eq!(frame.picture.coding_type, kind);
    assert_eq!(frame.picture.picture_structure, 3);
    assert_eq!(frame.picture.top_field_first, top_first);
    // A +128 half-pixel horizontal vector shifts four macroblocks in
    // ML, +64 shifts two in LL. B averages the original and shifted ramps.
    let shift = if seq.profile_and_level == Some(MP_LL) {
        2
    } else {
        4
    };
    let step = if seq.progressive_sequence { 1 } else { 2 };
    for (plane, span, delta) in [(frame.y, 16, 1), (frame.cb, 8, 2), (frame.cr, 8, -2)] {
        assert_eq!(plane.width(), usize::from(seq.width) * span / 16);
        assert_eq!(plane.height(), usize::from(seq.height) * span / 16);
        assert_eq!(plane.rows().count(), plane.height());
        for (y, line) in plane.rows().enumerate() {
            let field_sign = if y % step == 0 { 1 } else { -1 };
            let row = y / step;
            let position = |x: usize, y: usize| {
                let sign = if (y / span).is_multiple_of(2) {
                    field_sign
                } else {
                    -field_sign
                };
                128 + sign * delta * (x as i32 + 1)
            };
            for (x, samples) in line.chunks_exact(span).enumerate() {
                let original = position(x, row);
                // Only the first column moves. The last row has no vertical
                // motion. Field vectors are measured in field coordinates.
                let dy = if row / span + 1 == plane.height() / step / span {
                    0
                } else {
                    shift * span / (8 * step)
                };
                let moved = if x == 0 {
                    position(shift, row + dy)
                } else {
                    original
                };
                let expected = match kind {
                    1 => original,
                    2 => moved,
                    3 => (original + moved + 1) / 2,
                    _ => unreachable!(),
                } as u8;
                assert!(
                    samples.iter().all(|&v| v == expected),
                    "{seq:?} {kind} {x} {y}"
                );
            }
        }
    }
}

fn run(point: u8, rate: usize, fields: &[u8]) {
    let seq = sequence(point, rate, fields == [3]);
    let coded: &[(u8, u16)] = if point == SP_ML {
        &[(1, 0), (2, 1)]
    } else {
        &[(1, 0), (2, 2), (3, 1)]
    };
    let mut parser = Parser::new();
    let mut decoder = DisplayDecoder::new();
    let mut next = 0;
    for (n, &(kind, time)) in coded.iter().enumerate() {
        for (j, &structure) in fields.iter().enumerate() {
            let pic = picture(seq, kind, time, structure, (rate % 3) as u8);
            let data = encode(
                seq,
                pic,
                n == 0 && j == 0,
                n + 1 == coded.len() && j + 1 == fields.len(),
            );
            let Step::Picture(unit) = parser.parse(&data, true) else {
                panic!("{seq:?} {pic:?}")
            };
            assert_eq!(
                (unit.size, unit.sequence, unit.picture),
                (data.len(), seq, pic)
            );
            if let Some(((tag, index), frame)) = decoder.push(&data, (time, j)).unwrap() {
                assert_eq!((tag, index), (next, 0));
                check(
                    frame,
                    seq,
                    fields[0] == 1,
                    if next == 0 { 1 } else { 3 },
                    next,
                );
                next += 1;
            }
        }
    }
    let ((tag, index), frame) = decoder.drain().unwrap();
    assert_eq!((tag, index), (next, 0));
    check(frame, seq, fields[0] == 1, 2, next);
    assert_eq!(usize::from(next) + 1, coded.len());
    assert!(decoder.drain().is_none());
}

#[test]
fn main_level_and_required_subsets_cover_all_five_rates() {
    for point in [MP_ML, SP_ML, MP_LL] {
        for rate in 0..RATES.len() {
            run(point, rate, &[3]);
            run(point, rate, &[1, 2]);
            run(point, rate, &[2, 1]);
        }
    }
}
