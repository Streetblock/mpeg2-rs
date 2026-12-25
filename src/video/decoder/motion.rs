//! Frame and field prediction, H.262 §§7.6.3.7–7.6.4 and 7.6.7.1.
use super::{DecodeError, vectors::Part};

// Sample offsets shared by pixel reconstruction and the intra-refresh
// dependency map. A field uses a pitch of two frame rows.
pub(super) struct Footprint {
    pub from: usize,
    pub to: usize,
    pub pitch: usize,
    pub hx: usize,
    pub hy: usize,
}

impl Footprint {
    #[inline]
    fn end(&self, width: usize, lines: usize) -> usize {
        self.from + (lines - 1 + self.hy) * self.pitch + width + self.hx
    }
}

// The output and reference share the same macroblock grid. The reference
// includes coded samples outside the display aperture, but never samples
// outside the padded frame (§7.6.3.8). Check the entire filter footprint
// once per component, including the extra row/column for half samples.
#[inline]
pub(super) fn frame_footprint<const N: usize>(
    columns: usize,
    column: usize,
    row: usize,
    [dx, dy]: [i32; 2],
) -> Result<Footprint, DecodeError> {
    let stride = columns * N;
    let x = column * N;
    let y = row * N;
    // Arithmetic shift rounds negative odd displacements down. The low
    // bit selects the adjacent sample to the right/below that coordinate.
    let sx = x as i32 + (dx >> 1);
    let sy = y as i32 + (dy >> 1);
    let hx = (dx & 1) as usize;
    let hy = (dy & 1) as usize;
    if sx < 0 || sy < 0 || sx as usize + N + hx > stride {
        return Err(DecodeError::InvalidPicture);
    }
    Ok(Footprint {
        from: sy as usize * stride + sx as usize,
        to: y * stride + x,
        pitch: stride,
        hx,
        hy,
    })
}

pub(super) fn predict<const N: usize>(
    dst: &mut [u8],
    src: &[u8],
    columns: usize,
    column: usize,
    row: usize,
    vector: [i32; 2],
    average: bool,
) -> Result<(), DecodeError> {
    let area = frame_footprint::<N>(columns, column, row, vector)?;
    let Footprint {
        from,
        to,
        pitch: stride,
        hx,
        hy,
    } = area;
    let input = src
        .get(from..area.end(N, N))
        .ok_or(DecodeError::InvalidPicture)?;
    let output = &mut dst[to..];
    // Select the operation per macroblock. Only a second prediction
    // needs to read the destination samples (§7.6.7.1).
    if average {
        render::<N, true, false>(output, input, stride, stride, hx, hy);
    } else {
        render::<N, false, false>(output, input, stride, stride, hx, hy);
    }
    Ok(())
}

// A frame macroblock covers two interleaved fields. A field macroblock
// covers two consecutive halves of one field (Tables 7-13 and 7-14).
pub(super) struct FieldBlock {
    pub(super) columns: usize,
    pub(super) column: usize,
    pub(super) row: usize,
    pub(super) structure: u8,
}

impl FieldBlock {
    #[inline]
    pub(super) fn footprint<const N: usize>(&self, part: &Part) -> Result<Footprint, DecodeError> {
        let stride = self.columns * N;
        let pitch = 2 * stride;
        let x = self.column * N;
        let lines = N / 2;
        let (y, parity) = if self.structure == 3 {
            (self.row * lines, usize::from(part.index))
        } else {
            (
                self.row * N + usize::from(part.index) * lines,
                usize::from(self.structure - 1),
            )
        };
        // Apply chroma scaling in field coordinates before resolving half
        // samples. Each vertical interpolation stays in the source field.
        let [dx, dy] = if N == 8 {
            part.vector.map(|v| v / 2)
        } else {
            part.vector
        };
        let sx = x as i32 + (dx >> 1);
        let sy = y as i32 + (dy >> 1);
        let hx = (dx & 1) as usize;
        let hy = (dy & 1) as usize;
        if sx < 0 || sy < 0 || sx as usize + N + hx > stride {
            return Err(DecodeError::InvalidPicture);
        }
        let from = sy as usize * pitch + usize::from(part.source) * stride + sx as usize;
        let to = y * pitch + parity * stride + x;
        Ok(Footprint {
            from,
            to,
            pitch,
            hx,
            hy,
        })
    }

    pub(super) fn predict<const N: usize>(
        &self,
        dst: &mut [u8],
        src: Option<&[u8]>,
        part: &Part,
    ) -> Result<(), DecodeError> {
        let area = self.footprint::<N>(part)?;
        let Footprint {
            from,
            to,
            pitch,
            hx,
            hy,
        } = area;
        let lines = N / 2;
        let end = area.end(N, lines);
        if let Some(src) = src {
            let input = src.get(from..end).ok_or(DecodeError::InvalidPicture)?;
            let output = &mut dst[to..];
            if part.average {
                render::<N, true, true>(output, input, pitch, pitch, hx, hy);
            } else {
                render::<N, false, true>(output, input, pitch, pitch, hx, hy);
            }
        } else {
            // The partner field shares this plane. Finish all reads into
            // one half-block before writing, without aliasing or a frame copy.
            let input = dst.get(from..end).ok_or(DecodeError::InvalidPicture)?;
            let mut prediction = [0; 16 * 8];
            render::<N, false, true>(&mut prediction, input, pitch, N, hx, hy);
            for (target, row) in dst[to..]
                .chunks_mut(pitch)
                .zip(prediction.as_chunks::<N>().0)
                .take(lines)
            {
                if part.average {
                    for (t, &v) in target.iter_mut().zip(row) {
                        *t = mean(*t, v);
                    }
                } else {
                    target[..N].copy_from_slice(row);
                }
            }
        }
        Ok(())
    }
}

pub(super) fn stationary_pair<const N: usize>(
    dst: &mut [u8],
    forward: &[u8],
    backward: &[u8],
    columns: usize,
    column: usize,
    row: usize,
) -> Result<(), DecodeError> {
    // All three planes have the same padded macroblock grid. Index
    // N-byte groups so each lookup covers a complete block row.
    let dst = dst.as_chunks_mut::<N>().0;
    let forward = forward.as_chunks::<N>().0;
    let backward = backward.as_chunks::<N>().0;
    let start = row * N * columns + column;
    for y in 0..N {
        let i = start + y * columns;
        let a = forward.get(i).ok_or(DecodeError::InvalidPicture)?;
        let b = backward.get(i).ok_or(DecodeError::InvalidPicture)?;
        let out = &mut dst[i];
        for x in 0..N {
            out[x] = mean(a[x], b[x]);
        }
    }
    Ok(())
}

#[inline]
fn mean(a: u8, b: u8) -> u8 {
    ((u16::from(a) + u16::from(b) + 1) >> 1) as u8
}

#[inline]
fn write<const AVERAGE: bool>(target: &mut u8, prediction: u8) {
    *target = if AVERAGE {
        mean(*target, prediction)
    } else {
        prediction
    };
}

#[inline(always)]
fn render<const N: usize, const AVERAGE: bool, const HALF: bool>(
    output: &mut [u8],
    input: &[u8],
    stride: usize,
    pitch: usize,
    hx: usize,
    hy: usize,
) {
    let lines = if HALF { N / 2 } else { N };
    // The target is a padded plane, a field or a packed scratch block.
    // All three advance by a whole number of N-byte groups per line.
    debug_assert!(pitch.is_multiple_of(N));
    let output = output.as_chunks_mut::<N>().0;
    let pitch = pitch / N;
    match (hx, hy) {
        (0, 0) => {
            debug_assert!(stride.is_multiple_of(N));
            let src = input.as_chunks::<N>().0;
            for y in 0..lines {
                let src = &src[y * (stride / N)];
                let dst = &mut output[y * pitch];
                if AVERAGE {
                    for i in 0..N {
                        dst[i] = mean(dst[i], src[i]);
                    }
                } else {
                    dst.copy_from_slice(src);
                }
            }
        }
        (1, 1) => {
            // Adjacent output lines share a source line. Retain the
            // unrounded horizontal sums so there is only one rounding
            // per four-sample interpolation, before any second prediction.
            let sums = |start: usize| {
                let row = &input[start..start + N + 1];
                core::array::from_fn::<_, N, _>(|x| u16::from(row[x]) + u16::from(row[x + 1]))
            };
            let mut top = sums(0);
            for y in 0..lines {
                let bottom = sums((y + 1) * stride);
                let dst = &mut output[y * pitch];
                for i in 0..N {
                    write::<AVERAGE>(&mut dst[i], ((top[i] + bottom[i] + 2) >> 2) as u8);
                }
                top = bottom;
            }
        }
        _ => {
            let offset = hx + hy * stride;
            for y in 0..lines {
                let start = y * stride;
                let a = &input[start..start + N];
                let b = &input[start + offset..start + offset + N];
                let dst = &mut output[y * pitch];
                for i in 0..N {
                    write::<AVERAGE>(&mut dst[i], mean(a[i], b[i]));
                }
            }
        }
    }
}

#[cfg(test)]
mod exact;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposite_parity_reads_match_an_independent_half_sample_filter() {
        let reference: [u8; 32 * 64] = core::array::from_fn(|i| (i * 43 + i / 32 * 17) as u8);
        for source in [0u8, 1] {
            for index in [0u8, 1] {
                for sign in [-1, 1] {
                    let pos = usize::from(sign < 0);
                    let block = FieldBlock {
                        columns: 2,
                        column: pos,
                        row: pos,
                        structure: 2 - source,
                    };
                    for average in [false, true] {
                        let part = Part {
                            direction: 0,
                            source,
                            index,
                            vector: [sign, sign],
                            average,
                        };
                        let mut expected = reference;
                        for line in 0..8 {
                            for x in 0..16 {
                                let x = pos * 16 + x;
                                let y = pos * 16 + usize::from(index) * 8 + line;
                                let mut sum = 0u16;
                                for dx in [0, sign] {
                                    for dy in [0, sign] {
                                        let sx = (x as i32 + dx) as usize;
                                        let sy = (y as i32 + dy) as usize;
                                        sum += u16::from(
                                            reference[(2 * sy + usize::from(source)) * 32 + sx],
                                        );
                                    }
                                }
                                let at = (2 * y + usize::from(1 - source)) * 32 + x;
                                let sample = (sum + 2) / 4;
                                expected[at] = if average {
                                    (sample + u16::from(reference[at])).div_ceil(2) as u8
                                } else {
                                    sample as u8
                                };
                            }
                        }
                        // Test both cross-frame reading and the bounded
                        // scratch path for a first field in the same plane.
                        for input in [Some(reference.as_slice()), None] {
                            let mut result = reference;
                            block.predict::<16>(&mut result, input, &part).unwrap();
                            assert_eq!(result, expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bidirectional_rounding_follows_each_half_pel_interpolation() {
        let input: [u8; 16 * 16] = core::array::from_fn(|i| (i * 13 + i / 16 * 5) as u8);
        let forward: [u8; 16 * 16] = core::array::from_fn(|i| (i * 7) as u8);
        for dx in 0..=1 {
            for dy in 0..=1 {
                let mut output = forward;
                predict::<8>(&mut output, &input, 2, 0, 0, [dx, dy], true).unwrap();
                for i in 0..output.len() {
                    if i % 16 >= 8 || i / 16 >= 8 {
                        assert_eq!(output[i], forward[i]);
                        continue;
                    }
                    let mut sum = 0u16;
                    for row in 0..=dy {
                        for col in 0..=dx {
                            sum += u16::from(input[i + (row * 16 + col) as usize]);
                        }
                    }
                    let n = ((dy + 1) * (dx + 1)) as u16;
                    let back = (sum + n / 2) / n;
                    let expected = (back + u16::from(forward[i])).div_ceil(2);
                    assert_eq!(u16::from(output[i]), expected);
                }
            }
        }
        let mut output = [255; 16 * 16];
        predict::<16>(&mut output, &[254; 16 * 16], 1, 0, 0, [0; 2], true).unwrap();
        assert_eq!(output, [255; 16 * 16]);
        assert_eq!(
            predict::<16>(&mut output, &[0; 16 * 16], 1, 0, 0, [-1, 0], true),
            Err(DecodeError::InvalidPicture)
        );
        assert_eq!(output, [255; 16 * 16]);
    }

    #[test]
    fn integer_and_fractional_positions_at_every_edge() {
        let input: [u8; 32 * 32] = core::array::from_fn(|i| (i * 73 + i / 32 * 19) as u8);
        let mut output = [0; 32 * 32];
        for row in 0..2 {
            for col in 0..2 {
                for dx in [-33, -32, -31, -2, -1, 0, 1, 2, 31, 32, 33] {
                    for dy in [-33, -32, -31, -2, -1, 0, 1, 2, 31, 32, 33] {
                        let result =
                            predict::<16>(&mut output, &input, 2, col, row, [dx, dy], false);
                        let x = col as i32 * 32 + dx;
                        let y = row as i32 * 32 + dy;
                        if !(0..=32).contains(&x) || !(0..=32).contains(&y) {
                            assert_eq!(result, Err(DecodeError::InvalidPicture));
                            continue;
                        }
                        result.unwrap();
                        for j in 0..16 {
                            for i in 0..16 {
                                let mut sum = 0u16;
                                for b in 0..2 {
                                    for a in 0..2 {
                                        let sy = j + (y as usize + b) / 2;
                                        let sx = i + (x as usize + a) / 2;
                                        sum += u16::from(input[sy * 32 + sx]);
                                    }
                                }
                                assert_eq!(
                                    output[(row * 16 + j) * 32 + col * 16 + i],
                                    ((sum + 2) / 4) as u8
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
