//! Translate the core's extended, signed clocks into a shared GStreamer timeline.
use gst::ClockTime;

const HZ: i128 = 27_000_000;

#[derive(Default)]
pub(super) struct Timeline {
    origin: Option<i128>,
    latest: i128,
    jump_announced: bool,
}

impl Timeline {
    pub fn discontinuity(&mut self, has_pcr_pid: bool) {
        // H.222.0 §2.4.3.5 permits signalling the switch before the new PCR.
        // Timestamps before that sample still belong to the previous clock.
        self.jump_announced = has_pcr_pid;
        if !has_pcr_pid {
            self.origin = None;
        }
    }

    pub fn pcr(&mut self, ticks: i64) {
        if self.jump_announced {
            self.origin = None;
            self.jump_announced = false;
        }
        // Keep the segment running across clock restarts. An old unbounded
        // PES can still complete after this sample with its original times.
        self.origin.get_or_insert(i128::from(ticks) - self.latest);
    }

    pub fn resolve(
        &mut self,
        pts: Option<i64>,
        dts: Option<i64>,
        multiple_tracks: bool,
    ) -> (Option<ClockTime>, Option<ClockTime>) {
        let Some(first) = dts.or(pts) else {
            return (None, None);
        };
        // If a multiplex starts before its first PCR, later-arriving audio
        // can precede video. Reserve one second for that lead without waiting
        // indefinitely for the other tracks or changing the epoch mid-PES.
        let headroom = if multiple_tracks { HZ } else { 0 };
        let origin = *self
            .origin
            .get_or_insert(i128::from(first) * 300 - headroom - self.latest);
        let mut map = |t: i64| {
            let ticks = i128::from(t) * 300 - origin;
            let ns = u64::try_from(ticks.max(0) * 1_000_000_000 / HZ).ok()?;
            if ns == u64::MAX {
                return None;
            }
            self.latest = self.latest.max(ticks);
            Some(ClockTime::from_nseconds(ns))
        };
        let presentation = pts.and_then(&mut map);
        (presentation, dts.map_or(presentation, map))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_pes_keeps_its_time_when_a_new_clock_is_announced_early() {
        let mut clock = Timeline::default();
        clock.pcr(27_000_000);
        let old = clock.resolve(Some(99_000), None, false).0.unwrap();
        clock.discontinuity(true);
        let last = clock.resolve(Some(102_600), None, false).0.unwrap();
        clock.pcr(0);
        let next = clock.resolve(Some(9_000), Some(5_400), false);
        assert_eq!(old, ClockTime::from_mseconds(100));
        assert_eq!(last, ClockTime::from_mseconds(140));
        assert_eq!(next.0, Some(ClockTime::from_mseconds(240)));
        assert_eq!(next.1, Some(ClockTime::from_mseconds(200)));
    }

    #[test]
    fn absent_or_unrepresentable_times_remain_unknown() {
        let mut clock = Timeline::default();
        assert_eq!(clock.resolve(None, None, false), (None, None));
        clock.pcr(0);
        assert_eq!(clock.resolve(Some(i64::MAX), None, false), (None, None));
        assert_eq!(clock.resolve(Some(0), None, false).0, Some(ClockTime::ZERO));
    }
}
