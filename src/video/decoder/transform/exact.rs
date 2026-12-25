//! Bit-exact checks against a full two-dimensional Q23 matrix product.
use super::super::{BlockMode, Matrices, static_check::Oracle};
use super::{ALTERNATE, ZIGZAG, axis, idct_samples, inter_block, intra_block, sparse};

fn direct(block: &[i32; 64]) -> [i64; 64] {
    // bounds.rs checks the individual basis weights. Here every output
    // sums all 64 terms without a separable pass or sparsity shortcuts.
    let basis: [[i64; 8]; 8] = core::array::from_fn(|k| {
        let mut unit = [0; 8];
        unit[k] = 1;
        axis(unit)
    });
    core::array::from_fn(|i| {
        let sum: i64 = block
            .iter()
            .enumerate()
            .map(|(k, &c)| i64::from(c) * basis[k / 8][i / 8] * basis[k % 8][i % 8])
            .sum();
        (sum + (1 << 45)) >> 46
    })
}

#[test]
fn residual_addition_clamps_only_the_selected_eight_rows() {
    let initial: [u8; 512] = core::array::from_fn(|i| (i * 73 + i / 11) as u8);
    let diff: [i16; 64] = core::array::from_fn(|i| [-256, 255, -1, 0, 1, -87, 109][i % 7]);
    // Packed, offset, and alternating field rows with no trailing slack.
    for (offset, pitch) in [(0, 8), (3, 17), (8, 32), (37, 64)] {
        let mut actual = initial;
        let mut expected = initial;
        for (i, &delta) in diff.iter().enumerate() {
            let at = offset + (i / 8) * pitch + i % 8;
            expected[at] = (i32::from(initial[at]) + i32::from(delta)).clamp(0, 255) as u8;
        }
        super::super::add_block(&mut actual[offset..offset + 7 * pitch + 8], pitch, &diff);
        assert_eq!(actual, expected, "offset={offset}, pitch={pitch}");
    }
}

#[test]
fn raw_samples_match_full_q23_product() {
    let check = |block| assert_eq!(idct_samples(&block, |v| v), direct(&block), "{block:?}");
    for k in 0..64 {
        for value in [-2048, -7, 7, 2047] {
            let mut block = [0; 64];
            block[k] = value;
            check(block);
        }
    }
    // Dense extremes, entire empty rows, first columns and diagonals.
    check([-2048; 64]);
    check([2047; 64]);
    for last in [-2048, -1, 0, 1, 2047] {
        let mut block = [0; 64];
        block[..8].copy_from_slice(&[-2048, 11, 0, -21, 100, -1, 35, 2047]);
        block[63] = last;
        check(block);
        block[62] = -1;
        check(block);
    }
    for stride in [1, 2, 7, 8, 9, 17, 63] {
        let mut block = [0; 64];
        for (i, c) in block.iter_mut().step_by(stride).enumerate() {
            *c = [-2048, 2047, 1, -3, 2047, -2048, 31][i % 7];
        }
        check(block);
    }
}

#[test]
fn sparse_samples_match_full_q23_product() {
    // Weight 16 and scale 1 preserve all signed inter levels before
    // mismatch control. Compare raw samples before either output clamp.
    let check = |mut block: [i32; 64], mask| {
        let mut expected = block;
        if expected.iter().sum::<i32>() & 1 == 0 {
            expected[63] ^= 1;
        }
        let raw = sparse::samples::<false, _>(mask, &mut block, &[16; 64], 1, 0, |v| v);
        assert_eq!(block, expected);
        assert_eq!(raw, direct(&expected), "{expected:?}");
    };
    for k in 0..64 {
        let mut block = [0; 64];
        block[k] = -2048;
        check(block, 1 << k);
    }
    // Each prefix adds one frequency. Exercise DC with the mismatch term,
    // single rows and columns, and separated rows with and without DC.
    for positions in [
        [0, 63, 1, 8, 36],
        [63, 0, 56, 7, 9],
        [7, 3, 1, 5, 0],
        [56, 24, 8, 40, 0],
        [10, 11, 45, 46, 63],
        [9, 27, 36, 52, 61],
    ] {
        for values in [
            [4, -1, 1, -2048, 2047],
            [-4, 1, -1, 2047, -2048],
            [-2048, 2047, -7, 3, -1],
            [2047, -2048, 7, -3, 1],
        ] {
            let mut block = [0; 64];
            let mut mask = 0;
            for (k, value) in positions.into_iter().zip(values) {
                block[k] = value;
                mask |= 1 << k;
                check(block, mask);
            }
        }
    }
}

#[test]
fn sparse_inter_dc_rounding_matches_dense_for_every_level() {
    for dc in -2048..=2047 {
        let mut block = [0; 64];
        block[0] = dc;
        let raw = sparse::samples::<false, _>(1, &mut block, &[16; 64], 1, 0, |v| v);
        let mut expected = [0; 64];
        expected[0] = dc;
        expected[63] = 1 ^ (dc & 1);
        assert_eq!(block, expected);
        assert_eq!(raw, idct_samples(&expected, |v| v), "dc = {dc}");
    }
}

#[test]
fn inverse_quantisation_matches_static_oracle() {
    fn check<const MPEG1: bool>(scale: i32, precision: u8) {
        let mut pic = crate::video::picture(&[0, 0x17, 0xff, 0xfb, 0x80]).unwrap();
        pic.intra_dc_precision = precision;
        let standard = Matrices::default();
        let weights = core::array::from_fn(|i| [1, 15, 16, 31, 255][i % 5]);
        let mut custom = Matrices {
            intra: weights,
            inter: weights,
        };
        custom.intra[0] = 8;
        for (intra, matrices) in [
            (true, &standard),
            (false, &standard),
            (true, &custom),
            (false, &custom),
        ] {
            let mode = BlockMode {
                pic,
                intra,
                field_dct: false,
                scale,
                pattern: 0x3f,
            };
            let check_block = |mut block: [i32; 64]| {
                if intra {
                    block[0] = (127 << precision) + 1;
                }
                let mask = block
                    .iter()
                    .enumerate()
                    .fold(0u64, |mask, (k, &v)| mask | (u64::from(v != 0) << k));
                let expected = Oracle::coefficients::<MPEG1>(block, &mode, matrices);
                let raw = direct(&expected);
                if !MPEG1 && mask.count_ones() <= sparse::LIMIT {
                    let mut levels = block;
                    let actual = if intra {
                        sparse::samples::<true, _>(
                            mask,
                            &mut levels,
                            &matrices.intra,
                            scale,
                            precision,
                            |v| v,
                        )
                    } else {
                        sparse::samples::<false, _>(
                            mask,
                            &mut levels,
                            &matrices.inter,
                            scale,
                            0,
                            |v| v,
                        )
                    };
                    assert_eq!(levels, expected);
                    assert_eq!(actual, raw);
                }
                let samples = if intra {
                    intra_block::<MPEG1>(mask, &mut block, &matrices.intra, scale, precision)
                        .map(i64::from)
                } else {
                    inter_block::<MPEG1>(mask, &mut block, &matrices.inter, scale).map(i64::from)
                };
                assert_eq!(block, expected);
                let low = if intra { 0 } else { -256 };
                assert_eq!(samples, raw.map(|v| v.clamp(low, 255)));
            };
            for stride in [1, 8, 21, 63, 64] {
                let mut block = [0; 64];
                for (i, c) in block.iter_mut().step_by(stride).enumerate() {
                    *c = [-3, 1, -1, 255, -255, 7, 0][i % 7];
                }
                check_block(block);
            }
            for scan in [ZIGZAG, ALTERNATE] {
                let mut block = [0; 64];
                for (i, &k) in scan[..=sparse::LIMIT as usize].iter().enumerate() {
                    block[k] = [1, -1, 255, -255, -3, 7][i % 6];
                    check_block(block);
                }
            }
        }
    }
    check::<true>(2, 0);
    check::<true>(62, 0);
    check::<false>(1, 3);
    check::<false>(7, 2);
    check::<false>(16, 0);
    check::<false>(112, 1);
}
