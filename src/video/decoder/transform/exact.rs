//! Bit-exact checks against a full two-dimensional Q23 matrix product.
use super::super::{BlockMode, Matrices, static_check::Oracle};
use super::{axis, idct_samples, reconstruct, residual};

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
fn inverse_quantisation_matches_static_oracle() {
    fn check<const MPEG1: bool>(scale: i32, precision: u8) {
        let mut pic = crate::video::picture(&[0, 0x17, 0xff, 0xfb, 0x80]).unwrap();
        pic.intra_dc_precision = precision;
        let custom = core::array::from_fn(|i| [1, 15, 16, 31, 255][i % 5]);
        for (intra, inter) in [(true, [16; 64]), (false, [16; 64]), (false, custom)] {
            let matrices = Matrices {
                inter,
                ..Matrices::default()
            };
            let mode = BlockMode {
                pic,
                intra,
                field_dct: false,
                scale,
                pattern: 0x3f,
            };
            for stride in [1, 8, 21, 63, 64] {
                let mut block = [0; 64];
                for (i, c) in block.iter_mut().step_by(stride).enumerate() {
                    *c = [-3, 1, -1, 255, -255, 7, 0][i % 7];
                }
                if intra {
                    block[0] = (127 << precision) + 1;
                }
                let expected = Oracle::coefficients::<MPEG1>(block, &mode, &matrices);
                let samples = if intra {
                    reconstruct::<MPEG1>(&mut block, &matrices.intra, scale, precision)
                        .map(i64::from)
                } else {
                    residual::<MPEG1>(&mut block, &matrices.inter, scale).map(i64::from)
                };
                assert_eq!(block, expected);
                let low = if intra { 0 } else { -256 };
                assert_eq!(samples, direct(&block).map(|v| v.clamp(low, 255)));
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
