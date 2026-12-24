//! Independent accuracy checks of the decoder's signed 8 × 8 transform.
extern crate std;

use super::{idct, idct_samples};
use core::f64::consts::{FRAC_1_SQRT_2, PI};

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
    // H.262 (2000) Annex A, item 4. All 4,096 near-DC blocks.
    let last = core::array::from_fn::<_, 8, _>(|x| basis(x, 7));
    for dc in -2048..=2047 {
        let mut block = [0; 64];
        block[0] = dc;
        block[63] = (dc & 1) ^ 1;
        let raw = idct_samples(&block, |v| v);
        let intra = idct(&block);
        for (i, sample) in signed_idct(&block).into_iter().enumerate() {
            let exact = f64::from(dc) / 8.0 + f64::from(block[63]) * last[i / 8] * last[i % 8];
            assert_eq!(raw[i], exact.round() as i64, "dc={dc}, sample={i}");
            let expected = exact.round().clamp(-256.0, 255.0) as i16;
            assert_eq!(sample, expected, "dc={dc}, sample={i}");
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

// ISO/IEC 23002-1:2006 §5.5.1.2. The state wraps modulo 2^32. Integer
// division evaluates the specified floor without a floating-point boundary.
fn random_block(state: &mut u32, low: i32, high: i32) -> [i32; 64] {
    let width = (high - low + 1) as u64;
    core::array::from_fn(|_| {
        *state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let scaled = u64::from(*state & 0x7fff_fffe) * width;
        low + (scaled / i32::MAX as u64) as i32
    })
}

// Even outside the four §5.2 epsilon positions, individual irrational
// terms can cancel to an exact half. Increasing floating-point precision
// alone can still round these the wrong way. For close calls, collect
// cos(a+b) + cos(a-b) in integer multiples of 1/8 for each angle.
fn exact_eighth<const INVERSE: bool>(input: &[i32; 64], index: usize) -> Option<i32> {
    // Both DC and cos(pi/4) have weight 1/sqrt(2) before scaling.
    let angle = |x: usize, k: usize| if k == 0 { 4 } else { (2 * x + 1) * k };
    let mut terms = [0; 8];
    for (j, &sample) in input.iter().enumerate() {
        let (p, k) = if INVERSE { (index, j) } else { (j, index) };
        let x = angle(p % 8, k % 8);
        let y = angle(p / 8, k / 8);
        for n in [x + y, x.abs_diff(y)] {
            let n = n % 32;
            match n.min(32 - n) {
                a @ 0..=7 => terms[a] += sample,
                8 => {} // cos(pi/2)
                a => terms[16 - a] -= sample,
            }
        }
    }
    terms[1..].iter().all(|&v| v == 0).then_some(terms[0])
}

fn rounded<const INVERSE: bool>(input: &[i32; 64], i: usize, value: f64) -> i32 {
    // §5.2 applies epsilon only to these four FDCT coefficients.
    // §5.4 and H.262 Annex A round the inverse without epsilon.
    if !INVERSE && matches!(i, 0 | 4 | 32 | 36) {
        return (value.abs() + 0.5 + 1e-10).floor().copysign(value) as i32;
    }
    let nearest = value.round();
    if (value - nearest).abs() >= 0.5 - 1e-9
        && let Some(n) = exact_eighth::<INVERSE>(input, i)
    {
        return (f64::from(n) / 8.0).round() as i32;
    }
    nearest as i32
}

fn reference<const INVERSE: bool>(input: &[i32; 64], matrix: &[[f64; 8]; 8]) -> [i32; 64] {
    let rows = reference_pass(&input.map(f64::from), matrix);
    let result = reference_pass(&rows, matrix);
    core::array::from_fn(|i| rounded::<INVERSE>(input, i, result[i]))
}

// Shared by the block statistics and the picture-level static comparison.
pub(in crate::video::decoder) fn reference_idct(input: &[i32; 64]) -> [i32; 64] {
    static INVERSE: std::sync::LazyLock<[[f64; 8]; 8]> = std::sync::LazyLock::new(|| {
        core::array::from_fn(|x| core::array::from_fn(|k| basis(x, k)))
    });
    reference::<true>(input, &INVERSE)
}

#[test]
fn reference_generator_and_rounding() {
    // Independent checkpoints for the first row and final sample of each
    // initial block. Each range starts at seed 1.
    for (low, high, prefix, last) in [
        (-256, 255, [7, -167, -98, 17], -196),
        (-5, 5, [0, -4, -2, 0], -4),
        (-300, 300, [8, -195, -115, 21], -229),
        (-384, 383, [10, -250, -147, 26], -293),
    ] {
        let mut state = 1;
        let block = random_block(&mut state, low, high);
        assert_eq!(block[..4], prefix);
        assert_eq!(block[63], last);
    }
    // cos²(pi/8) + cos²(3pi/8) = 1. The two diagonal samples
    // therefore give exactly ±1/2 at frequencies (2,2) and (6,6).
    for sign in [-1, 1] {
        let mut input = [0; 64];
        input[0] = 2 * sign;
        input[9] = 2 * sign;
        for i in [18, 54] {
            assert_eq!(exact_eighth::<false>(&input, i), Some(4 * sign));
            let below = f64::from(sign) * (0.5 - 1e-13);
            assert_eq!(rounded::<false>(&input, i, below), sign);
        }
        input[9] = 0;
        assert_eq!(exact_eighth::<false>(&input, 18), None);
        input[0] = 4 * sign;
        for i in [0, 4, 32, 36] {
            assert_eq!(
                rounded::<false>(&input, i, f64::from(sign) * (0.5 - 1e-12)),
                sign
            );
        }
        for i in 0..64 {
            assert_eq!(
                rounded::<true>(&input, i, f64::from(sign) * (0.5 - 1e-13)),
                sign
            );
        }
    }
}

#[test]
fn zero_block_has_exact_zero_output_before_saturation() {
    // §5.5.2. No mismatch correction or inverse quantisation in this test.
    assert_eq!(idct_samples(&[0; 64], |v| v), [0; 64]);
}

struct Errors {
    peak: [i64; 64],
    bias: [i64; 64],
    energy: [i64; 64],
}

impl Errors {
    fn new() -> Self {
        Self {
            peak: [0; 64],
            bias: [0; 64],
            energy: [0; 64],
        }
    }

    fn measure(&mut self, actual: [i64; 64], expected: [i32; 64]) {
        for i in 0..64 {
            let ideal = i64::from(expected[i]);
            // Stronger local check on the unbounded output. Saturation
            // could otherwise hide a numerical error in the wide sets.
            assert!(
                actual[i].abs_diff(ideal) <= 1,
                "sample {i}: expected {ideal}, got {}",
                actual[i]
            );
            let value = actual[i].clamp(-256, 255);
            let reference = ideal.clamp(-256, 255);
            if !(-257..=256).contains(&ideal) {
                assert_eq!(value, reference);
            }
            let error = value - reference;
            self.peak[i] = self.peak[i].max(error.abs());
            self.bias[i] += error;
            self.energy[i] += error * error;
        }
    }

    fn check(&self, count: i64, low: i32, high: i32, sign: i32) {
        let peak = *self.peak.iter().max().unwrap();
        let max_bias = self.bias.map(i64::abs).into_iter().max().unwrap();
        let max_energy = *self.energy.iter().max().unwrap();
        let bias = self.bias.iter().sum::<i64>();
        let energy = self.energy.iter().sum::<i64>();
        let samples = 64 * count;
        std::eprintln!(
            "IDCT [{low},{high}] sign={sign} blocks={count} peak={peak} mean={:.10} mse={:.10} max_abs_mean={:.8} max_mse={:.8}",
            bias as f64 / samples as f64,
            energy as f64 / samples as f64,
            max_bias as f64 / count as f64,
            max_energy as f64 / count as f64,
        );
        // §5.5.1.3. Apply the stricter 10,000-block limits even to long
        // runs. Compare exact sums, independently for each set and sign.
        assert!(peak <= 1);
        assert!(max_bias * 1000 <= 15 * count);
        assert!(max_energy * 100 <= 6 * count);
        assert!(bias.abs() * 10_000 <= 15 * samples);
        assert!(energy * 100 <= 2 * samples);
    }
}

const RANGES: [(i32, i32); 4] = [(-256, 255), (-5, 5), (-300, 300), (-384, 383)];

fn check_series(low: i32, high: i32, blocks: i64) {
    let inverse = core::array::from_fn(|x| core::array::from_fn(|k| basis(x, k)));
    let forward = core::array::from_fn(|k| core::array::from_fn(|x| inverse[x][k]));
    // §5.5.1.1. Negate the input samples, before the FDCT and asymmetric
    // 12-bit clipping. Replaying the same seed avoids buffering all blocks.
    for sign in [1, -1] {
        let mut state = 1u32;
        let mut errors = Errors::new();
        for _ in 0..blocks {
            let pixels = random_block(&mut state, low, high).map(|p| sign * p);
            let coeffs = reference::<false>(&pixels, &forward).map(|v| v.clamp(-2048, 2047));
            let expected = reference::<true>(&coeffs, &inverse);
            errors.measure(idct_samples(&coeffs, |v| v), expected);
        }
        errors.check(blocks, low, high, sign);
    }
}

#[test]
fn signed_idct_statistics_and_saturation() {
    // §5.5.1 for B=8, plus a short run of the wider range.
    for (low, high) in RANGES {
        check_series(low, high, 10_000);
    }
}

#[test]
#[ignore = "eight million blocks, run in release mode"]
fn extended_idct_statistics() {
    for (low, high) in RANGES {
        check_series(low, high, 1_000_000);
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
