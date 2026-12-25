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

mod sparse;

pub(super) fn intra_block<const MPEG1: bool>(
    mask: u64,
    block: &mut [i32; 64],
    matrix: &[u8; 64],
    scale: i32,
    precision: u8,
) -> [u8; 64] {
    if !MPEG1 && mask.count_ones() <= sparse::LIMIT {
        sparse::samples::<true, _>(mask, block, matrix, scale, precision, |v| {
            v.clamp(0, 255) as u8
        })
    } else {
        reconstruct::<MPEG1>(block, matrix, scale, precision)
    }
}

pub(super) fn inter_block<const MPEG1: bool>(
    mask: u64,
    block: &mut [i32; 64],
    matrix: &[u8; 64],
    scale: i32,
) -> [i16; 64] {
    if !MPEG1 && mask.count_ones() <= sparse::LIMIT {
        // A saturated coefficient contributes at most 2048 / 4 per sample.
        // Allow one more position for mismatch control. Narrowing is exact
        // before we clamp all 64 signed differences in a separate pass.
        const { assert!((sparse::LIMIT + 1) * 512 <= i16::MAX as u32) }
        sparse::samples::<false, _>(mask, block, matrix, scale, 0, |v| v as i16)
            .map(|v| v.clamp(-256, 255))
    } else {
        residual::<MPEG1>(block, matrix, scale)
    }
}

/// Convert the predicted DC value and signed levels to intra samples.
/// The input block is scratch space for the reconstructed coefficients.
fn reconstruct<const MPEG1: bool>(
    block: &mut [i32; 64],
    matrix: &[u8; 64],
    scale: i32,
    dc_precision: u8,
) -> [u8; 64] {
    let dc = block[0]
        .saturating_mul(8 >> dc_precision)
        .clamp(-2048, 2047);
    if MPEG1 {
        block[0] = dc;
        mpeg1_inverse(&mut block[1..], &matrix[1..], scale, true);
        return idct(block);
    }

    // H.262 §7.4.2.3 with k = 0. Signed division truncates towards zero.
    // 12-bit levels, 8-bit weights and scale <= 112 fit in i32.
    // Include DC in parity just once. A zero placeholder lets the compiler
    // vectorize all 64 entries without a shorter final group.
    let mut parity = dc;
    block[0] = 0;
    for (level, &weight) in block.iter_mut().zip(matrix) {
        *level = (*level * i32::from(weight) * scale / 16).clamp(-2048, 2047);
        parity ^= *level;
    }
    block[0] = dc;
    // Mismatch control follows saturation and makes the sum odd (§7.4.4).
    block[63] ^= 1 ^ (parity & 1);
    idct(block)
}

// H.262 §§7.4.2.3–7.4.4. Non-intra blocks code all 64 coefficients
// alike, including position zero. The offset has the sign of the level.
// (2 * 2047 + 1) * 255 * 112 fits in i32. Division truncates toward zero.
fn residual<const MPEG1: bool>(block: &mut [i32; 64], matrix: &[u8; 64], scale: i32) -> [i16; 64] {
    if MPEG1 {
        mpeg1_inverse(block, matrix, scale, false);
        return idct_samples(block, |v| v.clamp(-256, 255) as i16);
    }
    let mut parity = 0;
    if scale & 1 == 0 && *matrix == [16; 64] {
        // For the default matrix and even scales, 16 * scale / 32
        // is exact. Odd scales still require signed truncation below.
        let factor = scale / 2;
        for level in block.iter_mut() {
            let odd = 2 * *level + level.signum();
            *level = (odd * factor).clamp(-2048, 2047);
            parity ^= *level;
        }
    } else {
        for (level, &weight) in block.iter_mut().zip(matrix) {
            let odd = 2 * *level + level.signum();
            *level = (odd * i32::from(weight) * scale / 32).clamp(-2048, 2047);
            parity ^= *level;
        }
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

// Q23 weight for DC and frequency four.
const C4: i64 = 2_965_821;

// One axis of Annex A's separable IDCT. Constants are
// round(2^23 * cos(k * pi / 16) / 2), k = 1..7. The DC multiplier
// equals C4. Reflection about the centre changes only the odd terms.
#[inline]
const fn axis([a, b, c, d, e, f, g, h]: [i64; 8]) -> [i64; 8] {
    const C1: i64 = 4_113_712;
    const C2: i64 = 3_875_032;
    const C3: i64 = 3_487_436;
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
    let input = block.as_chunks::<8>().0;
    let sample = |v: i64| convert((v + (1 << 45)) >> 46);

    // Only the first row and possibly (7, 7) are populated. The first
    // row contributes the same values to every output line. Add the
    // (7, 7) term (often from mismatch control) before rounding once.
    if block[8..63] == [0; 55] {
        let row = axis(input[0].map(i64::from)).map(|v| v * C4);
        if block[63] == 0 {
            let samples = row.map(sample);
            return core::array::from_fn(|i| samples[i % 8]);
        }
        const LAST: [i64; 8] = axis([0, 0, 0, 0, 0, 0, 0, 1]);
        let last_row = LAST.map(|v| v * i64::from(block[63]));
        return core::array::from_fn(|i| {
            let x = i % 8;
            sample(row[x] + last_row[x] * LAST[i / 8])
        });
    }

    let mut rows = [[0_i64; 8]; 8];
    for (out, row) in rows.iter_mut().zip(input) {
        *out = if row[1..] == [0; 7] {
            [i64::from(row[0]) * C4; 8]
        } else {
            axis(row.map(i64::from))
        };
    }
    let mut samples = [T::default(); 64];
    for x in 0..8 {
        let column = axis(core::array::from_fn(|y| rows[y][x]));
        for (y, value) in column.into_iter().enumerate() {
            samples[y * 8 + x] = sample(value);
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

#[cfg(test)]
pub(super) mod accuracy;
#[cfg(test)]
mod bounds;
#[cfg(test)]
mod exact;
