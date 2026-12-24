//! H.262 §§7.3–7.5 and Annex A. All blocks and matrices use row-major order.

// Inverse permutations of Figures 7-2 and 7-3, indexed by stream position.
// Matrix downloads always use ZIGZAG, even for an alternate-scan picture.
#[rustfmt::skip]
pub(super) const ZIGZAG: [usize; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10,
    17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

#[rustfmt::skip]
pub(super) const ALTERNATE: [usize; 64] = [
     0,  8, 16, 24,  1,  9,  2, 10,
    17, 25, 32, 40, 48, 56, 57, 49,
    41, 33, 26, 18,  3, 11,  4, 12,
    19, 27, 34, 42, 50, 58, 35, 43,
    51, 59, 20, 28,  5, 13,  6, 14,
    21, 29, 36, 44, 52, 60, 37, 45,
    53, 61, 22, 30,  7, 15, 23, 31,
    38, 46, 54, 62, 39, 47, 55, 63,
];

// H.262 §6.3.11. For 4:2:0, the intra matrix is shared by all three planes.
#[rustfmt::skip]
pub(super) const DEFAULT_INTRA: [u8; 64] = [
     8, 16, 19, 22, 26, 27, 29, 34,
    16, 16, 22, 24, 27, 29, 34, 37,
    19, 22, 26, 27, 29, 34, 34, 38,
    22, 22, 26, 27, 29, 34, 37, 40,
    22, 26, 27, 29, 32, 35, 40, 48,
    26, 27, 29, 32, 35, 40, 48, 58,
    26, 27, 29, 34, 38, 46, 56, 69,
    27, 29, 35, 38, 46, 56, 69, 83,
];

/// H.262 Table 7-6. The caller has validated the five-bit code as nonzero.
pub(super) fn quantiser_scale(code: u8, nonlinear: bool) -> i32 {
    const NONLINEAR: [i32; 32] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 18, 20, 22, 24, 28, 32, 36, 40, 44, 48, 52, 56,
        64, 72, 80, 88, 96, 104, 112,
    ];
    if nonlinear {
        NONLINEAR[usize::from(code)]
    } else {
        2 * i32::from(code)
    }
}

/// Convert the predicted DC value and signed levels to intra samples.
/// The input block is scratch space for the reconstructed coefficients.
pub(super) fn reconstruct<const MPEG1: bool>(
    block: &mut [i32; 64],
    matrix: &[u8; 64],
    scale: i32,
    dc_precision: u8,
) -> [u8; 64] {
    let dc = block[0]
        .saturating_mul(8 >> dc_precision)
        .clamp(-2048, 2047);
    block[0] = dc;
    if dc & 7 == 0 && block[1..].iter().all(|&level| level == 0) {
        // Mismatch adds less than a quarter sample at every position.
        // An integer DC output therefore rounds to a flat block.
        block[63] = i32::from(!MPEG1);
        return [(dc / 8).clamp(0, 255) as u8; 64];
    }

    if MPEG1 {
        mpeg1_inverse(&mut block[1..], &matrix[1..], scale, true);
        return idct(block);
    }

    // H.262 §7.4.2.3 with k = 0. Signed division truncates towards zero.
    // 12-bit levels, 8-bit weights and scale <= 112 fit in i32.
    let mut parity = dc;
    for (level, &weight) in block[1..].iter_mut().zip(&matrix[1..]) {
        *level = (*level * i32::from(weight) * scale / 16).clamp(-2048, 2047);
        parity ^= *level;
    }
    // Mismatch control follows saturation and makes the sum odd (§7.4.4).
    block[63] ^= 1 ^ (parity & 1);
    idct(block)
}

// H.262 §§7.4.2.3–7.4.4. Non-intra blocks code all 64 coefficients
// alike, including position zero. The offset has the sign of the level.
// (2 * 2047 + 1) * 255 * 112 fits in i32. Division truncates toward zero.
pub(super) fn residual<const MPEG1: bool>(
    block: &mut [i32; 64],
    matrix: &[u8; 64],
    scale: i32,
) -> [i16; 64] {
    if MPEG1 {
        mpeg1_inverse(block, matrix, scale, false);
        return idct_samples(block, |v| v.clamp(-256, 255) as i16);
    }
    let mut parity = 0;
    for (level, &weight) in block.iter_mut().zip(matrix) {
        let odd = 2 * *level + level.signum();
        *level = (odd * i32::from(weight) * scale / 32).clamp(-2048, 2047);
        parity ^= *level;
    }
    block[63] ^= 1 ^ (parity & 1);
    // Keep signed differences until the prediction has been added.
    idct_samples(block, |v| v.clamp(-256, 255) as i16)
}

// ISO/IEC 11172-2 §2.4.4 and H.262 D.9.1. The shared linear scale
// is already twice quantiser_scale_code. Oddify each nonzero coefficient
// towards zero before saturation, without the MPEG-2 block parity toggle.
fn mpeg1_inverse(block: &mut [i32], matrix: &[u8], scale: i32, intra: bool) {
    for (level, &weight) in block.iter_mut().zip(matrix) {
        let v = 2 * *level + if intra { 0 } else { level.signum() };
        let value = v * i32::from(weight) * scale / 32;
        let odd = if value & 1 == 0 {
            value - value.signum()
        } else {
            value
        };
        *level = odd.clamp(-2048, 2047);
    }
}

// One axis of Annex A's separable IDCT. Constants are
// round(2^23 * cos(k * pi / 16) / 2), k = 1..7. The DC multiplier
// equals C4. Reflection about the centre changes only the odd terms.
#[inline]
fn axis([a, b, c, d, e, f, g, h]: [i64; 8]) -> [i64; 8] {
    const C1: i64 = 4_113_712;
    const C2: i64 = 3_875_032;
    const C3: i64 = 3_487_436;
    const C4: i64 = 2_965_821;
    const C5: i64 = 2_330_230;
    const C6: i64 = 1_605_091;
    const C7: i64 = 818_268;

    let sum = (a + e) * C4;
    let diff = (a - e) * C4;
    let u = c * C2 + g * C6;
    let v = c * C6 - g * C2;
    let p = b * C1 + d * C3 + f * C5 + h * C7;
    let q = b * C3 - d * C7 - f * C1 - h * C5;
    let r = b * C5 - d * C1 + f * C7 + h * C3;
    let s = b * C7 - d * C5 + f * C3 - h * C1;

    [
        sum + u + p,
        diff + v + q,
        diff - v + r,
        sum - u + s,
        sum - u - s,
        diff - v - r,
        diff + v - q,
        sum + u - p,
    ]
}

fn idct(block: &[i32; 64]) -> [u8; 64] {
    idct_samples(block, |v| v.clamp(0, 255) as u8)
}

fn idct_samples<T: Copy + Default>(block: &[i32; 64], convert: impl Fn(i64) -> T) -> [T; 64] {
    // Each axis sums eight products with multipliers below 2^22.
    // Magnitudes after both axes stay below 2048 * (8 * 2^22)^2 = 2^61.
    let mut rows = [[0_i64; 8]; 8];
    for (out, row) in rows.iter_mut().zip(block.as_chunks::<8>().0) {
        *out = axis(row.map(i64::from));
    }
    let mut samples = [T::default(); 64];
    for x in 0..8 {
        let column = axis(core::array::from_fn(|y| rows[y][x]));
        for (y, value) in column.into_iter().enumerate() {
            // Round once after both passes.
            samples[y * 8 + x] = convert((value + (1 << 45)) >> 46);
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use core::f64::consts::{FRAC_1_SQRT_2, PI};

    #[test]
    fn scan_orders_and_scale_breakpoints() {
        for mut order in [ZIGZAG, ALTERNATE] {
            order.sort_unstable();
            assert_eq!(order, core::array::from_fn(|i| i));
        }
        assert_eq!(&ZIGZAG[..6], &[0, 1, 8, 16, 9, 2]);
        assert_eq!(&ALTERNATE[..6], &[0, 8, 16, 24, 1, 9]);
        for (code, nonlinear) in [
            (1, 1),
            (8, 8),
            (9, 10),
            (16, 24),
            (17, 28),
            (24, 56),
            (25, 64),
            (31, 112),
        ] {
            assert_eq!(quantiser_scale(code, false), 2 * i32::from(code));
            assert_eq!(quantiser_scale(code, true), nonlinear);
        }
    }

    #[test]
    fn dc_precision_and_flat_blocks() {
        for precision in 0..=3 {
            for value in 0..=255 {
                let mut block = [0; 64];
                block[0] = value << precision;
                let samples = reconstruct::<false>(&mut block, &DEFAULT_INTRA, 112, precision);
                assert_eq!(samples, [value as u8; 64]);
                assert_eq!((block[0], block[63]), (value * 8, 1));
            }
        }
    }

    #[test]
    fn signed_division_saturation_then_mismatch() {
        let mut block = [0; 64];
        block[..4].copy_from_slice(&[128, 1, -1, 3]);
        block[63] = -3;
        reconstruct::<false>(&mut block, &[31; 64], 1, 0);
        assert_eq!(&block[..4], &[1024, 1, -1, 5]);
        assert_eq!(block[63], -6); // -5 before even-sum correction.
        block.fill(0);
        block[1] = 2047;
        block[2] = -2047;
        reconstruct::<false>(&mut block, &[255; 64], 112, 0);
        assert_eq!((block[1], block[2], block[63]), (2047, -2048, 0));
    }

    #[test]
    fn a_single_horizontal_frequency_changes_only_columns() {
        let mut block = [0; 64];
        block[0] = 1024;
        block[1] = 64;
        for &row in idct(&block).as_chunks::<8>().0 {
            assert_eq!(row, [139, 137, 134, 130, 126, 122, 119, 117]);
        }
    }

    #[test]
    fn mpeg1_oddifies_per_coefficient_before_clipping() {
        let mut block = [0; 64];
        block[..6].copy_from_slice(&[128, 1, -1, 0, 255, -255]);
        reconstruct::<true>(&mut block, &[16; 64], 16, 0);
        assert_eq!(&block[..6], &[1024, 15, -15, 0, 2047, -2048]);
        assert_eq!(block[63], 0);
        block = [0; 64];
        block[..3].copy_from_slice(&[1, -1, 2]);
        residual::<true>(&mut block, &[16; 64], 16);
        assert_eq!(&block[..3], &[23, -23, 39]);
        assert_eq!(block[63], 0);
    }

    #[test]
    fn inter_dequantisation_preserves_sign_and_zero_before_mismatch() {
        let mut block = [0; 64];
        block[..5].copy_from_slice(&[-2, 0, 1, -1, 2]);
        residual::<false>(&mut block, &[31; 64], 1);
        assert_eq!(&block[..5], &[-4, 0, 2, -2, 4]);
        assert_eq!(block[63], 1);
        for sign in [-1, 1] {
            let mut block = [0; 64];
            block[0] = sign * 2;
            assert_eq!(
                residual::<false>(&mut block, &[16; 64], 16),
                [sign as i16 * 5; 64]
            );
            block[0] = sign * 2047;
            residual::<false>(&mut block, &[255; 64], 112);
            assert_eq!(block[0], if sign < 0 { -2048 } else { 2047 });
        }
    }

    fn basis(x: usize, k: usize) -> f64 {
        if k == 0 {
            FRAC_1_SQRT_2 / 2.0
        } else {
            (PI * ((2 * x + 1) * k) as f64 / 16.0).cos() / 2.0
        }
    }

    // Measure the signed transform before adding a prediction or clipping
    // an intra sample to u8. Negative errors would otherwise disappear.
    fn signed_idct(block: &[i32; 64]) -> [i16; 64] {
        idct_samples(block, |v| v.clamp(-256, 255) as i16)
    }

    #[test]
    fn annex_a_dc_and_mismatch_family() {
        // All 4096 H.262 Annex A.1 item 4 blocks, including negative DC.
        let last = core::array::from_fn::<_, 8, _>(|x| basis(x, 7));
        for dc in -2048..=2047 {
            let mut block = [0; 64];
            block[0] = dc;
            block[63] = (dc & 1) ^ 1;
            let intra = idct(&block);
            for (i, sample) in signed_idct(&block).into_iter().enumerate() {
                let exact = f64::from(dc) / 8.0 + f64::from(block[63]) * last[i / 8] * last[i % 8];
                let expected = exact.round().clamp(-256.0, 255.0) as i16;
                assert!(sample.abs_diff(expected) <= 1, "dc={dc}, sample={i}");
                assert_eq!(intra[i], sample.clamp(0, 255) as u8);
            }
        }
    }

    // Independent separable matrix product. Each pass transposes its
    // output so the next pass reads the other axis in contiguous rows.
    fn reference_pass(input: &[f64; 64], matrix: &[[f64; 8]; 8]) -> [f64; 64] {
        let mut out = [0.0; 64];
        for (y, row) in input.as_chunks::<8>().0.iter().enumerate() {
            for (x, weights) in matrix.iter().enumerate() {
                let mut sum = 0.0;
                for i in 0..8 {
                    sum += row[i] * weights[i];
                }
                out[x * 8 + y] = sum;
            }
        }
        out
    }

    #[test]
    fn signed_idct_statistics_and_saturation() {
        // Supplementary accuracy regression using ITU-T H.263 (03/1996)
        // Annex A.1–A.9. H.262 Annex A.1 item 2 references IEEE 1180-1990,
        // whose conformance procedure must be verified separately.
        const COUNT: i32 = 10_000;
        let inverse = core::array::from_fn(|x| core::array::from_fn(|k| basis(x, k)));
        let forward = core::array::from_fn(|k| core::array::from_fn(|x| inverse[x][k]));
        assert_eq!(signed_idct(&[0; 64]), [0; 64]);
        for sign in [1, -1] {
            let mut state = 1u32;
            for (low, high) in [(-256, 255), (-5, 5), (-300, 300)] {
                let mut bias = [0i32; 64];
                let mut energy = [0i32; 64];
                for _ in 0..COUNT {
                    let pixels = core::array::from_fn(|_| {
                        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                        let u = f64::from(state & 0x7fff_fffe) / f64::from(i32::MAX);
                        let value = low + (u * f64::from(high - low + 1)) as i32;
                        f64::from(sign * value)
                    });
                    let coeffs = reference_pass(&reference_pass(&pixels, &forward), &forward)
                        .map(|v| v.round().clamp(-2048.0, 2047.0) as i32);
                    let rows = reference_pass(&coeffs.map(f64::from), &inverse);
                    let expected = reference_pass(&rows, &inverse);
                    let actual = signed_idct(&coeffs);
                    for i in 0..64 {
                        let exact = expected[i].round() as i32;
                        // All blocks in these sets meet the precondition
                        // for H.262 Annex A.1 item 3 (before saturation).
                        assert!((-384..=383).contains(&exact));
                        let value = i32::from(actual[i]);
                        if !(-257..=256).contains(&exact) {
                            assert_eq!(value, exact.clamp(-256, 255));
                        }
                        let error = value - exact.clamp(-256, 255);
                        assert!(
                            error.abs() <= 1,
                            "sample={i}, expected={exact}, got={value}"
                        );
                        bias[i] += error;
                        energy[i] += error * error;
                    }
                }
                // Compare exact sums for each position and each data set.
                // A.7 limits absolute mean errors to 0.015 and 0.0015,
                // and mean square errors to 0.06 and 0.02 respectively.
                for i in 0..64 {
                    assert!(bias[i].abs() * 1000 <= 15 * COUNT);
                    assert!(energy[i] * 100 <= 6 * COUNT);
                }
                let total_bias = bias.iter().sum::<i32>();
                let total_energy = energy.iter().sum::<i32>();
                let samples = f64::from(64 * COUNT);
                std::eprintln!(
                    "IDCT [{low},{high}] sign={sign} mean={:.8} mse={:.8} max_abs_mean={:.6} max_mse={:.6}",
                    f64::from(total_bias) / samples,
                    f64::from(total_energy) / samples,
                    f64::from(bias.map(i32::abs).into_iter().max().unwrap()) / f64::from(COUNT),
                    f64::from(*energy.iter().max().unwrap()) / f64::from(COUNT),
                );
                assert!(total_bias.abs() * 10_000 <= 15 * 64 * COUNT);
                assert!(total_energy * 100 <= 2 * 64 * COUNT);
            }
        }
    }

    #[test]
    fn fixed_point_matches_direct_two_dimensional_cosine_sum() {
        let table: [[f64; 8]; 8] = core::array::from_fn(|x| core::array::from_fn(|k| basis(x, k)));
        let mut seed = 0x6138_1827_u32;
        for range in [8, 128, 2048] {
            for _ in 0..32 {
                let mut block = core::array::from_fn(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed % (2 * range)) as i32 - range as i32
                });
                block[0] = 1024;
                let intra = idct(&block);
                for (i, sample) in signed_idct(&block).into_iter().enumerate() {
                    let mut sum = 0.0;
                    for (j, &coef) in block.iter().enumerate() {
                        sum += f64::from(coef) * table[i / 8][j / 8] * table[i % 8][j % 8];
                    }
                    assert!(sample.abs_diff(sum.round().clamp(-256.0, 255.0) as i16) <= 1);
                    assert_eq!(intra[i], sample.clamp(0, 255) as u8);
                }
            }
        }
    }
}
