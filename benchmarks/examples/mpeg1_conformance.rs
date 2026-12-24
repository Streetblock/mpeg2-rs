//! Offline probes of the two MPEG-1 decoder obligations in H.262 §8.1.
//! Run with `cargo run --locked --release --manifest-path benchmarks/Cargo.toml
//! --example mpeg1_conformance`. Nonzero exit means at least one probe failed.
//! These hand-authored streams exercise a subset of ISO/IEC 11172-2. They
//! are independent of the project's bit writer and are not official vectors.
#![forbid(unsafe_code)]

use mpeg2::video::{DisplayDecoder, Parser, Step};
use std::process::ExitCode;

struct Probe {
    name: &'static str,
    constrained: bool,
    // Picture header and one slice, in coded order.
    pictures: &'static [&'static [u8]],
    // Coded input index, picture type and constant Y, Cb, Cr in display order.
    expected: &'static [(usize, u8, [u8; 3])],
}

const IPB: Probe = Probe {
    name: "MPEG-1 constrained I/P/B",
    constrained: true,
    pictures: &[
        // I0: first Y DC differential +1, Cb +2, Cr -3.
        &[
            0, 0, 1, 0, 0, 8, 0xe1, 0, 0, 0, 1, 1, 0x43, 0x34, 0xa5, 0x2a, 0xa2,
        ],
        // P2: one intra macroblock with zero differentials.
        &[
            0, 0, 1, 0, 0, 0x90, 0xe1, 0, 0x80, 0, 0, 1, 1, 0x42, 0x39, 0x4a, 0x52, 0x22,
        ],
        // B1: bidirectional prediction, zero motion, round each mean up.
        &[0, 0, 1, 0, 0, 0x58, 0xe1, 0, 0x88, 0, 0, 1, 1, 0x43, 0x78],
        // P3: copy P2 with zero motion. B1 never becomes a reference.
        &[0, 0, 1, 0, 0, 0xd0, 0xe1, 0, 0x80, 0, 0, 1, 1, 0x42, 0x70],
    ],
    expected: &[
        (0, 1, [129, 130, 125]),
        (2, 3, [129, 129, 127]),
        (1, 2, [128; 3]),
        (3, 2, [128; 3]),
    ],
};

const D_ONLY: Probe = Probe {
    name: "MPEG-1 D-only",
    constrained: false,
    // H.262 Annex D.9.6. Type 4 has six DC codes, no end-of-block codes
    // and a one-bit end_of_macroblock marker. The second picture resets DC.
    pictures: &[
        &[
            0, 0, 1, 0, 0, 0x20, 0xe1, 0, 0, 0, 1, 1, 0x43, 0x32, 0x4a, 0x88,
        ],
        &[
            0, 0, 1, 0, 0, 0x60, 0xe1, 0, 0, 0, 1, 1, 0x43, 0x92, 0x40, 0x80,
        ],
    ],
    expected: &[(0, 4, [129, 130, 125]), (1, 4, [128; 3])],
};

const HEADER: usize = 20;
const SPACING: usize = 24;
const END: &[u8] = &[0, 0, 1, 0xb7];

fn stream(probe: &Probe) -> Vec<u8> {
    // ISO/IEC 11172-2 §2.4.3. Square 16×16, 25 Hz, 4800 bit/s,
    // VBV size 1, no quantisation matrices. One closed GOP from time 0.
    let mut bytes = vec![
        0,
        0,
        1,
        0xb3,
        1,
        0,
        0x10,
        0x13,
        0,
        3,
        0x20,
        0x08 | (u8::from(probe.constrained) << 2),
        0,
        0,
        1,
        0xb8,
        0,
        8,
        0,
        0x40,
    ];
    // Zero stuffing gives each picture the same 24-byte interval. The
    // 7200-tick vbv_delay in each picture header spans two frame periods.
    for &picture in probe.pictures {
        let end = bytes.len() + SPACING;
        bytes.extend_from_slice(picture);
        bytes.resize(end, 0);
    }
    bytes.extend_from_slice(END);
    bytes
}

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
