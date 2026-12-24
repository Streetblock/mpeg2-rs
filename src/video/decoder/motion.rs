//! Frame-based prediction, H.262 §§7.6.3.7–7.6.4 and 7.6.7.1.
use super::DecodeError;

// The output and reference share the same macroblock grid. The reference
// includes coded samples outside the display aperture, but never samples
// outside the padded frame (§7.6.3.8). Check the entire filter footprint
// once per component, including the extra row/column for half samples.
pub(super) fn predict<const N: usize>(
    dst: &mut [u8],
    src: &[u8],
    columns: usize,
    column: usize,
    row: usize,
    [dx, dy]: [i32; 2],
    average: bool,
) -> Result<(), DecodeError> {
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
    let from = sy as usize * stride + sx as usize;
    let end = from + (N - 1 + hy) * stride + N + hx;
    let input = src.get(from..end).ok_or(DecodeError::InvalidPicture)?;
    let output = &mut dst[y * stride + x..];
    // Select the operation per macroblock. Only a second prediction
    // needs to read the destination samples (§7.6.7.1).
    if average {
        render::<N, true>(output, input, stride, hx, hy);
    } else {
        render::<N, false>(output, input, stride, hx, hy);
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

fn render<const N: usize, const AVERAGE: bool>(
    output: &mut [u8],
    input: &[u8],
    stride: usize,
    hx: usize,
    hy: usize,
) {
    for line in 0..N {
        let start = line * stride;
        let target = &mut output[start..start + N];
        let a = &input[start..start + N + hx];
        match (hx, hy) {
            (0, 0) if !AVERAGE => target.copy_from_slice(a),
            (0, 0) => {
                for i in 0..N {
                    target[i] = mean(target[i], a[i]);
                }
            }
            (1, 1) => {
                let b = &input[start + stride..start + stride + N + 1];
                for i in 0..N {
                    let sum = u16::from(a[i])
                        + u16::from(a[i + 1])
                        + u16::from(b[i])
                        + u16::from(b[i + 1]);
                    // Round the four-sample interpolation before combining
                    // the two independently reconstructed predictions.
                    write::<AVERAGE>(&mut target[i], ((sum + 2) >> 2) as u8);
                }
            }
            _ => {
                let offset = start + hx + hy * stride;
                let b = &input[offset..offset + N];
                for i in 0..N {
                    write::<AVERAGE>(&mut target[i], mean(a[i], b[i]));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
