//! Static arithmetic check with frame buffer intercept. See the historical
//! ISO/IEC 13818-4 procedure §2.4.4.4 (2004 edition: §6.4.4).
//! Only the test build can instantiate the comparison path. The parser,
//! VLCs, vector derivation and picture layout are shared, so this is not
//! an independent implementation of the complete reference decoder.
extern crate std;

use super::{
    AccessUnit, BlockMode, DecodeError, Decoder, Matrices, Parser, Step, planes, transform,
};
use crate::video::Reject;
use alloc::vec::Vec;
use std::{env, fs::File, io::Read, println};

mod prediction;
pub(super) use prediction::predict;
mod tests;

#[derive(Default)]
pub(super) struct Oracle {
    // One entry per run of eight samples. Field DCT can alternate the
    // transform classification on successive lines in the same frame.
    pub(super) transformed: [Vec<bool>; 3],
    range: Range,
}

#[derive(Clone, Copy, Debug, Default)]
struct Range {
    extrema: Option<(i32, i32)>,
    outside: u64,
}

impl Range {
    // Test material diagnostic from the historical §2.4.4.3. Never
    // exclude these samples from the output comparison.
    fn record(&mut self, value: i32) {
        let (min, max) = self.extrema.get_or_insert((value, value));
        *min = (*min).min(value);
        *max = (*max).max(value);
        self.outside += u64::from(!(-384..=383).contains(&value));
    }
}

impl Oracle {
    pub(super) fn begin(&mut self, luma: usize) -> &mut Self {
        for (flags, size) in self.transformed.iter_mut().zip([luma, luma / 4, luma / 4]) {
            flags.clear();
            flags.resize(size / 8, false);
        }
        self
    }

    // Recompute from signed VLC levels, never from the fixed-point
    // decoder's dequantized block. H.262 §§7.4–7.5 and Annex D.9.1.
    pub(super) fn coefficients<const MPEG1: bool>(
        levels: [i32; 64],
        mode: &BlockMode,
        matrices: &Matrices,
    ) -> [i32; 64] {
        let weights = if mode.intra {
            &matrices.intra
        } else {
            &matrices.inter
        };
        let mut coeffs = [0; 64];
        for (k, level) in levels.into_iter().enumerate() {
            if mode.intra && k == 0 {
                coeffs[0] = (level << (3 - mode.pic.intra_dc_precision)).clamp(0, 2047);
            } else if level != 0 {
                let twice = 2 * level.abs() + i32::from(!mode.intra);
                let mut magnitude = twice * i32::from(weights[k]) * mode.scale / 32;
                if MPEG1 && magnitude > 0 && magnitude % 2 == 0 {
                    magnitude -= 1;
                }
                coeffs[k] = (magnitude * level.signum()).clamp(-2048, 2047);
            }
        }
        if !MPEG1 && coeffs.iter().sum::<i32>() % 2 == 0 {
            coeffs[63] ^= 1;
        }
        coeffs
    }

    pub(super) fn transform<const MPEG1: bool>(
        &mut self,
        levels: [i32; 64],
        mode: &BlockMode,
        matrices: &Matrices,
    ) -> ([i32; 64], bool) {
        let coeffs = Self::coefficients::<MPEG1>(levels, mode, matrices);
        // Integral intra DC with no AC is also checked for exact equality.
        // The MPEG-2 parity correction cannot move it by half a sample.
        let exact_dc = mode.intra && coeffs[0] % 8 == 0 && levels[1..].iter().all(|&v| v == 0);
        let samples = transform::accuracy::reference_idct(&coeffs);
        for sample in samples {
            self.range.record(sample);
        }
        (samples, !exact_dc)
    }
}

#[derive(Default, Debug)]
struct Errors {
    samples: u64,
    different: u64,
    peak: [u8; 3],
}

impl Errors {
    fn record(&mut self, component: usize, delta: u8) {
        self.samples += 1;
        self.different += u64::from(delta != 0);
        self.peak[component] = self.peak[component].max(delta);
    }
}

#[derive(Default, Debug)]
struct Report {
    pictures: usize,
    fields: usize,
    anchors: usize,
    exact: Errors,
    idct: Errors,
    range: Range,
    // Zero-based coded picture, plane, x, y. Never emit picture contents.
    first_failure: Option<(usize, usize, usize, usize)>,
}

struct Check {
    tested: Decoder,
    comparison: Decoder,
    intercept: bool,
    report: Report,
}

impl Check {
    fn new(playback: bool) -> Self {
        let decoder = || {
            if playback {
                Decoder::new().allow_reserved_aspect_ratio()
            } else {
                Decoder::new()
            }
        };
        let mut comparison = decoder();
        comparison.oracle = Some(Oracle::default());
        Self {
            tested: decoder(),
            comparison,
            intercept: true,
            report: Report::default(),
        }
    }

    fn push(&mut self, coded: &[u8], unit: AccessUnit) -> Result<(), DecodeError> {
        // Decoder::push permits recovery after losing a field. In a static
        // run that would discard samples and invalidate the comparison.
        let pending = self.tested.first_field.is_some();
        if pending && unit.picture_offset != 0 {
            return Err(DecodeError::InvalidPicture);
        }
        let complete = self.tested.push(coded)?.is_some();
        if self.comparison.push(coded)?.is_some() != complete {
            return Err(DecodeError::InvalidPicture);
        }
        self.compare(unit);
        Ok(())
    }

    fn compare(&mut self, unit: AccessUnit) {
        let pic = unit.picture;
        let first = self.tested.first_field.is_some();
        let stride = usize::from(unit.sequence.width).next_multiple_of(16);
        let field = pic.picture_structure != 3;
        let oracle = self.comparison.oracle.as_ref().unwrap();
        let luma = oracle.transformed[0].len() * 8;
        let bytes = luma + luma / 2;
        // An unfinished anchor occupies the older buffer. Completed I/P
        // frames have already rotated. Both B fields use the scratch buffer.
        let (actual, expected) = if pic.coding_type == 3 {
            (&self.tested.b_pixels, &mut self.comparison.b_pixels)
        } else if first {
            (&self.tested.previous, &mut self.comparison.previous)
        } else {
            (&self.tested.latest, &mut self.comparison.latest)
        };
        let actual = &actual[..bytes];
        let expected = &mut expected[..bytes];
        let anchor = self.intercept
            && matches!(pic.coding_type, 1 | 2)
            && (first || self.tested.reference.is_some());
        // Compare before replacing the anchor. In an I/P or P/P pair the
        // second field can already predict from the first one. Each parity
        // is measured once, including chroma and coded edge padding.
        let mut base = 0;
        for (component, plane) in planes(actual).into_iter().enumerate() {
            let width = if component == 0 { stride } else { stride / 2 };
            for (y, line) in plane.chunks_exact(width).enumerate() {
                if field && y % 2 != usize::from(pic.picture_structure - 1) {
                    continue;
                }
                let start = base + y * width;
                let other = &mut expected[start..start + width];
                for (x, (&a, &b)) in line.iter().zip(other.iter()).enumerate() {
                    let transformed = oracle.transformed[component][(y * width + x) / 8];
                    let delta = a.abs_diff(b);
                    let limit = if transformed {
                        self.report.idct.record(component, delta);
                        2
                    } else {
                        self.report.exact.record(component, delta);
                        0
                    };
                    if delta > limit {
                        self.report.first_failure.get_or_insert((
                            self.report.pictures,
                            component,
                            x,
                            y,
                        ));
                    }
                }
                if anchor {
                    other.copy_from_slice(line);
                }
            }
            base += plane.len();
        }
        self.report.pictures += 1;
        self.report.fields += usize::from(field);
        self.report.anchors += usize::from(anchor);
        self.report.range = oracle.range;
    }
}

fn run(data: &[u8], playback: bool) -> Result<Report, DecodeError> {
    compare_stream(data, playback, true)
}

fn compare_stream(mut data: &[u8], playback: bool, intercept: bool) -> Result<Report, DecodeError> {
    let mut parser = Parser::new();
    if playback {
        parser = parser.allow_reserved_aspect_ratio();
    }
    let mut check = Check::new(playback);
    check.intercept = intercept;
    while !data.is_empty() {
        let unit = match parser.parse(data, true) {
            Step::Picture(unit) => unit,
            Step::Skip {
                size,
                reason: Reject::Unsynchronized,
            } if data[..size].iter().all(|&v| v == 0) => {
                data = &data[size..];
                continue;
            }
            _ => return Err(DecodeError::InvalidPicture),
        };
        check.push(&data[..unit.size], unit)?;
        data = &data[unit.size..];
    }
    if check.tested.first_field.is_some() {
        return Err(DecodeError::NeedSecondField);
    }
    if check.report.pictures == 0 {
        return Err(DecodeError::InvalidPicture);
    }
    Ok(check.report)
}

#[test]
#[ignore = "optional local elementary stream, never requires ISO files"]
fn local_stream() -> Result<(), DecodeError> {
    // An ordinary --ignored test run must work without licensed material.
    let Some(path) = env::var_os("MPEG2_STATIC_ES") else {
        println!("No MPEG2_STATIC_ES, running the synthetic static checks only");
        tests::controlled_prediction_chain();
        return Ok(());
    };
    const MAX: u64 = 128 * 1024 * 1024;
    let mut data = Vec::new();
    File::open(path)
        .unwrap()
        .take(MAX + 1)
        .read_to_end(&mut data)
        .unwrap();
    assert!(data.len() as u64 <= MAX);
    let playback = env::var_os("MPEG2_STATIC_PLAYBACK").is_some_and(|v| v == "1");
    let mode = if playback { "playback" } else { "default" };
    let r = run(&data, playback).inspect_err(|error| {
        println!("static_mode={mode} decoding=incomplete error={error:?}");
    })?;
    let (min, max) = r.range.extrema.unwrap_or_default();
    println!(
        "static_mode={mode} decoding=complete arithmetic={} pictures={} fields={} anchors={} exact={} exact_diff={} exact_peak={},{},{} idct={} idct_diff={} idct_peak={},{},{} outside_range={} raw_min={min} raw_max={max}",
        if r.first_failure.is_some() {
            "mismatch"
        } else {
            "passed"
        },
        r.pictures,
        r.fields,
        r.anchors,
        r.exact.samples,
        r.exact.different,
        r.exact.peak[0],
        r.exact.peak[1],
        r.exact.peak[2],
        r.idct.samples,
        r.idct.different,
        r.idct.peak[0],
        r.idct.peak[1],
        r.idct.peak[2],
        r.range.outside
    );
    if env::var_os("MPEG2_STATIC_DRIFT").is_some_and(|v| v == "1") {
        // Same arithmetic, but let both decoders keep their own anchors.
        // This is a control experiment, never a second acceptance gate.
        let free = compare_stream(&data, playback, false)?;
        assert_eq!(free.pictures, r.pictures);
        assert_eq!(free.exact.samples, r.exact.samples);
        assert_eq!(free.idct.samples, r.idct.samples);
        println!(
            "free_exact_diff={} free_idct_diff={} free_peak={}",
            free.exact.different,
            free.idct.different,
            free.exact
                .peak
                .into_iter()
                .chain(free.idct.peak)
                .max()
                .unwrap()
        );
    }
    if let Some((picture, component, x, y)) = r.first_failure {
        println!("failure_at={picture},{component},{x},{y}");
        panic!("static arithmetic comparison failed");
    }
    Ok(())
}
