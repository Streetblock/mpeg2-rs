//! Scalar 4:2:0 prediction for the static check (H.262 §§7.6.3–7.6.7).
//! The syntax decoder supplies the vectors, including skips and dual prime.
use super::super::{DecodeError, Prediction, Surface};

// Coordinates are absolute half samples in a frame or in one field. Take
// all four corners, repeating neighbours on integral axes. Round only once.
fn sample(src: &[u8], width: usize, pitch: usize, x2: i32, y2: i32) -> Result<u8, DecodeError> {
    let bad = DecodeError::InvalidPicture;
    let x = usize::try_from(x2).map_err(|_| bad)?;
    let y = usize::try_from(y2).map_err(|_| bad)?;
    if x.div_ceil(2) >= width {
        return Err(bad);
    }
    let mut sum = 0u16;
    for row in [y / 2, y.div_ceil(2)] {
        for col in [x / 2, x.div_ceil(2)] {
            sum += u16::from(*src.get(row * pitch + col).ok_or(bad)?);
        }
    }
    Ok(((sum + 2) / 4) as u8)
}

pub(in crate::video::decoder) fn predict(
    surface: &mut Surface<'_>,
    column: usize,
    row: usize,
    structure: u8,
    prediction: &Prediction,
) -> Result<(), DecodeError> {
    let mut render = |direction: usize,
                      vector: [i32; 2],
                      average: bool,
                      field: Option<(u8, u8)>|
     -> Result<(), DecodeError> {
        for (i, dst) in surface.planes.iter_mut().enumerate() {
            let size = if i == 0 { 16 } else { 8 };
            let stride = surface.columns * size;
            // A frame splits into interleaved fields. A field macroblock
            // splits into consecutive upper and lower halves of that field.
            let (top, lines, step, out, input) = match field {
                None => (row * size, size, 1, 0, 0),
                Some((index, source)) => {
                    let half = size / 2;
                    let (top, parity) = if structure == 3 {
                        (row * half, index)
                    } else {
                        (row * size + usize::from(index) * half, structure - 1)
                    };
                    (top, half, 2, usize::from(parity), usize::from(source))
                }
            };
            let partner = surface.use_first && step == 2 && input != out;
            let reference = if partner {
                None
            } else if surface.refresh.is_some() {
                // A P/P entry pair can use its complete first field, but
                // an absent external anchor must never become a zero image.
                return Err(DecodeError::MissingReference);
            } else {
                Some(surface.references[direction].ok_or(DecodeError::MissingReference)?[i])
            };
            // Chroma displacement truncates toward zero before interpolation.
            let [dx, dy] = if i == 0 {
                vector
            } else {
                vector.map(|v| v / 2)
            };
            for y in top..top + lines {
                for x in column * size..(column + 1) * size {
                    // A second P-field can read the other parity in this plane.
                    let src = reference.unwrap_or(dst);
                    let p = sample(
                        &src[input * stride..],
                        stride,
                        step * stride,
                        2 * x as i32 + dx,
                        2 * y as i32 + dy,
                    )?;
                    let value = &mut dst[(step * y + out) * stride + x];
                    *value = if average {
                        (u16::from(*value) + u16::from(p)).div_ceil(2) as u8
                    } else {
                        p
                    };
                }
            }
        }
        Ok(())
    };
    match prediction {
        Prediction::Intra => return Err(DecodeError::InvalidPicture),
        Prediction::Frame {
            vectors,
            directions,
        } => {
            let mut average = false;
            for (direction, &active) in directions.iter().enumerate() {
                if active {
                    render(direction, vectors[direction], average, None)?;
                    average = true;
                }
            }
        }
        Prediction::Fields { parts, len } => {
            for part in &parts[..*len] {
                render(
                    usize::from(part.direction),
                    part.vector,
                    part.average,
                    Some((part.index, part.source)),
                )?;
            }
        }
    }
    Ok(())
}

#[test]
fn field_filter_rounds_once_and_never_wraps_at_edges() {
    let pixels = [0, 1, 255, 255, 0, 0];
    let at = |x, y| sample(&pixels, 2, 4, x, y);
    assert_eq!(at(1, 1), Ok(0));
    assert_eq!(at(1, 0), Ok(1));
    assert_eq!(at(2, 1), Ok(1));
    assert_eq!(at(2, 2), Ok(0));
    for (x, y) in [(-1, 0), (0, -1), (3, 0), (0, 3)] {
        assert_eq!(at(x, y), Err(DecodeError::InvalidPicture));
    }
}
