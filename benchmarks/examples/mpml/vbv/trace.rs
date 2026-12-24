//! Optional diagnostics for finite vbv_delay. The trace never feeds back
//! into the C.3.1 rate or C.5–C.7 occupancy decisions.
use super::{At, Config, Issue, Point};

#[derive(Default)]
pub(super) struct Trace {
    initial_fields: u8,
    drift: i128,
    min: i128,
    max: i128,
}

impl Trace {
    pub(super) fn new(initial_fields: u8) -> Self {
        Self {
            initial_fields,
            ..Self::default()
        }
    }

    // At Rmax the expected arrival times are fixed up to one common
    // phase. The range of the residuals includes the first marker (0).
    // Both positive and negative drift matter, unlike the rate bound.
    pub(super) fn interval(&mut self, cfg: Config, at: At, excess: i128, lag: i128) {
        self.drift += excess;
        self.min = self.min.min(self.drift);
        self.max = self.max.max(self.drift);
        let tick = cfg.tick * cfg.rate;
        let span = self.max - self.min;
        eprintln!(
            "vbv_interval initial_fields={} au={} excess_ticks={:.6} max_lag_ticks={:.6} rmax_span_ticks={:.6} rmax_span_lt_tick={}",
            self.initial_fields,
            at.au,
            excess as f64 / tick as f64,
            lag as f64 / tick as f64,
            span as f64 / tick as f64,
            span < tick
        );
    }

    pub(super) fn boundary(
        &self,
        cfg: Config,
        issue: Issue,
        left: Point,
        right: Point,
        target: i128,
        delta: i128,
    ) {
        // Invert the linear arrival curve at the exact bit position of
        // the boundary. Never extrapolate across a possible rate change.
        let bits = delta.abs() as f64 / (right.time - left.time) as f64;
        let ticks = crossing_ticks(cfg, left, right, target, delta)
            .map_or_else(|| "outside_segment".to_owned(), |t| format!("{t:.6}"));
        eprintln!(
            "vbv_boundary initial_fields={} au={} error_bits={bits:.6} error_ticks={ticks} {}",
            self.initial_fields, issue.at.au, issue.reason
        );
    }
}

fn crossing_ticks(
    cfg: Config,
    left: Point,
    right: Point,
    target: i128,
    delta: i128,
) -> Option<f64> {
    (left.bits..=right.bits)
        .contains(&target)
        .then(|| delta.abs() as f64 / ((right.bits - left.bits) * cfg.tick) as f64)
}

#[cfg(test)]
mod tests {
    use super::super::tests::unit;
    use super::*;

    #[test]
    fn cbr_span_includes_the_first_marker_and_both_directions_of_drift() {
        let cfg = Config::new(unit().sequence);
        let tick = cfg.tick * cfg.rate;
        let mut trace = Trace::new(2);
        let at = At { au: 1, offset: 100 };
        trace.interval(cfg, at, -tick / 2, 0);
        assert_eq!((trace.min, trace.max), (-tick / 2, 0));
        trace.interval(cfg, at, tick, tick);
        assert_eq!(trace.max - trace.min, tick);
        trace.interval(cfg, at, -2 * tick, tick);
        assert_eq!(trace.max - trace.min, 2 * tick);
    }

    #[test]
    fn crossing_time_uses_the_local_slope_and_never_extrapolates() {
        let cfg = Config::new(unit().sequence);
        let left = Point { time: 0, bits: 100 };
        let right = Point {
            time: 3 * cfg.tick,
            bits: 112,
        };
        // Two bits at four bits per tick. The deviation is scaled
        // by the segment duration, exactly as in Explicit::segment.
        for delta in [-2, 2] {
            assert_eq!(
                crossing_ticks(cfg, left, right, 106, delta * right.time),
                Some(0.5)
            );
        }
        for outside in [99, 113] {
            assert_eq!(crossing_ticks(cfg, left, right, outside, right.time), None);
        }
    }
}
