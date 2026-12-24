//! Check one raw elementary stream in presentation order. An optional
//! tightly packed I420 reference and explicit limits enable a pixel check.
//! Never silently treat successful parsing as a decoder conformance verdict.
#![forbid(unsafe_code)]
use mpeg2::video::{DisplayDecoder, Frame, Parser, PredictionCounts, Reject, Step};
use std::io::{BufReader, Read};
use std::{env, fs::File, process::ExitCode};

#[path = "mpml/headers.rs"]
mod headers;
#[path = "mpml/vbv.rs"]
mod vbv;

#[derive(Default)]
struct Stats {
    coded: usize,
    fields: usize,
    frames: usize,
    kinds: [usize; 4],
    padding: usize,
    headers: usize,
    prediction_macroblocks: u64,
    prediction_max: u8,
    prediction_violations: u64,
    prediction_indeterminate: u64,
    vbv: vbv::Verifier,
    worst_peak: [u8; 3],
    worst_mean: [f64; 3],
}

impl Stats {
    fn record_predictions(&mut self, counts: PredictionCounts, offset: usize) {
        if self.prediction_violations == 0
            && let Some(p) = counts.first_violation
        {
            eprintln!(
                "first prediction_count >= 132 at byte {offset}, AU {}, MB ({}, {}), picture_structure={}",
                self.coded, p.column, p.row, p.picture_structure
            );
        }
        self.prediction_macroblocks += u64::from(counts.macroblocks);
        self.prediction_max = self.prediction_max.max(counts.maximum);
        self.prediction_violations += u64::from(counts.violations);
        self.prediction_indeterminate += u64::from(counts.indeterminate);
    }

    // Keep diagnostics independent even if one stream has multiple issues.
    // The batch runner uses this primary status only after a complete decode.
    fn input_warning(&self) -> Option<&'static str> {
        if self.prediction_violations != 0 {
            Some("prediction")
        } else if self.prediction_indeterminate != 0 {
            Some("prediction_indeterminate")
        } else if self.headers != 0 {
            Some("profile")
        } else {
            self.vbv.warning()
        }
    }
}

struct Reference<R> {
    input: R,
    peak: u8,
    mean: f64,
    failed: Option<String>,
}

impl<R: Read> Reference<R> {
    fn compare(&mut self, frame: Frame<'_>, stats: &mut Stats) -> Result<(), String> {
        let mut line = [0u8; 768];
        for (i, plane) in [frame.y, frame.cb, frame.cr].into_iter().enumerate() {
            let name = ["Y", "Cb", "Cr"][i];
            let mut peak = 0u8;
            let mut sum = 0u64;
            for samples in plane.rows() {
                let row = line
                    .get_mut(..samples.len())
                    .ok_or("unsupported plane width")?;
                self.input
                    .read_exact(row)
                    .map_err(|e| format!("reference frame {} {name}: {e}", stats.frames))?;
                for (&actual, &expected) in samples.iter().zip(row.iter()) {
                    let delta = actual.abs_diff(expected);
                    peak = peak.max(delta);
                    sum += u64::from(delta);
                }
            }
            let mean = sum as f64 / (plane.width() * plane.height()) as f64;
            stats.worst_peak[i] = stats.worst_peak[i].max(peak);
            stats.worst_mean[i] = stats.worst_mean[i].max(mean);
            if (peak > self.peak || mean > self.mean) && self.failed.is_none() {
                self.failed = Some(format!(
                    "frame {} {name}: peak {peak}, MAE {mean:.8}",
                    stats.frames
                ));
            }
        }
        Ok(())
    }
}

fn run<R: Read>(
    data: &[u8],
    mut reference: Option<Reference<R>>,
    stats: &mut Stats,
) -> Result<(), String> {
    // Measure reconstruction even when the aspect code is reserved. The
    // separate profile check below still fails the overall verdict.
    let mut parser = Parser::new().allow_reserved_aspect_ratio();
    let mut decoder = DisplayDecoder::new()
        .allow_reserved_aspect_ratio()
        .check_prediction_counts();
    let mut offset = 0;
    let mut group = 0;
    let mut last = None;
    let mut emit =
        |(epoch, tag): (usize, u16), frame: Frame<'_>, stats: &mut Stats| -> Result<(), String> {
            if tag != frame.picture.temporal_reference {
                return Err(format!("tag mismatch on output {}", stats.frames));
            }
            if let Some((prior, tr)) = last
                && prior == epoch
                && !frame.sequence.low_delay
                && tag != (tr + 1) % 1024
            {
                return Err(format!(
                    "temporal_reference {tr} -> {tag} on output {}",
                    stats.frames
                ));
            }
            last = Some((epoch, tag));
            if let Some(r) = &mut reference {
                r.compare(frame, stats)?;
            }
            match frame.picture.coding_type {
                kind @ 1..=4 => stats.kinds[usize::from(kind - 1)] += 1,
                kind => return Err(format!("unexpected picture type {kind}")),
            }
            stats.frames += 1;
            Ok(())
        };
    while offset < data.len() {
        let tail = &data[offset..];
        let unit = match parser.parse(tail, true) {
            Step::Picture(unit) => unit,
            // Only zero stuffing outside pictures is harmless. Never drop
            // rejected access units to force a match with a shorter oracle.
            Step::Skip {
                size,
                reason: Reject::Unsynchronized,
            } if tail[..size].iter().all(|&b| b == 0) => {
                stats.padding += size;
                offset += size;
                continue;
            }
            bad => return Err(format!("byte {offset}, AU {}: {bad:?}", stats.coded)),
        };
        let coded = &tail[..unit.size];
        if unit.gop.is_some() {
            group += 1;
        }
        let bounds = if let Some(legacy) = unit.mpeg1 {
            headers::mpeg1(unit.sequence, unit.picture, legacy)
        } else {
            headers::check(unit.sequence, unit.picture, coded)
        };
        if let Err(why) = bounds {
            if stats.headers == 0 {
                eprintln!("first header outside selected bounds at byte {offset}: {why}");
            }
            stats.headers += 1;
        }
        let tag = (group, unit.picture.temporal_reference);
        if let Some((tag, frame)) = decoder
            .push(coded, tag)
            .map_err(|e| format!("byte {offset}, AU {}: {e:?}", stats.coded))?
        {
            emit(tag, frame, stats)?;
        }
        // §7.6 counts belong to the coded AU, including a first field.
        // The frame just emitted may be an earlier reference picture.
        stats.record_predictions(
            decoder
                .prediction_counts()
                .ok_or("missing prediction_count report")?,
            offset,
        );
        stats.vbv.push(unit, offset, stats.coded);
        stats.coded += 1;
        stats.fields += usize::from(unit.picture.picture_structure != 3);
        offset += unit.size;
        if coded.ends_with(&[0, 0, 1, 0xb7]) {
            stats.vbv.finish();
            if let Some((tag, frame)) = decoder.drain() {
                emit(tag, frame, stats)?;
            }
            group += 1;
        }
    }
    stats.vbv.finish();
    if decoder.pending_field().is_some() {
        return Err("unpaired final field".into());
    }
    if let Some((tag, frame)) = decoder.drain() {
        emit(tag, frame, stats)?;
    }
    if stats.frames == 0
        || !stats.fields.is_multiple_of(2)
        || stats.frames + stats.fields / 2 != stats.coded
    {
        return Err("missing or extra frame".into());
    }
    if let Some(mut r) = reference {
        if r.input.read(&mut [0]).map_err(|e| e.to_string())? != 0 {
            return Err("extra reference bytes after final frame".into());
        }
        if let Some(why) = r.failed {
            return Err(why);
        }
    }
    Ok(())
}

fn execute() -> Result<ExitCode, String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let details = args.first().is_some_and(|s| s == "--vbv-details");
    let args = &args[usize::from(details)..];
    let reference = match args {
        [_] => None,
        [_, path, peak, mean] => {
            let peak = peak
                .to_str()
                .and_then(|v| v.parse::<u8>().ok())
                .ok_or("invalid peak")?;
            let mean = mean
                .to_str()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| (0.0..=255.0).contains(v))
                .ok_or("invalid mean")?;
            Some(Reference {
                input: BufReader::new(File::open(path).map_err(|e| e.to_string())?),
                peak,
                mean,
                failed: None,
            })
        }
        _ => {
            return Err(
                "usage: mpml [--vbv-details] INPUT.m2v [REFERENCE.i420 MAX_PEAK MAX_PLANE_MAE]"
                    .into(),
            );
        }
    };
    let mut stats = Stats::default();
    stats.vbv.details = details;
    let mut data = Vec::new();
    // Bound a single local test case independently of the parser's AU cap.
    const MAX: u64 = 128 * 1024 * 1024;
    File::open(&args[0])
        .and_then(|f| f.take(MAX + 1).read_to_end(&mut data))
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX {
        return Err("test stream exceeds 128 MiB".into());
    }
    let compared = reference.is_some();
    let result = run(&data, reference, &mut stats);
    println!(
        "coded={} fields={} frames={} ipbd={:?} padding={} header_warnings={}",
        stats.coded, stats.fields, stats.frames, stats.kinds, stats.padding, stats.headers
    );
    println!(
        "prediction_macroblocks={} prediction_max={} prediction_violations={} prediction_indeterminate={}",
        stats.prediction_macroblocks,
        stats.prediction_max,
        stats.prediction_violations,
        stats.prediction_indeterminate
    );
    stats.vbv.print();
    if compared {
        println!(
            "peak_y_cb_cr={:?} worst_frame_mae_y_cb_cr={:.8?}",
            stats.worst_peak, stats.worst_mean
        );
    }
    result?;
    // Exit 2 lets the batch runner compare pixels despite input warnings.
    // A decoding or comparison error above always takes priority.
    if let Some(warning) = stats.input_warning() {
        println!("input_warning={warning}");
        return Ok(ExitCode::from(2));
    }
    println!(
        "{}",
        if compared {
            "reference comparison passed"
        } else {
            "decode only, no pixel verdict"
        }
    );
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match execute() {
        Ok(status) => status,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../../tests/pictures/refresh.rs"]
mod refresh;

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: &[u8] = &[
        0, 0, 1, 0xb3, 1, 0, 16, 0x13, 9, 0xc4, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1, 0, 0,
        0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8, 0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80, 0, 0, 1, 1,
        0x13, 0x34, 0xa5, 0x2a, 0xa2,
    ];

    // At 400 bit/s and 25 Hz just two bytes arrive between removals.
    // With vbv_delay = 0xffff the first picture gets the full 2048 bytes.
    fn small_buffer_key() -> Vec<u8> {
        let mut unit = KEY.to_vec();
        unit[8..12].copy_from_slice(&[0, 0, 0x60, 8]);
        unit
    }

    #[test]
    fn vbv_counts_stuffing_and_end_code_but_not_external_padding() {
        for size in [2048, 2049] {
            let mut coded = small_buffer_key();
            coded.resize(size - 4, 0);
            coded.extend([0, 0, 1, 0xb7, 0, 0, 0]);
            let mut stats = Stats::default();
            run::<&[u8]>(&coded, None, &mut stats).unwrap();
            assert_eq!((stats.frames, stats.padding), (1, 3));
            assert_eq!(stats.input_warning(), (size > 2048).then_some("vbv"));
        }
    }

    #[test]
    fn vbv_restarts_at_sequence_end_but_not_at_a_repeated_header() {
        for ended in [false, true] {
            let mut coded = small_buffer_key();
            let mut second = small_buffer_key();
            if ended {
                coded.resize(2044, 0);
                coded.extend([0, 0, 1, 0xb7]);
            } else {
                coded.resize(2048, 0);
                second[27] |= 0x40; // temporal_reference = 1
            }
            coded.extend(second);
            let mut stats = Stats::default();
            run::<&[u8]>(&coded, None, &mut stats).unwrap();
            assert_eq!(stats.frames, 2);
            assert_eq!(stats.input_warning(), (!ended).then_some("vbv"));
        }
    }

    #[test]
    fn vbv_warning_at_eof_preserves_profile_and_pixel_errors() {
        let mut coded = small_buffer_key();
        coded.resize(2049, 0);
        coded[7] = 0x83; // reserved aspect ratio
        let mut stats = Stats::default();
        let bad = Reference {
            input: &[0; 384][..],
            peak: 0,
            mean: 0.0,
            failed: None,
        };
        let error = run(&coded, Some(bad), &mut stats).unwrap_err();
        assert!(error.contains("frame 0 Y"), "{error}");
        assert_eq!(stats.vbv.warning(), Some("vbv"));
        assert_eq!(stats.input_warning(), Some("profile"));
    }

    #[test]
    fn prediction_warnings_preserve_frame_count_and_pixel_checks() {
        let mut coded = refresh::key();
        for tr in 1..=131 {
            coded.extend(refresh::copy(tr));
        }
        let mut below = Stats::default();
        run::<&[u8]>(&coded, None, &mut below).unwrap();
        assert_eq!(below.input_warning(), None);
        assert_eq!(below.prediction_max, 131);

        // Only the right macroblock reaches 132. The following refresh
        // brings it back to zero but must not erase the earlier violation.
        coded.extend(refresh::left(132));
        coded.extend(refresh::right(133));
        let mut stats = Stats::default();
        run::<&[u8]>(&coded, None, &mut stats).unwrap();
        assert_eq!(stats.input_warning(), Some("prediction"));
        assert_eq!((stats.frames, stats.headers), (134, 0));
        assert_eq!(stats.prediction_macroblocks, 133 * 2);
        assert_eq!(
            (stats.prediction_max, stats.prediction_violations),
            (132, 1)
        );
        assert_eq!(stats.prediction_indeterminate, 0);

        let reference = vec![128; 134 * 32 * 16 * 3 / 2];
        let bad = Reference {
            input: reference.as_slice(),
            peak: 0,
            mean: 0.0,
            failed: None,
        };
        let mut stats = Stats::default();
        let error = run(&coded, Some(bad), &mut stats).unwrap_err();
        assert!(error.contains("frame 132 Y"), "{error}");
        assert_eq!((stats.frames, stats.prediction_violations), (134, 1));
    }

    #[test]
    fn indeterminate_predictions_cannot_pass_as_verified() {
        let mut stats = Stats::default();
        stats.record_predictions(
            PredictionCounts {
                macroblocks: 2,
                maximum: 1,
                violations: 0,
                indeterminate: 1,
                first_violation: None,
            },
            0,
        );
        assert_eq!(stats.prediction_macroblocks, 2);
        assert_eq!(stats.input_warning(), Some("prediction_indeterminate"));
    }

    #[test]
    fn profile_violations_do_not_hide_reconstruction_errors() {
        for code in 0..=15 {
            let mut coded = KEY.to_vec();
            coded[7] = code << 4 | 3;
            let mut stats = Stats::default();
            let result = run::<&[u8]>(&coded, None, &mut stats);
            assert_eq!(result.is_ok(), code != 0);
            assert_eq!(stats.frames, usize::from(code != 0));
            assert_eq!(stats.headers, usize::from(code >= 4));
            assert_eq!(stats.input_warning(), (code >= 4).then_some("profile"));
        }
        let mut reserved = KEY.to_vec();
        reserved[7] = 0x83;
        let bad = Reference {
            input: &[0; 384][..],
            peak: 0,
            mean: 0.0,
            failed: None,
        };
        let mut stats = Stats::default();
        assert!(
            run(&reserved, Some(bad), &mut stats)
                .unwrap_err()
                .contains("peak")
        );
        assert_eq!((stats.frames, stats.headers), (1, 1));
    }

    #[test]
    fn strict_oracle_rejects_spurious_bytes_and_errors_on_one_small_plane() {
        let mut truth = [[129u8; 256].as_slice(), &[130; 64], &[125; 64]].concat();
        let check = |data: &[u8], input: &[u8], peak, mean| {
            run(
                data,
                Some(Reference {
                    input,
                    peak,
                    mean,
                    failed: None,
                }),
                &mut Stats::default(),
            )
        };
        check(KEY, &truth, 0, 0.).unwrap();
        assert!(check(&[], &[], 0, 0.).is_err());
        assert!(check(KEY, &truth[..383], 0, 0.).is_err());
        truth[383] += 1;
        assert!(check(KEY, &truth, 0, 1.).is_err());
        assert!(check(KEY, &truth, 1, 0.01).is_err());
        check(KEY, &truth, 1, 1. / 64.).unwrap();
        truth.push(0);
        assert!(check(KEY, &truth, 1, 1.).is_err());
        assert!(check(&[&[9][..], KEY].concat(), &truth[..384], 1, 1.).is_err());
    }
}
