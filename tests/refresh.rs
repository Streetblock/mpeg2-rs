//! Gradual intra refresh with two independently identifiable macroblocks.
#![cfg(feature = "alloc")]

use mpeg2::video::{DecodeError, Decoder, DisplayDecoder, Frame};
use std::io::Write;
use std::process::{Command, Stdio};

#[path = "pictures/refresh.rs"]
mod refresh;
use refresh::{copy, key, left, right, sequence};

const END: [u8; 4] = [0, 0, 1, 0xb7];
const GRAY: [u8; 3] = [128; 3];
const LEFT: [u8; 3] = [129, 130, 125];
const RIGHT: [u8; 3] = [130, 126, 131];

fn check(frame: Frame<'_>, tr: u16, left: [u8; 3], right: [u8; 3]) {
    assert_eq!(frame.picture.temporal_reference, tr);
    for (i, plane) in [frame.y, frame.cb, frame.cr].into_iter().enumerate() {
        let n = if i == 0 { 16 } else { 8 };
        assert_eq!((plane.width(), plane.height()), (2 * n, n));
        for row in plane.rows() {
            assert!(row[..n].iter().all(|&x| x == left[i]), "plane {i} left");
            assert!(row[n..].iter().all(|&x| x == right[i]), "plane {i} right");
        }
    }
}

fn missing(decoder: &mut Decoder, unit: &[u8]) {
    assert_eq!(
        decoder.decode(unit).unwrap_err(),
        DecodeError::MissingReference
    );
}

#[test]
fn prediction_history_is_bounded_even_when_reference_samples_are_unavailable() {
    let mut d = Decoder::new();
    d.decode(&key()).unwrap();
    d.decode(&copy(1)).unwrap();
    assert_eq!(d.prediction_counts(), None);
    // Enabling the check late cannot reconstruct earlier macroblock modes.
    let mut d = d.check_prediction_counts();
    d.decode(&copy(2)).unwrap();
    assert_eq!(d.prediction_counts().unwrap().indeterminate, 2);
    d.discard_reference();
    assert_eq!(d.prediction_counts(), Some(Default::default()));
    for tr in 1..=132 {
        missing(&mut d, &copy(tr));
        let counts = d.prediction_counts().unwrap();
        assert_eq!(counts.maximum, tr as u8);
        assert_eq!(
            (counts.violations, counts.indeterminate),
            if tr < 132 { (0, 2) } else { (2, 0) }
        );
    }
    missing(&mut d, &left(133));
    assert_eq!(d.prediction_counts().unwrap().violations, 1);
    d.decode(&right(134)).unwrap();
    let counts = d.prediction_counts().unwrap();
    assert_eq!(
        (counts.maximum, counts.indeterminate, counts.violations),
        (1, 0, 0)
    );
    d.reset();
    assert_eq!(d.prediction_counts(), Some(Default::default()));
    missing(&mut d, &[sequence(), left(0)].concat());
    assert_eq!(d.prediction_counts().unwrap().indeterminate, 1);
}

#[test]
fn rejected_anchors_and_sequence_end_cannot_supply_stale_prediction_counts() {
    let mut d = Decoder::new().check_prediction_counts();
    for end in [true, false] {
        d.decode(&key()).unwrap();
        d.decode(&copy(1)).unwrap();
        if end {
            d.decode(&[copy(2), END.to_vec()].concat()).unwrap();
            assert_eq!(d.prediction_counts().unwrap().maximum, 2);
        } else {
            assert_eq!(d.decode(&copy_one()).unwrap_err(), DecodeError::Coverage);
            assert_eq!(d.prediction_counts(), Some(Default::default()));
        }
        missing(&mut d, &[sequence(), copy(3)].concat());
        let counts = d.prediction_counts().unwrap();
        assert_eq!((counts.maximum, counts.indeterminate), (1, 2));
    }
}

#[test]
fn refresh_requires_both_halves_even_across_repeated_sequence_headers() {
    for [first, repeat, last] in [[left(0), left(2), right(3)], [right(0), right(2), left(3)]] {
        let mut d = Decoder::new();
        missing(&mut d, &[sequence(), first].concat());
        missing(&mut d, &copy(1));
        missing(&mut d, &repeat);
        check(
            d.decode(&[sequence(), last].concat()).unwrap(),
            3,
            LEFT,
            RIGHT,
        );
        check(d.decode(&copy(4)).unwrap(), 4, LEFT, RIGHT);
    }
}

// One predicted macroblock instead of two. This also forms a complete
// P-picture when preceded by a sequence header with width 16.
fn copy_one() -> Vec<u8> {
    let mut unit = copy(2);
    unit.truncate(unit.len() - 3);
    unit.extend([0x42, 0x70]);
    unit
}

#[test]
fn a_new_loss_or_sequence_boundary_clears_partial_predictions() {
    fn needs_both_halves(d: &mut Decoder) {
        missing(d, &[sequence(), right(3)].concat());
        check(d.decode(&left(4)).unwrap(), 4, LEFT, RIGHT);
    }

    let entry = [sequence(), left(1)].concat();
    let mut d = Decoder::new();
    missing(&mut d, &[entry.as_slice(), &END].concat());
    needs_both_halves(&mut d);

    for interrupt in [Decoder::discard_reference, Decoder::reset] {
        d.reset();
        missing(&mut d, &entry);
        interrupt(&mut d);
        needs_both_halves(&mut d);
    }

    d.reset();
    missing(&mut d, &entry);
    let mut resized = sequence();
    resized[4] = 1; // 16 × 16
    missing(&mut d, &[resized, copy_one()].concat());
    needs_both_halves(&mut d);
}

#[test]
fn a_damaged_anchor_cannot_complete_or_supply_a_refresh() {
    for (bad, expected) in [
        (copy_one(), DecodeError::Coverage),
        (
            [right(2), END.to_vec(), vec![7]].concat(),
            DecodeError::InvalidPicture,
        ),
    ] {
        let mut d = Decoder::new();
        missing(&mut d, &[sequence(), left(1)].concat());
        assert_eq!(d.decode(&bad).unwrap_err(), expected);
        missing(&mut d, &[sequence(), right(3)].concat());
        check(d.decode(&left(4)).unwrap(), 4, LEFT, RIGHT);
    }
}

#[test]
fn incomplete_anchors_do_not_overwrite_pending_output_or_acquire_a_tag() {
    let mut d = DisplayDecoder::new();
    assert!(d.push(&key(), 0).unwrap().is_none());
    d.discard_reference();
    assert_eq!(
        d.push(&left(1), 1).unwrap_err(),
        DecodeError::MissingReference
    );
    assert_eq!(d.pending(), Some(&0));
    let (tag, old) = d.push(&right(2), 2).unwrap().unwrap();
    assert_eq!(tag, 0);
    check(old, 0, GRAY, GRAY);
    let (tag, recovered) = d.push(&copy(3), 3).unwrap().unwrap();
    assert_eq!(tag, 2);
    check(recovered, 2, LEFT, RIGHT);
    let (tag, last) = d.drain().unwrap();
    assert_eq!(tag, 3);
    check(last, 3, LEFT, RIGHT);
    assert!(d.drain().is_none());
}

#[test]
fn b_pictures_cannot_use_an_incomplete_anchor_or_interrupt_refresh() {
    // Bidirectional prediction at both macroblock addresses. A past
    // anchor is required even if the future anchor is fully refreshed.
    let mut b = [
        0, 0, 1, 0, 0, 0x1f, 0xff, 0xfb, 0xb8, 0, 0, 1, 0xb5, 0x81, 0x11, 0x13, 0x41, 0x80, 0, 0,
        1, 1, 0x43, 0x7e, 0xf0,
    ];
    let mut d = Decoder::new();
    missing(&mut d, &[sequence(), left(1)].concat());
    missing(&mut d, &b);
    check(d.decode(&right(3)).unwrap(), 3, LEFT, RIGHT);
    b[5] = 0x9f; // temporal reference 2
    missing(&mut d, &b);
    check(d.decode(&copy(5)).unwrap(), 5, LEFT, RIGHT);
    b[4] = 1;
    b[5] = 0x1f; // temporal reference 4
    check(d.decode(&b).unwrap(), 4, LEFT, RIGHT);
}

#[test]
fn mutated_refresh_sequences_never_publish_pixels_from_a_lost_anchor() {
    let cases = std::env::var("MPEG2_FUZZ_CASES").map_or(512, |x| x.parse().unwrap());
    let mut random = 0xb104_f7c8u32;
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random as usize
    };
    let mut continuous = Decoder::new();
    let mut recovering = Decoder::new().check_prediction_counts();
    let start = key();
    let choices = [left(1), right(1), copy(1)];
    for case in 0..cases {
        continuous.decode(&start).unwrap();
        recovering.decode(&start).unwrap();
        recovering.discard_reference();
        for tr in 1..=5 {
            let mut p = choices[next() % choices.len()].clone();
            p[4] = tr >> 2;
            p[5] = (tr << 6) | 0x17;
            if next() % 3 == 0 {
                // Mutate only slice data. Both paths still see the same headers.
                let at = 22 + next() % (p.len() - 22);
                p[at] ^= 1 << (next() % 8);
            }
            let expected = continuous.decode(&p);
            match recovering.decode(&p) {
                Ok(frame) => {
                    let expected = expected.unwrap();
                    for (a, b) in [
                        (frame.y, expected.y),
                        (frame.cb, expected.cb),
                        (frame.cr, expected.cr),
                    ] {
                        assert_eq!(a.data(), b.data(), "case {case}, picture {tr}");
                    }
                }
                Err(DecodeError::MissingReference) => assert!(expected.is_ok()),
                Err(error) => {
                    assert_eq!(expected.unwrap_err(), error);
                    assert_eq!(recovering.prediction_counts(), Some(Default::default()));
                    break;
                }
            }
            let report = recovering.prediction_counts().unwrap();
            assert_eq!(report.macroblocks, 2);
            assert!(report.maximum <= tr && report.indeterminate <= 2);
            assert_eq!(report.violations, 0);
        }
    }
}

#[test]
fn uninterrupted_prediction_retains_unrefreshed_samples() {
    let mut d = Decoder::new();
    check(d.decode(&key()).unwrap(), 0, GRAY, GRAY);
    check(d.decode(&left(1)).unwrap(), 1, LEFT, GRAY);
    check(d.decode(&right(2)).unwrap(), 2, LEFT, RIGHT);
    check(d.decode(&copy(3)).unwrap(), 3, LEFT, RIGHT);
}

#[test]
#[ignore = "requires gst-launch-1.0, mpegvideoparse and avdec_mpeg2video"]
fn recovered_i420_matches_libav_with_an_intact_anchor() {
    let units = [key(), left(1), right(2), copy(3)];
    let pipeline = "-q fdsrc fd=0 ! mpegvideoparse ! avdec_mpeg2video max-threads=1 !
                    video/x-raw,format=I420 ! fdsink fd=1";
    let mut reference = Command::new("gst-launch-1.0")
        .args(pipeline.split_ascii_whitespace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = reference.stdin.take().unwrap();
    for unit in &units {
        input.write_all(unit).unwrap();
    }
    input.write_all(&END).unwrap();
    drop(input);
    let reference = reference.wait_with_output().unwrap();
    assert!(reference.status.success());
    const SIZE: usize = 32 * 16 * 3 / 2;
    assert_eq!(reference.stdout.len(), units.len() * SIZE);
    let mut continuous = Decoder::new();
    let mut late = Decoder::new();
    for (i, (unit, expected)) in units
        .iter()
        .zip(reference.stdout.as_chunks::<SIZE>().0)
        .enumerate()
    {
        let compare = |frame: Frame<'_>| {
            let planes = [frame.y, frame.cb, frame.cr];
            let pixels = planes.iter().flat_map(|p| p.rows().flatten());
            assert!(pixels.eq(expected), "frame {i}");
        };
        compare(continuous.decode(unit).unwrap());
        match i {
            0 => {}
            1 => missing(&mut late, &[sequence().as_slice(), unit].concat()),
            _ => compare(late.decode(unit).unwrap()),
        }
    }
}
