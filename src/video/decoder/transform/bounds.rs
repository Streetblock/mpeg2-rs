//! Integer bounds for the H.262 Annex A transform, independent of libm.
use super::{axis, idct, idct_samples, residual};

const ONE: u128 = 1 << 48;
type Interval = (u128, u128);

// From an enclosing Q48 interval for cos(t), bound cos(t/2) and
// sin(t/2) by sqrt((1 ± cos(t))/2). Integer square roots round down.
fn half_angles((lo, hi): Interval) -> (Interval, Interval) {
    let root = |x: u128| (x * ONE / 2).isqrt();
    (
        (root(ONE + lo), root(ONE + hi) + 1),
        (root(ONE - hi), root(ONE - lo) + 1),
    )
}

#[test]
fn q23_basis_bounds_the_two_pass_error_for_all_twelve_bit_blocks() {
    // Starting at pi/2, enclose cos(k*pi/16) for k = 1..7.
    let (c4, _) = half_angles((0, 0));
    let (c2, c6) = half_angles(c4);
    let (c1, c7) = half_angles(c2);
    let (c3, c5) = half_angles(c6);
    let cos = [c1, c2, c3, c4, c5, c6, c7];

    let mut worst = 0;
    for u in 0..8 {
        let mut unit = [0; 8];
        unit[u] = 1;
        for (x, weight) in axis(unit).into_iter().enumerate() {
            // Fold the angle into the first quadrant. The DC weight
            // uses 1/sqrt(2) = cos(pi/4) in place of cos(0).
            let k = if u == 0 { 4 } else { (2 * x + 1) * u % 32 };
            let k = k.min(32 - k);
            assert_eq!(weight.is_negative(), k > 8, "u={u}, x={x}");
            let (lo, hi) = cos[k.min(16 - k) - 1];
            // The axis weights approximate cos(t)/2. Compare twice
            // their magnitude to both endpoints in Q48 units.
            let twice = u128::from(weight.unsigned_abs()) << (48 - 22);
            assert!(twice < ONE);
            let error = twice.abs_diff(lo).max(twice.abs_diff(hi)).div_ceil(2);
            assert!(error <= ONE >> 24, "u={u}, x={x}");
            worst = worst.max(error);
        }
    }

    // The two linear passes have no intermediate rounding. Both exact
    // and approximate weights have magnitude <= 1/2, so replacing both
    // factors of a product costs at most worst/2 + worst/2. Each output
    // sums 64 such products weighted by coefficients of magnitude <= 2048.
    let before_rounding = 64 * 2048 * worst;
    assert!(before_rounding <= ONE / 128);
    // Each nearest rounding adds at most 1/2, even with different tie
    // rules. The integer difference is at most one, also after clipping.
    assert_eq!((before_rounding + ONE) / ONE, 1);
}

#[test]
fn exact_frequency_four_blocks_cross_both_saturation_limits() {
    // The DC and frequency-four weights give (4n ± (4n+1))/8, hence
    // n+1/8 or -1/8. This crosses every boundary of H.262 (2000)
    // Annex A item 3 and extends beyond its [-384, 383] precondition.
    for n in -511..=511 {
        for frequency in [4, 32] {
            let mut block = [0; 64];
            block[0] = 4 * n;
            block[frequency] = 4 * n + 1;
            let raw = idct_samples(&block, |v| v);
            let intra = idct(&block);
            // Weight 16 and scale 1 preserve all levels after truncation.
            // The odd sum leaves mismatch control inactive (§7.4.4).
            let signed = residual::<false>(&mut block, &[16; 64], 1);
            for i in 0..64 {
                let pos = if frequency == 4 { i % 8 } else { i / 8 };
                let expected = if matches!(pos, 0 | 3 | 4 | 7) { n } else { 0 };
                assert_eq!(raw[i], i64::from(expected));
                assert_eq!(signed[i], expected.clamp(-256, 255) as i16);
                assert_eq!(intra[i], expected.clamp(0, 255) as u8);
            }
        }
    }
}
