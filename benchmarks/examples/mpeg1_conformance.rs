//! Offline probes of the two MPEG-1 decoder obligations in H.262 §8.1.
//! Run with `cargo run --locked --release --manifest-path benchmarks/Cargo.toml
//! --example mpeg1_conformance`. Nonzero exit means at least one probe failed.
//! These hand-authored streams exercise a subset of ISO/IEC 11172-2. They
//! are independent of the project's bit writer and are not official vectors.
#![forbid(unsafe_code)]

use mpeg2::video::{DisplayDecoder, Parser, Step};
use std::process::ExitCode;

#[path = "../../tests/pictures/mpeg1.rs"]
mod mpeg1;
use mpeg1::{D_ONLY, END, HEADER, IPB, Probe, SPACING, stream};

// The control decodes the whole stream independently, including framing.
// Compare both implementations to the hand-calculated pixels, never to each other.
fn control(probe: &Probe, data: &[u8]) -> Result<(), String> {
    let mut reference = oxideav_mpeg12video::SequenceDecoder::new().with_threads(1);
    reference.push(data);
    reference.finish();
    let mut count = 0;
    while let Some(picture) = reference.next_frame().map_err(|e| format!("{e:?}"))? {
        let &(_, _, levels) = probe
            .expected
            .get(count)
            .ok_or("unexpected additional picture")?;
        let f = picture.frame;
        if (f.width, f.height) != (16, 16)
            || f.chroma_format != oxideav_mpeg12video::ChromaFormat::Yuv420
        {
            return Err(format!("wrong geometry at frame {count}"));
        }
        for ((p, n), level) in [
            (f.y.samples(), 256),
            (f.cb.samples(), 64),
            (f.cr.samples(), 64),
        ]
        .into_iter()
        .zip(levels)
        {
            if p.len() != n || p.iter().any(|&v| v != level) {
                return Err(format!("wrong control samples at frame {count}"));
            }
        }
        count += 1;
    }
    if count != probe.expected.len() || reference.skipped() != 0 || reference.concealed() != 0 {
        return Err(format!("incomplete control decode ({count} output frames)"));
    }
    Ok(())
}

fn check(probe: &Probe, mut data: &[u8]) -> Result<(), String> {
    let mut parser = Parser::new();
    let mut decoder = DisplayDecoder::new();
    let mut displayed = 0;
    let mut verify = |(tag, f): (usize, mpeg2::video::Frame<'_>)| -> Result<(), String> {
        let &(coded, kind, levels) = probe
            .expected
            .get(displayed)
            .ok_or("unexpected additional picture")?;
        if tag != coded
            || f.picture.coding_type != kind
            || usize::from(f.picture.temporal_reference) != displayed
        {
            return Err(format!("wrong type or order at display frame {displayed}"));
        }
        for ((p, n), level) in [(f.y, 16), (f.cb, 8), (f.cr, 8)].into_iter().zip(levels) {
            if (p.width(), p.height()) != (n, n)
                || p.rows().count() != n
                || p.rows().flatten().any(|&v| v != level)
            {
                return Err(format!(
                    "wrong geometry or samples at display frame {displayed}"
                ));
            }
        }
        displayed += 1;
        Ok(())
    };
    for index in 0..probe.pictures.len() {
        let step = parser.parse(data, true);
        let Step::Picture(unit) = step else {
            return Err(format!("parser rejected coded picture {index} ({step:?})"));
        };
        let size = SPACING
            + if index == 0 { HEADER } else { 0 }
            + if index + 1 == probe.pictures.len() {
                END.len()
            } else {
                0
            };
        if unit.size != size || unit.size > data.len() {
            return Err(format!(
                "picture {index} has {} bytes, expected {size}",
                unit.size
            ));
        }
        let (input, tail) = data.split_at(unit.size);
        data = tail;
        if let Some(frame) = decoder
            .push(input, index)
            .map_err(|e| format!("coded picture {index}: {e}"))?
        {
            verify(frame)?;
        }
    }
    if let Some(frame) = decoder.drain() {
        verify(frame)?;
    }
    if displayed != probe.expected.len() || !data.is_empty() || decoder.drain().is_some() {
        return Err(format!("incomplete or excess output ({displayed} frames)"));
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut success = true;
    for probe in [&IPB, &D_ONLY] {
        let data = stream(probe);
        if let Err(error) = control(probe, &data) {
            eprintln!("{} CONTROL FAILED — {error}", probe.name);
            success = false;
            continue;
        }
        match check(probe, &data) {
            Ok(()) => println!("{} PASS ({} frames)", probe.name, probe.expected.len()),
            Err(error) => {
                eprintln!(
                    "{} FAIL — {error}. OxideAV verified {} frames.",
                    probe.name,
                    probe.expected.len()
                );
                success = false;
            }
        }
    }
    if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
