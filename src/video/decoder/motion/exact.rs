//! Compare the inner frame and field filters with a pixel-wise reference.
use super::{DecodeError, render, stationary_pair};

#[test]
fn stationary_pair_rounds_once_and_only_writes_the_selected_block() {
    fn check_pair<const N: usize>() {
        let a: [u8; 32 * 32] = core::array::from_fn(|i| (i * 73 + 3) as u8);
        let b: [u8; 32 * 32] = core::array::from_fn(|i| (i * 17 + i / 7) as u8);
        let mut dst = [99; 32 * 32];
        let columns = 32 / N;
        let last = columns - 1;
        stationary_pair::<N>(&mut dst, &a, &b, columns, last, last).unwrap();
        for (i, &pixel) in dst.iter().enumerate() {
            let expected = if i / 32 >= 32 - N && i % 32 >= 32 - N {
                (u16::from(a[i]) + u16::from(b[i])).div_ceil(2) as u8
            } else {
                99
            };
            assert_eq!(pixel, expected);
        }
        for (a, b) in [(&a[..1023], &b[..]), (&a[..], &b[..1023])] {
            assert_eq!(
                stationary_pair::<N>(&mut dst, a, b, columns, last, last),
                Err(DecodeError::InvalidPicture)
            );
        }
    }
    check_pair::<8>();
    check_pair::<16>();
}

fn check<const N: usize, const AVERAGE: bool, const HALF: bool>() {
    let rows = if HALF { N / 2 } else { N };
    let input: [u8; 18 * 64] = core::array::from_fn(|i| match i % 11 {
        0 => 0,
        1 | 2 => 255,
        _ => (i * 43 + i * i / 13) as u8,
    });
    let initial: [u8; 18 * 64] = core::array::from_fn(|i| (i * 83 + i / 7) as u8);
    for (hx, hy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        // Include packed scratch output, padded planes and the smallest
        // valid source row. Neither buffer has slack after the last pixel.
        for (stride, pitch) in [(N + hx, N), (2 * N, 2 * N), (4 * N, N), (4 * N, 4 * N)] {
            let src = &input[3..][..(rows - 1 + hy) * stride + N + hx];
            let mut actual = initial;
            let dst = &mut actual[1..][..(rows - 1) * pitch + N];
            render::<N, AVERAGE, HALF>(dst, src, stride, pitch, hx, hy);

            let mut expected = initial;
            for y in 0..rows {
                for x in 0..N {
                    // Coincident corners give the integer and one-axis cases.
                    let at = |dx, dy| u16::from(src[(y + dy) * stride + x + dx]);
                    let sum = at(0, 0) + at(hx, 0) + at(0, hy) + at(hx, hy);
                    let prediction = (sum + 2) / 4;
                    let i = 1 + y * pitch + x;
                    expected[i] = if AVERAGE {
                        (u16::from(initial[i]) + prediction).div_ceil(2) as u8
                    } else {
                        prediction as u8
                    };
                }
            }
            // Compare the guard bytes and the gaps between rows as well.
            assert_eq!(
                actual, expected,
                "N={N}, half={HALF}, average={AVERAGE}, hx={hx}, hy={hy}, stride={stride}, pitch={pitch}"
            );
        }
    }
}

#[test]
fn all_render_paths_match_rounded_half_sample_predictions() {
    fn width<const N: usize>() {
        check::<N, false, false>();
        check::<N, false, true>();
        check::<N, true, false>();
        check::<N, true, true>();
    }
    width::<8>();
    width::<16>();
}
