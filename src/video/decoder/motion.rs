//! Frame-based forward prediction, H.262 §§7.6.3.7–7.6.4.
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
    for line in 0..N {
        let start = line * stride;
        let target = &mut output[start..start + N];
        let a = &input[start..start + N + hx];
        match (hx, hy) {
            (0, 0) => target.copy_from_slice(a),
            (1, 1) => {
                let b = &input[start + stride..start + stride + N + 1];
                for i in 0..N {
                    let sum = u16::from(a[i])
                        + u16::from(a[i + 1])
                        + u16::from(b[i])
                        + u16::from(b[i + 1]);
                    // Round once, not once per axis.
                    target[i] = ((sum + 2) >> 2) as u8;
                }
            }
            _ => {
                let offset = start + hx + hy * stride;
                let b = &input[offset..offset + N];
                for i in 0..N {
                    target[i] = ((u16::from(a[i]) + u16::from(b[i]) + 1) >> 1) as u8;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_and_fractional_positions_at_every_edge() {
        let input: [u8; 32 * 32] = core::array::from_fn(|i| (i * 73 + i / 32 * 19) as u8);
        let mut output = [0; 32 * 32];
        for row in 0..2 {
            for col in 0..2 {
                for dx in [-33, -32, -31, -2, -1, 0, 1, 2, 31, 32, 33] {
                    for dy in [-33, -32, -31, -2, -1, 0, 1, 2, 31, 32, 33] {
                        let result = predict::<16>(&mut output, &input, 2, col, row, [dx, dy]);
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
