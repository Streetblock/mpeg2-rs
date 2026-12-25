//! Fused inverse quantisation and IDCT for sparse MPEG-2 blocks.
use super::{C4, axis};

// Measured crossover on film material. Count coded positions before
// mismatch control, including the DC predictor in intra blocks.
pub(super) const LIMIT: u32 = 16;

// Each saturated coefficient contributes at most 2048 / 4 per sample.
// Even with an extra mismatch term, both paths can narrow to i16 before
// clamping the complete block to the intra or inter output range.
const _: () = assert!((LIMIT + 1) * 512 <= i16::MAX as u32);

// Each Q46 basis image needs just its top-left 4x4 quadrant. The other
// quadrants follow by reflection, negating odd frequencies on each axis.
// Generate the 8 KiB table from the same Q23 weights as the separable IDCT.
static BASIS: [[i64; 16]; 64] = {
    let mut basis = [[0; 16]; 64];
    let mut k = 0;
    while k < 64 {
        let mut u = [0; 8];
        let mut v = [0; 8];
        u[k % 8] = 1;
        v[k / 8] = 1;
        let x = axis(u);
        let y = axis(v);
        let mut i = 0;
        while i < 16 {
            basis[k][i] = x[i % 4] * y[i / 4];
            i += 1;
        }
        k += 1;
    }
    basis
};

// H.262 §7.4.2.3. As in the dense path, divide signed levels towards zero.
fn inverse<const INTRA: bool>(value: i32, weight: u8, scale: i32) -> i32 {
    let adjusted = 2 * value + if INTRA { 0 } else { value.signum() };
    (adjusted * i32::from(weight) * scale / 32).clamp(-2048, 2047)
}

pub(super) fn samples<const INTRA: bool, T: Copy + Default>(
    mut mask: u64,
    block: &mut [i32; 64],
    matrix: &[u8; 64],
    scale: i32,
    precision: u8,
    convert: impl Fn(i64) -> T,
) -> [T; 64] {
    if !INTRA && mask == 1 {
        let dc = inverse::<false>(block[0], matrix[0], scale);
        // Odd DC needs no correction. For even DC, the (7,7) correction
        // moves a sample by at most 0.241. Only half-integers can cross
        // a rounding boundary, so evaluate those with the full basis.
        if dc & 7 != 4 {
            block[0] = dc;
            block[63] = 1 ^ (dc & 1);
            return [convert(i64::from((dc + 4) >> 3)); 64];
        }
    }

    // Group terms by horizontal and vertical frequency parity. As for
    // the dense transform, even 64 full-scale products fit within 2^61.
    let mut sums = [[0i64; 16]; 4];
    let mut parity = 0;
    if INTRA {
        mask &= !1;
        block[0] = block[0].saturating_mul(8 >> precision).clamp(-2048, 2047);
        parity = block[0];
        sums[0].fill(i64::from(block[0]) * C4 * C4);
    }
    while mask != 0 {
        let k = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        let level = inverse::<INTRA>(block[k], matrix[k], scale);
        parity ^= level;
        block[k] = level;
        let (u, v) = (k % 8, k / 8);
        let group = (u & 1) | ((v & 1) << 1);
        for (sum, &basis) in sums[group].iter_mut().zip(&BASIS[k]) {
            *sum += i64::from(level) * basis;
        }
    }
    if parity & 1 == 0 {
        // §7.4.4 toggles the low bit after saturation. If (7,7) was
        // already odd its contribution must decrease by one.
        let delta = 1 - 2 * (block[63] & 1);
        block[63] ^= 1;
        for (sum, &basis) in sums[3].iter_mut().zip(&BASIS[63]) {
            *sum += i64::from(delta) * basis;
        }
    }

    finish(&sums, convert)
}

// Keep the output loop separate from accumulation so both paths can
// share the same transform and clamp contiguous samples afterwards.
#[inline(never)]
fn finish<T: Copy + Default>(sums: &[[i64; 16]; 4], convert: impl Fn(i64) -> T) -> [T; 64] {
    // The even-even term has a positive sign in every quadrant. Add the
    // rounding bias once per quartet, then shift only the complete sums.
    let sample = |v: i64| convert(v >> 46);
    let mut out = [T::default(); 64];
    for y in 0..4 {
        for x in 0..4 {
            let i = y * 4 + x;
            let even = sums[0][i] + (1 << 45);
            let a = even + sums[1][i];
            let b = even - sums[1][i];
            let c = sums[2][i] + sums[3][i];
            let d = sums[2][i] - sums[3][i];
            out[8 * y + x] = sample(a + c);
            out[8 * y + 7 - x] = sample(b + d);
            out[8 * (7 - y) + x] = sample(a - c);
            out[8 * (7 - y) + 7 - x] = sample(b - d);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::finish;

    #[test]
    fn reflected_samples_round_once_at_signed_half_steps() {
        const Q: i64 = 1 << 46;
        let mut sums = [[0; 16]; 4];
        for i in 0..16 {
            let j = i as i64;
            sums[0][i] = (17 * j - 128) * Q + Q / 2 + [-1, 0, 1][i % 3];
            sums[1][i] = 5 * Q;
            sums[2][i] = 127 * Q;
            sums[3][i] = (j + 1) * Q;
        }
        // Two fractions that cross a rounding boundary only when added.
        sums[0][15] = Q / 4;
        sums[1][15] = Q / 4;

        let raw = finish(&sums, |v| v);
        let narrow = finish(&sums, |v| v as i16);
        for y in 0..8 {
            for x in 0..8 {
                let i = 4 * y.min(7 - y) + x.min(7 - x);
                let sx = if x < 4 { 1 } else { -1 };
                let sy = if y < 4 { 1 } else { -1 };
                let v = sums[0][i] + sx * sums[1][i] + sy * sums[2][i] + sx * sy * sums[3][i];
                let expected = v.div_euclid(Q) + i64::from(v.rem_euclid(Q) >= Q / 2);
                assert_eq!(raw[8 * y + x], expected, "({x}, {y})");
                assert_eq!(i64::from(narrow[8 * y + x]), expected, "({x}, {y})");
            }
        }
    }
}
