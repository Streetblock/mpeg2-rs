//! Decode a fixed-size MPEG-1/2 elementary stream to visible I420 rows.
//! Usage: decode < video.m2v > video.i420

use mpeg2::video::{DisplayDecoder, Frame, MAX_PICTURE_BYTES, Parser, Step};
use std::io::{self, BufRead, BufWriter, Write};

fn decode(
    mut input: impl BufRead,
    mut output: impl Write,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut size = None;
    let mut write_frame = |frame: Frame<'_>| -> io::Result<()> {
        let dimensions = (frame.y.width(), frame.y.height());
        if *size.get_or_insert(dimensions) != dimensions {
            return Err(io::Error::other("resolution changed in raw I420 output"));
        }
        for plane in [frame.y, frame.cb, frame.cr] {
            for row in plane.rows() {
                output.write_all(row)?;
            }
        }
        Ok(())
    };

    let mut parser = Parser::new();
    let mut decoder = DisplayDecoder::new();
    let mut bytes = Vec::new();
    let mut start = 0;
    let mut eof = false;
    loop {
        match parser.parse(&bytes[start..], eof) {
            Step::NeedMore if eof => break,
            Step::NeedMore => {
                // Compact only when refilling. Retain the entire unconsumed prefix.
                bytes.drain(..start);
                start = 0;
                let chunk = input.fill_buf()?;
                eof = chunk.is_empty();
                let n = chunk.len().min(MAX_PICTURE_BYTES + 4 - bytes.len());
                bytes.extend_from_slice(&chunk[..n]);
                input.consume(n);
            }
            Step::Skip { reason, .. } => return Err(format!("invalid input: {reason:?}").into()),
            Step::Picture(unit) => {
                let coded = &bytes[start..start + unit.size];
                start += unit.size;
                let Some(((), frame)) = decoder.push(coded, ())? else {
                    continue;
                };
                write_frame(frame)?;
                // A switch to immediate output can release two pictures at once.
                if (decoder.pending_sequence().is_some_and(|s| s.low_delay)
                    || decoder
                        .pending_picture()
                        .is_some_and(|p| p.coding_type == 4))
                    && let Some(((), frame)) = decoder.drain()
                {
                    write_frame(frame)?;
                }
            }
        }
    }
    if decoder.pending_field().is_some() {
        return Err("unpaired field at end of input".into());
    }
    if let Some(((), frame)) = decoder.drain() {
        write_frame(frame)?;
    }
    if size.is_none() {
        return Err("no complete frames".into());
    }
    output.flush()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    decode(io::stdin().lock(), BufWriter::new(io::stdout().lock()))
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/pictures/mpeg1.rs"]
mod mpeg1;

#[test]
fn split_start_codes_reordering_and_eof() {
    let mut stream = mpeg1::stream(&mpeg1::IPB);
    stream.truncate(stream.len() - mpeg1::END.len());
    let mut output = Vec::new();
    decode(io::BufReader::with_capacity(1, &stream[..]), &mut output).unwrap();
    let mut expected = Vec::new();
    for &(_, _, [y, cb, cr]) in mpeg1::IPB.expected {
        expected.extend([y; 256]);
        expected.extend([cb; 64]);
        expected.extend([cr; 64]);
    }
    assert_eq!(output, expected);
}

#[test]
fn reject_empty_or_damaged_input() {
    for bytes in [&[][..], &[0, 0, 1, 0xb3, 0]] {
        assert!(decode(bytes, io::sink()).is_err());
    }
}
