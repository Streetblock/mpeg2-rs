//! Pair actual handoffs on the common pipeline clock. Neither callback is
//! guaranteed to run first. A cycle contains three pictures and five PES.
use super::Track;
use std::collections::BTreeMap;

const MINUTE: u64 = 500;
const OFFSET_NS: i64 = 12_000_000;
const FRAME_NS: u64 = 40_000_000;

#[derive(Default)]
pub struct Pairs {
    pending: BTreeMap<u64, (Track, u64)>,
    count: u64,
    over_frame: u64,
    peak: u64,
    first: i128,
    last: i128,
    cycles: u64,
}

impl Pairs {
    pub fn new(cycles: u64) -> Self {
        Self {
            cycles,
            ..Self::default()
        }
    }

    pub fn record(&mut self, track: Track, n: u64, time: u64) {
        let group = match track {
            Track::Video => 3,
            Track::Audio => 5,
        };
        if !n.is_multiple_of(group) {
            return;
        }
        let cycle = n / group;
        let Some((other, first)) = self.pending.remove(&cycle) else {
            // Bound storage even on a broken branch. A missing pair
            // necessarily fails the count check after stopping the pipeline.
            if self.pending.len() < 16 {
                self.pending.insert(cycle, (track, time));
            }
            return;
        };
        if track == other {
            return;
        }
        let (video, audio) = if track == Track::Video {
            (time, first)
        } else {
            (first, time)
        };
        let delta = audio as i64 - video as i64 - OFFSET_NS;
        self.count += 1;
        self.peak = self.peak.max(delta.unsigned_abs());
        self.over_frame += u64::from(delta.unsigned_abs() > FRAME_NS);
        if cycle < MINUTE {
            self.first += i128::from(delta);
        }
        if cycle + MINUTE >= self.cycles {
            self.last += i128::from(delta);
        }
    }

    pub fn check(&self) {
        assert_eq!(self.count, self.cycles, "unpaired A/V handoffs");
        assert!(self.pending.is_empty());
        println!(
            "av_pairs={} max_abs_skew_ns={} outside_40ms={}",
            self.count, self.peak, self.over_frame
        );
        // Only judge drift over non-overlapping, full minutes. These are
        // local scheduling targets, independent of the exact media PTS.
        if self.cycles >= 2 * MINUTE {
            let first = self.first / i128::from(MINUTE);
            let last = self.last / i128::from(MINUTE);
            println!(
                "first_minute_ns={first} last_minute_ns={last} drift_ns={}",
                last - first
            );
            assert!(
                self.over_frame * 1000 <= self.cycles,
                "over 0.1% outside one frame"
            );
            assert!(first.abs_diff(last) <= 5_000_000, "A/V drift exceeds 5 ms");
        }
    }
}

#[test]
fn matches_cycle_numbers_despite_jitter_and_reversed_callbacks() {
    let mut pairs = Pairs::new(2);
    pairs.record(Track::Audio, 0, 132_000_000);
    pairs.record(Track::Audio, 1, 156_000_000);
    pairs.record(Track::Video, 0, 125_000_000);
    pairs.record(Track::Video, 1, 160_000_000);
    pairs.record(Track::Video, 3, 240_000_000);
    pairs.record(Track::Audio, 5, 253_000_000);
    assert_eq!(pairs.peak, 5_000_000);
    assert_eq!(pairs.first, -4_000_000);
    pairs.check();
}

#[test]
#[should_panic(expected = "unpaired A/V handoffs")]
fn missing_handoffs_fail_even_if_both_streams_have_the_same_count() {
    let mut pairs = Pairs::new(2);
    pairs.record(Track::Video, 0, 120_000_000);
    pairs.record(Track::Audio, 5, 252_000_000);
    pairs.check();
}

fn two_minutes(extra: impl Fn(u64) -> u64) -> Pairs {
    let mut pairs = Pairs::new(2 * MINUTE);
    for i in 0..2 * MINUTE {
        let video = (i + 1) * 120_000_000;
        pairs.record(Track::Video, i * 3, video);
        pairs.record(Track::Audio, i * 5, video + 12_000_000 + extra(i));
    }
    pairs
}

#[test]
fn a_single_late_handoff_is_distinct_from_sustained_drift() {
    let pairs = two_minutes(|i| if i == 42 { 41_000_000 } else { 0 });
    assert_eq!(pairs.over_frame, 1);
    pairs.check();
}

#[test]
#[should_panic(expected = "over 0.1%")]
fn excessive_outliers_fail_even_if_mean_drift_is_zero() {
    two_minutes(|i| if i % MINUTE == 42 { 41_000_000 } else { 0 }).check();
}

#[test]
#[should_panic(expected = "drift exceeds 5 ms")]
fn drift_fails_even_if_every_pair_is_within_a_frame() {
    two_minutes(|i| if i < MINUTE { 0 } else { 6_000_000 }).check();
}
