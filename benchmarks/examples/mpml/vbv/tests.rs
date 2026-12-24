use super::*;
use mpeg2::video::{Parser, Step};

pub(super) fn unit() -> AccessUnit {
    let Step::Picture(unit) = Parser::new().parse(&crate::refresh::key(), true) else {
        panic!("invalid synthetic I-picture");
    };
    unit
}

// These are synthetic parser reports. Exercise the buffer independently
// of the bit writer, macroblock syntax, and the decoder's frame ordering.
fn picture(size: usize, delay: u16) -> AccessUnit {
    let mut u = unit();
    u.size = size;
    u.sequence.vbv_buffer_size = 1;
    u.sequence.bit_rate_value = 225; // One bit per 90 kHz tick.
    u.picture.vbv_delay = delay;
    assert_eq!((u.picture_offset, u.sequence.frame_rate), (22, (25, 1)));
    u
}

fn verify(units: &[AccessUnit]) -> Verifier {
    let mut v = Verifier::default();
    let mut offset = 0;
    for (i, &u) in units.iter().enumerate() {
        v.push(u, offset, i);
        offset += u.size;
    }
    v.finish();
    v
}

fn failed(units: &[AccessUnit]) -> Issue {
    let mut check = Check::new(units[0], false);
    let mut offset = 0;
    for (au, &u) in units.iter().enumerate() {
        check.push(u, At { offset, au });
        offset += u.size;
    }
    let issue = check.finish().combined.verdict().unwrap_err();
    assert!(!issue.uncertain, "{issue:?}");
    issue
}

#[test]
fn start_code_end_and_strict_tail_rate() {
    // The delay covers 74 bytes after the four-byte start code, even
    // though the AU carries another 22 bytes of leading headers.
    for delay in [0, 591, 592] {
        assert_eq!(
            failed(&[picture(100, delay)]).reason,
            "no final input rate below bit_rate"
        );
    }
    let result = verify(&[picture(100, 593)]);
    assert_eq!((result.combined.passed, result.peak), (1, 800));
    assert_eq!(result.rate.passed, 0); // No pair of markers.
}

#[test]
fn marker_spacing_includes_next_prefix_and_rate_check_is_independent() {
    let first = picture(450, 3600);
    let mut second = first;
    let at_limit = verify(&[first, second]);
    assert_eq!((at_limit.combined.passed, at_limit.peak), (1, 3808));
    second.picture_offset += 1;
    let excess = verify(&[first, second]);
    assert_eq!(excess.warning(), Some("vbv"));
    assert_eq!((excess.occupancy.passed, excess.peak), (1, 3816));
    let issue = failed(&[first, second]);
    assert_eq!(
        (issue.at.au, issue.at.offset, issue.reason),
        (1, 450, "input rate above bit_rate")
    );
    second.picture.vbv_delay = 7200;
    assert_eq!(
        failed(&[first, second]).reason,
        "non-increasing start-code arrival"
    );
}

#[test]
fn interpolation_preserves_sub_bit_underflow_and_overflow() {
    // 208 + 800 * 2664 / 3600 = 800 bits. One tick less misses 2/9 bit.
    assert_eq!(verify(&[picture(100, 2664); 2]).peak, 800);
    assert_eq!(failed(&[picture(100, 2663); 2]).reason, "buffer underflow");

    // At t0 exactly 2048 bytes have arrived, including the next prefix.
    // Moving the second marker one tick earlier adds less than one bit.
    let mut first = picture(2022, 3600);
    first.sequence.bit_rate_value = 5000;
    let mut last = first;
    last.size = 400;
    assert_eq!(verify(&[first, last]).peak, 16_384);
    last.picture.vbv_delay += 1;
    assert_eq!(failed(&[first, last]).reason, "buffer overflow");
}

#[test]
fn several_arrivals_precede_the_first_removal() {
    // At 25 Hz t0 lies halfway between markers 2 and 3. Subsequent
    // removals fall on the final segment with a different input rate.
    let mut units = [picture(100, 9000); 4];
    let result = verify(&units);
    assert_eq!((result.combined.passed, result.peak), (1, 2208));
    units[0].size = 451;
    assert_eq!(failed(&units).reason, "input rate above bit_rate");
}

#[test]
fn fractional_refills_survive_30000_over_1001() {
    // 10 kbit/s delivers 333 2/3 bits per frame. Rounding each refill
    // down would lose the last bit needed for the 125 bytes below.
    let mut units = [2048, 41, 42, 42].map(|size| picture(size, u16::MAX));
    for u in &mut units {
        u.sequence.frame_rate = (30_000, 1001);
        u.sequence.bit_rate_value = 25;
    }
    assert_eq!(verify(&units).combined.passed, 1);
    units[3].size += 1;
    assert_eq!(failed(&units).at.au, 3);
}

#[test]
fn unknown_previous_anchor_can_change_the_verdict() {
    let mut first = picture(2048, u16::MAX);
    first.sequence.bit_rate_value = 20;
    first.sequence.progressive_sequence = false;
    let mut second = first;
    // The two possible entry intervals deliver 40 and 60 bytes.
    for (size, warning) in [
        (40, None),
        (41, Some("vbv_indeterminate")),
        (61, Some("vbv")),
    ] {
        second.size = size;
        assert_eq!(verify(&[first, second]).warning(), warning);
    }
    // A finite delay can make either the rate or the occupancy ambiguous.
    let mut finite = picture(450, 3600);
    finite.sequence.progressive_sequence = false;
    assert_eq!(verify(&[finite; 2]).warning(), Some("vbv_indeterminate"));
}

#[test]
fn mixed_delays_and_reconfigured_sequences_are_invalid() {
    let mut a = picture(100, u16::MAX);
    let mut b = a;
    b.picture.vbv_delay = 900;
    for pair in [[a, b], [b, a]] {
        assert_eq!(failed(&pair).reason, "mixed vbv_delay modes");
    }
    a.picture.vbv_delay = 900;
    b.sequence.bit_rate_value += 1;
    assert_eq!(failed(&[a, b]).reason, "changed VBV configuration");
    a.sequence.vbv_buffer_size = 0;
    assert_eq!(failed(&[a]).reason, "picture exceeds buffer capacity");
}

fn low(size: usize, tr: u16) -> AccessUnit {
    let mut u = picture(size, u16::MAX);
    u.sequence.low_delay = true;
    u.sequence.bit_rate_value = 20; // 40 bytes per frame
    u.picture.temporal_reference = tr;
    u
}

#[test]
fn low_delay_waits_for_complete_periods_and_checks_the_next_reference() {
    let first = low(2048, 0);
    let big = low(81, 1);
    let last = low(79, 4);
    assert_eq!(verify(&[first, big, last]).combined.passed, 1);
    assert_eq!(failed(&[first, big]).reason, "big picture at sequence end");
    assert_eq!(failed(&[first, big, low(79, 3)]).at.au, 1);
    let mut new_group = low(79, 2);
    new_group.gop = Some(mpeg2::video::gop(&[0, 8, 0, 0]).unwrap());
    assert_eq!(verify(&[first, big, new_group]).combined.passed, 1);
    let mut b = last;
    b.picture.coding_type = 3;
    assert_eq!(
        failed(&[first, big, b]).reason,
        "B-picture in low-delay sequence"
    );
}

#[test]
fn rechecks_obey_capacity_end_of_input_and_reference_wrap() {
    // At 50 bytes per period, 40 rechecks admit up to 2050 bytes.
    // C.7 forbids a full buffer on the final recheck. One byte less
    // at EOF is permitted.
    let mut boundary = [low(2048, 1022), low(2010, 1023), low(37, 40)];
    for u in &mut boundary {
        u.sequence.bit_rate_value = 25;
    }
    assert_eq!(verify(&boundary).combined.passed, 1);
    boundary[2].size += 1;
    assert_eq!(
        failed(&boundary).reason,
        "full buffer at big-picture recheck"
    );
    let mut many = [low(43_008, 0), low(41_000, 1), low(40, 2)];
    for u in &mut many {
        u.sequence.vbv_buffer_size = 21;
    }
    assert_eq!(verify(&many).combined.passed, 1); // K = 1024
}

#[test]
fn low_delay_field_pairs_and_finite_big_pictures() {
    let mut fields = [low(100, 1023), low(100, 1023), low(100, 0)];
    for (u, structure) in fields.iter_mut().zip([1, 2, 3]) {
        u.sequence.progressive_sequence = false;
        u.picture.picture_structure = structure;
    }
    assert_eq!(verify(&fields).combined.passed, 1);
    let mut finite = [low(100, 0), low(100, 2)];
    for u in &mut finite {
        u.picture.vbv_delay = 9000;
    }
    assert_eq!(verify(&finite).warning(), Some("vbv_indeterminate"));
    finite[0].size = 2048;
    assert_eq!(failed(&finite).reason, "big picture requires a full buffer");
    finite[0].size = 100;
    finite[1].picture.vbv_delay = 0;
    assert_eq!(failed(&finite).reason, "no final input rate below bit_rate");
}

#[test]
fn sub_tick_rate_excesses_can_accumulate_but_never_turn_into_a_pass() {
    // At 400 kbit/s, 2001 bytes take 3601.8 ticks. The markers give
    // them 3601 ticks. Two successive gaps therefore miss 1.6 ticks.
    let units = [3570, 3569, 3568].map(|delay| {
        let mut u = picture(2001, delay);
        u.sequence.bit_rate_value = 1000;
        u
    });
    let one = verify(&units[..2]);
    assert_eq!(
        (one.rate.violations, one.sub_tick, one.occupancy.passed),
        (1, 1, 1)
    );
    assert_eq!(one.warning(), Some("vbv"));
    let two = verify(&units);
    assert_eq!(
        (two.rate.violations, two.sub_tick, two.occupancy.passed),
        (1, 0, 1)
    );
    assert_eq!(two.worst_min_ticks, 1.6);
    let mut ambiguous = units;
    for u in &mut ambiguous {
        u.sequence.progressive_sequence = false;
    }
    assert_eq!(verify(&ambiguous[..2]).rate.indeterminate, 1);
}

#[test]
fn uncertain_later_delay_does_not_erase_a_measured_overflow() {
    // At t0, marker 1 is already in the buffer, followed by 1/3600
    // of the next 400 bytes. Marker 2 proves the overflow before the
    // unreliable delay on AU 3 is encountered.
    let units = [(2022, 0), (400, 1), (400, 2), (400, 3), (400, 5)].map(|(size, tr)| {
        let mut u = picture(size, 3601);
        u.sequence.low_delay = true;
        u.sequence.bit_rate_value = 5000;
        u.picture.temporal_reference = tr;
        u
    });
    let issue = failed(&units);
    assert_eq!((issue.at.au, issue.reason), (0, "buffer overflow"));
}

#[test]
fn unknown_delay_still_allows_a_later_capacity_check() {
    let mut units = [low(100, 0), low(2048, 2), low(100, 4)];
    for u in &mut units {
        u.picture.vbv_delay = 9000;
    }
    let issue = failed(&units);
    assert_eq!(
        (issue.at.au, issue.reason),
        (1, "big picture requires a full buffer")
    );
}
