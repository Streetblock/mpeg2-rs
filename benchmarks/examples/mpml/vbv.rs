//! H.262 Annex C for raw MPEG-2 video in decoding order. Keep the
//! hypothetical input buffer independent of playback and pixel comparison.
use mpeg2::video::{AccessUnit, Sequence};
use std::collections::VecDeque;

#[path = "vbv/timing.rs"]
mod timing;
#[path = "vbv/trace.rs"]
mod trace;
use timing::Timing;
use trace::Trace;

#[derive(Clone, Copy, Debug)]
struct At {
    offset: usize,
    au: usize,
}

#[derive(Clone, Copy, Debug)]
struct Issue {
    at: At,
    reason: &'static str,
    uncertain: bool,
}

impl At {
    fn issue(self, reason: &'static str) -> Issue {
        Issue {
            at: self,
            reason,
            uncertain: false,
        }
    }

    fn unknown(self, reason: &'static str) -> Issue {
        Issue {
            at: self,
            reason,
            uncertain: true,
        }
    }
}

// One time unit is 1 / (90 000 * frame_rate_numerator) s. Thus both
// 90 kHz ticks and half-frame periods are integral, even at 30000/1001.
// With the 128 MiB input limit, syntax-bounded rates and frame periods,
// even products of bit positions and time differences fit easily in i128.
#[derive(Clone, Copy, PartialEq)]
struct Config {
    capacity: i128,
    rate: i128,
    tick: i128,
    field: i128,
    progressive: bool,
    low_delay: bool,
}

impl Config {
    fn new(seq: Sequence) -> Self {
        Self {
            capacity: i128::from(seq.vbv_buffer_size) * 16_384,
            rate: i128::from(seq.bit_rate_value) * 400,
            tick: seq.frame_rate.0.into(),
            field: 45_000 * i128::from(seq.frame_rate.1),
            progressive: seq.progressive_sequence,
            low_delay: seq.low_delay,
        }
    }

    fn second(self) -> i128 {
        90_000 * self.tick
    }
}

#[derive(Clone, Copy)]
struct Point {
    time: i128,
    bits: i128,
}

struct Removal {
    at: At,
    time: i128,
    end: i128,
}

// C.3.1. A marker is the arrival of the LAST bit of a picture start code.
// Several later markers can arrive before the first removal. Retain only
// outstanding removals within vbv_delay (< 0.73 s), not the whole stream.
#[derive(Default)]
struct Explicit {
    left: Option<Point>,
    pending: VecDeque<Removal>,
    peak: i128,
    rate_issue: Option<Issue>,
    occupancy_issue: Option<Issue>,
    unknown_delay: Option<Issue>,
    trace: Option<Box<Trace>>,
    has_interval: bool,
    lag: i128,
    max_lag: i128,
}

impl Explicit {
    fn push(&mut self, cfg: Config, marker: Point, removal: Removal) -> Result<(), Issue> {
        if let Some(left) = self.left {
            let dt = marker.time - left.time;
            if dt <= 0 {
                return Err(removal.at.issue("non-increasing start-code arrival"));
            }
            // Largest time shortfall over ANY consecutive marker span.
            // Keep it scaled by Rmax. A small excess on each interval
            // can still accumulate to much more than one 90 kHz tick.
            let excess = (marker.bits - left.bits) * cfg.second() - cfg.rate * dt;
            self.has_interval = true;
            self.lag = (self.lag + excess).max(0);
            self.max_lag = self.max_lag.max(self.lag);
            if let Some(trace) = &mut self.trace {
                trace.interval(cfg, removal.at, excess, self.max_lag);
            }
            if excess > 0 {
                // Keep measuring occupancy at the signalled times even
                // if the implied delivery rate exceeds its separate limit.
                self.rate_issue
                    .get_or_insert(removal.at.issue("input rate above bit_rate"));
            }
            self.segment(cfg, left, marker);
        }
        self.left = Some(marker);
        if self.occupancy_issue.is_none() || self.trace.is_some() {
            self.pending.push_back(removal);
        }
        Ok(())
    }

    fn segment(&mut self, cfg: Config, left: Point, right: Point) {
        let dt = right.time - left.time;
        while self.pending.front().is_some_and(|p| p.time <= right.time) {
            let p = self.pending.pop_front().unwrap();
            let start = p.at.offset as i128 * 8;
            // Keep the denominator until after the C.5/C.6 comparisons.
            let fullness =
                (left.bits - start) * dt + (right.bits - left.bits) * (p.time - left.time);
            let failure = if fullness > cfg.capacity * dt {
                Some(("buffer overflow", cfg.capacity))
            } else if fullness < (p.end - start) * dt {
                Some(("buffer underflow", p.end - start))
            } else {
                None
            };
            if let Some((reason, limit)) = failure {
                let issue = p.at.issue(reason);
                self.occupancy_issue.get_or_insert(issue);
                if let Some(trace) = &self.trace {
                    trace.boundary(
                        cfg,
                        issue,
                        left,
                        right,
                        start + limit,
                        fullness - limit * dt,
                    );
                } else {
                    self.pending.clear();
                    return;
                }
            }
            // Round outward only for the human-readable upper bound.
            self.peak = self.peak.max((fullness + dt - 1) / dt);
        }
    }

    fn finish(&mut self, cfg: Config) -> Result<i128, Issue> {
        if self.unknown_delay.is_none()
            && let (Some(left), Some(last)) = (self.left, self.pending.back())
        {
            // C.3.1 permits any final rate strictly below Rmax. Finishing
            // exactly at the last removal minimizes occupancy at every earlier
            // removal. All preceding pictures already arrived before 'left'.
            let right = Point {
                time: last.time,
                bits: last.end,
            };
            self.segment(cfg, left, right);
        }
        match self.occupancy_issue.or(self.unknown_delay) {
            Some(issue) => Err(issue),
            None => Ok(self.peak),
        }
    }
}

// C.3.2. The source pauses whenever the buffer is full. 'level' is
// scaled by cfg.second() so fractional input bits survive each removal.
struct Full {
    level: i128,
    total: i128,
    // At EOF there may be fewer bits left than the model can admit.
    // A recheck at capacity violates C.7 only if that many bits exist.
    full_recheck: Option<(i128, At)>,
}

impl Full {
    fn remove(&mut self, cfg: Config, at: At, bits: i128, fields: u8) -> Result<i128, Issue> {
        let cap = cfg.capacity * cfg.second();
        let need = bits * cfg.second();
        let mut waits = 0;
        if self.level < need {
            if !cfg.low_delay {
                return Err(at.issue("buffer underflow"));
            }
            // C.7 re-examines every two field periods. Jump directly to
            // the first successful examination, even for very low rates.
            let step = 2 * cfg.field * cfg.rate;
            waits = (need - self.level + step - 1) / step;
            self.level += waits * step;
            if self.level >= cap {
                self.full_recheck
                    .get_or_insert((self.total + cfg.capacity, at));
                self.level = cap;
            }
        }
        self.total += bits;
        if let Some((threshold, location)) = self.full_recheck
            && self.total >= threshold
        {
            return Err(location.issue("full buffer at big-picture recheck"));
        }
        self.level = (self.level - need + i128::from(fields) * cfg.field * cfg.rate).min(cap);
        Ok(waits)
    }
}

enum Input {
    Full(Full),
    Explicit(Explicit),
}

struct Model {
    timing: Timing,
    input: Input,
    time: i128,
    failure: Option<Issue>,
}

impl Model {
    fn new(cfg: Config, full: bool, previous: u8, details: bool) -> Self {
        let input = if full {
            Input::Full(Full {
                level: cfg.capacity * cfg.second(),
                total: 0,
                full_recheck: None,
            })
        } else {
            Input::Explicit(Explicit {
                trace: details.then(|| Box::new(Trace::new(previous))),
                ..Explicit::default()
            })
        };
        Self {
            timing: Timing::new(previous),
            input,
            time: 0,
            failure: None,
        }
    }

    fn push(
        &mut self,
        cfg: Config,
        unit: AccessUnit,
        at: At,
        next: Option<AccessUnit>,
    ) -> Result<(), Issue> {
        let p = unit.picture;
        let fields = self.timing.advance(unit.sequence, p);
        // §6.3.9. Only the next picture reveals the number of skipped
        // frame periods (modulo 1024), including at GOP and field boundaries.
        let gap = if cfg.low_delay {
            next.map(|n| {
                let base = if n.gop.is_some() {
                    0
                } else {
                    p.temporal_reference + u16::from(!self.timing.second_field())
                };
                (n.picture.temporal_reference + 1024 - base) % 1024
            })
        } else {
            None
        };
        let waits = match &mut self.input {
            Input::Full(full) => full.remove(cfg, at, unit.size as i128 * 8, fields)?,
            Input::Explicit(explicit) => {
                if gap.is_some_and(|k| k != 0) {
                    if unit.size as i128 * 8 == cfg.capacity {
                        return Err(at.issue("big picture requires a full buffer"));
                    }
                    // §6.3.9 explicitly permits inaccurate finite delays here.
                    explicit
                        .unknown_delay
                        .get_or_insert(at.unknown("finite vbv_delay on low-delay big picture"));
                }
                if explicit.unknown_delay.is_some() {
                    // The marker timeline is no longer reliable. Keep
                    // checking subsequent big-picture sizes and preserve
                    // violations measured before this gap.
                    return Ok(());
                }
                let marker = Point {
                    time: self.time - i128::from(p.vbv_delay) * cfg.tick,
                    bits: (at.offset + unit.picture_offset + 4) as i128 * 8,
                };
                let removal = Removal {
                    at,
                    time: self.time,
                    end: (at.offset + unit.size) as i128 * 8,
                };
                explicit.push(cfg, marker, removal)?;
                0
            }
        };
        self.time += i128::from(fields) * cfg.field;
        if let Some(k) = gap {
            if waits % 1024 != i128::from(k) {
                return Err(at.issue("temporal_reference disagrees with VBV rechecks"));
            }
        } else if waits != 0 {
            return Err(at.issue("big picture at sequence end"));
        }
        Ok(())
    }

    fn finish(mut self, cfg: Config) -> Result<i128, Issue> {
        if let Some(issue) = self.failure {
            return Err(issue);
        }
        match &mut self.input {
            Input::Full(full) => Ok(full.total.min(cfg.capacity)),
            Input::Explicit(explicit) => explicit.finish(cfg),
        }
    }
}

struct Check {
    cfg: Config,
    full: bool,
    models: Vec<Model>,
    pending: Option<(AccessUnit, At)>,
    invalid: Option<Issue>,
}

// Merge the possible first intervals independently for buffer occupancy
// and for the complete check (including the C.3.1 rate constraint).
#[derive(Default)]
struct Trials {
    peak: Option<i128>,
    failure: Option<Issue>,
}

impl Trials {
    fn record(&mut self, result: Result<i128, Issue>) {
        match result {
            Ok(bits) => self.peak = Some(bits.max(self.peak.unwrap_or(0))),
            Err(issue) => {
                self.failure.get_or_insert(issue);
            }
        }
    }

    fn verdict(self) -> Result<i128, Issue> {
        match (self.peak, self.failure) {
            (Some(bits), None) => Ok(bits),
            (Some(_), Some(issue)) => Err(issue
                .at
                .unknown("verdict depends on initial anchor duration")),
            (None, Some(issue)) => Err(issue),
            (None, None) => unreachable!("at least one initial interval"),
        }
    }
}

#[derive(Default)]
struct Report {
    occupancy: Trials,
    combined: Trials,
    // Minimum and maximum across the possible first intervals, in
    // scaled time units, plus the size of one tick on that scale.
    rate_lag: Option<(i128, i128, i128)>,
}

impl Check {
    fn new(unit: AccessUnit, details: bool) -> Self {
        let cfg = Config::new(unit.sequence);
        let full = unit.picture.vbv_delay == u16::MAX;
        let models = timing::initial_durations(unit.sequence)
            .iter()
            .map(|&previous| Model::new(cfg, full, previous, details))
            .collect();
        Self {
            cfg,
            full,
            models,
            pending: None,
            invalid: None,
        }
    }

    fn push(&mut self, unit: AccessUnit, at: At) {
        if self.invalid.is_some() {
            return;
        }
        // A repeated sequence header is not a buffer reset (§6.1.1.6).
        self.invalid = if self.cfg != Config::new(unit.sequence) {
            Some(at.issue("changed VBV configuration"))
        } else if self.full != (unit.picture.vbv_delay == u16::MAX) {
            Some(at.issue("mixed vbv_delay modes"))
        } else if unit.size as i128 * 8 > self.cfg.capacity {
            Some(at.issue("picture exceeds buffer capacity"))
        } else if self.cfg.low_delay && unit.picture.coding_type == 3 {
            Some(at.issue("B-picture in low-delay sequence"))
        } else {
            None
        };
        if self.invalid.is_none() {
            self.advance(Some(unit));
            self.pending = Some((unit, at));
        }
    }

    fn advance(&mut self, next: Option<AccessUnit>) {
        if let Some((unit, at)) = self.pending.take() {
            for model in &mut self.models {
                if model.failure.is_none() {
                    model.failure = model.push(self.cfg, unit, at, next).err();
                }
            }
        }
    }

    fn finish(mut self) -> Report {
        let mut report = Report::default();
        // The last picture cannot be a big picture, even when an earlier
        // low-delay picture has an unreliable delay. Its tail must fit at
        // a rate strictly below Rmax (C.3.1, C.7).
        if !self.full
            && let Some((last, at)) = self.pending
        {
            let tail = (last.size - last.picture_offset - 4) as i128 * 8;
            let duration = i128::from(last.picture.vbv_delay) * self.cfg.tick;
            if tail * self.cfg.second() >= self.cfg.rate * duration {
                self.invalid
                    .get_or_insert(at.issue("no final input rate below bit_rate"));
            }
        }
        if let Some(issue) = self.invalid {
            report.combined.record(Err(issue));
            report.occupancy.record(Err(issue));
            return report;
        }
        self.advance(None);
        let mut min_lag = i128::MAX;
        let mut max_lag = 0;
        let mut rates_known = !self.full;
        for model in self.models {
            rates_known &= model.failure.is_none();
            let rate_issue = match &model.input {
                Input::Full(_) => None,
                Input::Explicit(e) => {
                    rates_known &= e.has_interval && e.unknown_delay.is_none();
                    min_lag = min_lag.min(e.max_lag);
                    max_lag = max_lag.max(e.max_lag);
                    e.rate_issue
                }
            };
            let occupancy = model.finish(self.cfg);
            report.occupancy.record(occupancy);
            report.combined.record(match (occupancy, rate_issue) {
                (Ok(_), Some(issue)) => Err(issue),
                (Err(issue), Some(rate)) if issue.uncertain => Err(rate),
                _ => occupancy,
            });
        }
        if rates_known {
            report.rate_lag = Some((min_lag, max_lag, self.cfg.tick * self.cfg.rate));
        }
        report
    }
}

#[derive(Default)]
struct Counts {
    passed: usize,
    violations: usize,
    indeterminate: usize,
}

impl Counts {
    fn record(&mut self, verdict: Result<i128, Issue>, name: &str) {
        let issue = match verdict {
            Ok(_) => {
                self.passed += 1;
                return;
            }
            Err(issue) => issue,
        };
        let (kind, count) = if issue.uncertain {
            ("uncertain result", &mut self.indeterminate)
        } else {
            ("violation", &mut self.violations)
        };
        if *count == 0 {
            let At { offset, au } = issue.at;
            eprintln!(
                "first {name} {kind} at byte {offset}, AU {au}: {}",
                issue.reason
            );
        }
        *count += 1;
    }
}

#[derive(Default)]
pub(super) struct Verifier {
    pub(super) details: bool,
    active: Option<Check>,
    full: usize,
    explicit: usize,
    mpeg1: usize,
    combined: Counts,
    occupancy: Counts,
    peak: i128,
    rate: Counts,
    sub_tick: usize,
    worst_min_ticks: f64,
}

impl Verifier {
    pub(super) fn push(&mut self, unit: AccessUnit, offset: usize, au: usize) {
        if unit.mpeg1.is_some() {
            self.finish();
            self.mpeg1 += 1;
            return;
        }
        if unit.picture.vbv_delay == u16::MAX {
            self.full += 1;
        } else {
            self.explicit += 1;
        }
        self.active
            .get_or_insert_with(|| Check::new(unit, self.details))
            .push(unit, At { offset, au });
    }

    pub(super) fn finish(&mut self) {
        let Some(check) = self.active.take() else {
            return;
        };
        let report = check.finish();
        let occupancy = report.occupancy.verdict();
        if let Ok(peak) = occupancy {
            self.peak = self.peak.max(peak);
        }
        self.combined.record(report.combined.verdict(), "VBV");
        self.occupancy.record(occupancy, "VBV occupancy");
        if let Some((min, max, tick)) = report.rate_lag {
            if max == 0 {
                self.rate.passed += 1;
            } else if min == 0 {
                self.rate.indeterminate += 1;
            } else {
                self.rate.violations += 1;
                self.sub_tick += usize::from(min < tick);
                // Only the display value is rounded.
                self.worst_min_ticks = self.worst_min_ticks.max(min as f64 / tick as f64);
            }
        }
    }

    pub(super) fn has_indeterminate(&self) -> bool {
        self.combined.indeterminate != 0
    }

    // On early abort, do not impose end-of-sequence constraints on the
    // pending picture. Only retain failures already forced by the prefix.
    fn prefix_violation(&self) -> bool {
        self.active.as_ref().is_some_and(|check| {
            check.invalid.is_some_and(|e| !e.uncertain)
                || check.models.iter().all(|model| {
                    model.failure.is_some_and(|e| !e.uncertain)
                        || matches!(&model.input, Input::Explicit(e)
                            if e.rate_issue.is_some() || e.occupancy_issue.is_some())
                })
        })
    }

    pub(super) fn warning(&self) -> Option<&'static str> {
        if self.combined.violations != 0 || self.prefix_violation() {
            Some("vbv")
        } else if self.combined.indeterminate != 0 {
            Some("vbv_indeterminate")
        } else {
            None
        }
    }

    pub(super) fn print(&self) {
        if self.prefix_violation() {
            println!("vbv_prefix_violation=1");
        }
        println!(
            "vbv_ffff_aus={} vbv_explicit_aus={} vbv_skipped_mpeg1_aus={} vbv_passed={} vbv_violations={} vbv_indeterminate={}",
            self.full,
            self.explicit,
            self.mpeg1,
            self.combined.passed,
            self.combined.violations,
            self.combined.indeterminate
        );
        println!(
            "vbv_occupancy_passed={} vbv_occupancy_violations={} vbv_occupancy_indeterminate={} vbv_occupancy_peak_bits={}",
            self.occupancy.passed,
            self.occupancy.violations,
            self.occupancy.indeterminate,
            self.peak
        );
        println!(
            "vbv_rate_passed={} vbv_rate_violations={} vbv_rate_indeterminate={} vbv_rate_subtick={} vbv_rate_worst_min_ticks={:.6}",
            self.rate.passed,
            self.rate.violations,
            self.rate.indeterminate,
            self.sub_tick,
            self.worst_min_ticks
        );
    }
}

#[cfg(test)]
#[path = "vbv/tests.rs"]
mod tests;
