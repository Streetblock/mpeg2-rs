//! H.262 Annex C.9–C.12. All intervals are in half-frame periods.
use mpeg2::video::{Picture, Sequence};

// At random access the preceding I/P frame may be unknown (C.3.1).
// Table 8-7 restricts which repeat patterns could have preceded the cut.
pub(super) fn initial_durations(seq: Sequence) -> &'static [u8] {
    if seq.low_delay || matches!(seq.frame_rate, (24_000, 1001) | (24, 1)) {
        return &[2];
    }
    match (seq.progressive_sequence, seq.frame_rate) {
        (false, _) => &[2, 3],
        (true, (60_000, 1001) | (60, 1)) => &[2, 4, 6],
        _ => &[2],
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Timing {
    previous_duration: u8,
    second_field: bool,
}

impl Timing {
    pub(super) fn new(previous_duration: u8) -> Self {
        Self {
            previous_duration,
            second_field: false,
        }
    }

    pub(super) fn second_field(&self) -> bool {
        self.second_field
    }

    // Interval following this coded picture. The caller handles any extra
    // examinations of a low-delay big picture separately (C.7).
    pub(super) fn advance(&mut self, seq: Sequence, p: Picture) -> u8 {
        let reordered_anchor = !seq.low_delay && p.coding_type != 3;
        if p.picture_structure != 3 {
            self.second_field = !self.second_field;
            if self.second_field || !reordered_anchor {
                return 1;
            }
            // C.11. The first field already consumed one period of the
            // previous anchor. The completed field pair itself lasts two.
            return core::mem::replace(&mut self.previous_duration, 2) - 1;
        }

        let duration = match (p.repeat_first_field, seq.progressive_sequence) {
            (false, _) => 2,
            (true, false) => 3,
            (true, true) if p.top_field_first => 6,
            (true, true) => 4,
        };
        if reordered_anchor {
            core::mem::replace(&mut self.previous_duration, duration)
        } else {
            duration
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::unit;
    use super::*;

    #[test]
    fn random_access_durations_obey_table_8_7() {
        let mut seq = unit().sequence;
        for (rate, progressive, interlaced) in [
            ((24_000, 1001), &[2][..], &[2][..]),
            ((24, 1), &[2], &[2]),
            ((25, 1), &[2], &[2, 3]),
            ((30_000, 1001), &[2], &[2, 3]),
            ((30, 1), &[2], &[2, 3]),
            ((50, 1), &[2], &[2, 3]),
            ((60_000, 1001), &[2, 4, 6], &[2, 3]),
            ((60, 1), &[2, 4, 6], &[2, 3]),
        ] {
            seq.frame_rate = rate;
            for (flag, expected) in [(true, progressive), (false, interlaced)] {
                seq.progressive_sequence = flag;
                seq.low_delay = false;
                assert_eq!(initial_durations(seq), expected);
                seq.low_delay = true;
                assert_eq!(initial_durations(seq), [2]);
            }
        }
    }

    #[test]
    fn progressive_repeats_follow_the_previous_anchor_or_the_current_b() {
        let mut seq = unit().sequence;
        seq.progressive_sequence = true;
        seq.frame_rate = (60, 1);
        seq.low_delay = false;
        let mut timing = Timing::new(2);
        let mut p = unit().picture;
        for (kind, repeat, top, expected) in [
            (1, true, true, 2),
            (2, true, false, 6),
            (3, true, true, 6),
            (3, false, false, 2),
            (2, false, false, 4),
        ] {
            p.coding_type = kind;
            p.repeat_first_field = repeat;
            p.top_field_first = top;
            assert_eq!(timing.advance(seq, p), expected);
        }
        seq.low_delay = true;
        p.repeat_first_field = true;
        assert_eq!(timing.advance(seq, p), 4);
        p.top_field_first = true;
        assert_eq!(timing.advance(seq, p), 6);
    }

    #[test]
    fn field_pairs_share_one_reordered_anchor_interval() {
        let mut seq = unit().sequence;
        seq.progressive_sequence = false;
        seq.frame_rate = (30_000, 1001);
        for low_delay in [false, true] {
            seq.low_delay = low_delay;
            let mut timing = Timing::new(2);
            let mut p = unit().picture;
            p.coding_type = 1;
            p.repeat_first_field = true;
            assert_eq!(timing.advance(seq, p), if low_delay { 3 } else { 2 });
            p.repeat_first_field = false;
            if !low_delay {
                p.coding_type = 3;
                for structure in [1, 2] {
                    p.picture_structure = structure;
                    assert_eq!(timing.advance(seq, p), 1);
                }
                p.picture_structure = 3;
                p.repeat_first_field = true;
                assert_eq!(timing.advance(seq, p), 3);
                p.repeat_first_field = false;
            }
            // Bottom-first I/P pair, then top-first P/P pair.
            for (kind, structure, second, interval) in [
                (1, 2, false, 1),
                (2, 1, true, if low_delay { 1 } else { 2 }),
                (2, 1, false, 1),
                (2, 2, true, 1),
                (2, 3, false, 2),
            ] {
                p.coding_type = kind;
                p.picture_structure = structure;
                assert_eq!(timing.second_field(), second);
                assert_eq!(timing.advance(seq, p), interval);
            }
        }
    }
}
