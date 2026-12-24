//! Selected H.262 §§8.1–8.6 stream bounds. These diagnose the input.
//! They must never turn into stricter admission rules for the decoder.
use mpeg2::video::{Mpeg1, Picture, Sequence, start_code};

#[derive(Clone, Copy)]
struct Limits {
    width: u16,
    height: u16,
    samples: u64,
    rate: u32,
    buffer: u32,
    horizontal: u8,
    vertical: u8,
}

const MAIN: Limits = Limits {
    width: 720,
    height: 576,
    samples: 10_368_000,
    rate: 15_000_000,
    buffer: 112,
    horizontal: 8,
    vertical: 5,
};
const LOW: Limits = Limits {
    width: 352,
    height: 288,
    samples: 3_041_280,
    rate: 4_000_000,
    buffer: 29,
    horizontal: 7,
    vertical: 4,
};

// The public parser normalizes the frame rate. A numerator and denominator
// extension can cancel, so also check the original bits in the sequence AU.
fn base_rate(coded: &[u8]) -> bool {
    if !coded.starts_with(&[0, 0, 1, 0xb3]) {
        return true;
    }
    let Some(body) = coded.get(4..) else {
        return false;
    };
    let Some((pos, 0xb5)) = start_code(body) else {
        return false;
    };
    body.get(pos + 9).is_some_and(|b| b & 0x7f == 0)
}

// H.262 §8.1 and Annex D.9.10. MPEG-1 has no profile_and_level,
// and the constrained case can be wider than Main Level. Check the
// signalled class separately from the MPEG-2 frame/field restrictions.
pub(super) fn mpeg1(seq: Sequence, p: Picture, legacy: Mpeg1) -> Result<(), &'static str> {
    if p.coding_type == 4 {
        if seq.width > MAIN.width || seq.height > MAIN.height {
            return Err("D-picture dimensions");
        }
        return Ok(());
    }
    if !legacy.constrained_parameters {
        return Err("MPEG-1 constrained_parameters_flag not set");
    }
    let blocks = u64::from(seq.width.div_ceil(16)) * u64::from(seq.height.div_ceil(16));
    let (n, d) = seq.frame_rate;
    if seq.width > 768 || seq.height > 576 || blocks > 396 {
        return Err("MPEG-1 dimensions or macroblock count");
    }
    if u64::from(n) > 30 * u64::from(d) || blocks * u64::from(n) > 9_900 * u64::from(d) {
        return Err("MPEG-1 picture or macroblock rate");
    }
    Ok(())
}

pub(super) fn check(seq: Sequence, p: Picture, coded: &[u8]) -> Result<(), &'static str> {
    let limits = match seq.profile_and_level {
        Some(0x48 | 0x58) => MAIN, // MP@ML or SP@ML
        Some(0x4a) => LOW,         // MP@LL
        _ => return Err("profile_and_level_indication"),
    };
    if seq.chroma_format != 1 {
        return Err("chroma_format");
    }
    // Table 6-3 defines code 4, but Table 8-5 excludes it from Main.
    if !(1..=3).contains(&seq.aspect_ratio_code) {
        return Err("aspect_ratio_information");
    }
    if seq.width > limits.width
        || seq.height > limits.height
        || !seq.width.is_multiple_of(2)
        || !seq.height.is_multiple_of(2)
    {
        return Err("dimensions");
    }
    if !base_rate(coded)
        || !matches!(
            seq.frame_rate,
            (24000, 1001) | (24, 1) | (25, 1) | (30000, 1001) | (30, 1)
        )
        || (seq.height > 480 && seq.frame_rate != (25, 1))
    {
        return Err("frame_rate");
    }
    // Table 8-12 uses the complete macroblock grid including padding.
    let width = u64::from(seq.width).next_multiple_of(16);
    let height =
        u64::from(seq.height).next_multiple_of(if seq.progressive_sequence { 16 } else { 32 });
    let (n, d) = seq.frame_rate;
    if width * height * u64::from(n) > limits.samples * u64::from(d) {
        return Err("luminance_sample_rate");
    }
    if u64::from(seq.bit_rate_value) * 400 > u64::from(limits.rate) {
        return Err("bit_rate");
    }
    if seq.vbv_buffer_size > limits.buffer {
        return Err("vbv_buffer_size");
    }
    if p.intra_dc_precision > 2 {
        return Err("intra_dc_precision");
    }
    if seq.profile_and_level == Some(0x58) && p.coding_type == 3 {
        return Err("B in Simple Profile");
    }
    if p.repeat_first_field
        && (seq.progressive_sequence
            || matches!(seq.frame_rate, (24000, 1001) | (24, 1))
            || (seq.profile_and_level != Some(0x4a)
                && p.coding_type == 3
                && seq.frame_rate == (25, 1)))
    {
        return Err("repeat_first_field");
    }
    let vertical = limits.vertical - u8::from(p.picture_structure != 3);
    for (direction, [x, y]) in p.f_code.into_iter().enumerate() {
        let unused = if direction == 0 {
            p.coding_type == 1 && !p.concealment_motion_vectors
        } else {
            p.coding_type != 3
        };
        if (unused && [x, y] != [15; 2]) || (!unused && (x > limits.horizontal || y > vertical)) {
            return Err("f_code");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mpeg2::video::{picture, sequence};

    #[test]
    fn constrained_and_dc_only_have_distinct_limits() {
        let mut seq = sequence(&[0x30, 0, 0x80, 0x13, 0, 3, 0x20, 0x0c]).unwrap();
        let mut pic = picture(&[0, 0x0f, 0xff, 0xf8]).unwrap();
        let mut legacy = Mpeg1 {
            constrained_parameters: true,
            full_pel: [false; 2],
        };
        assert_eq!(mpeg1(seq, pic, legacy), Ok(()));
        seq.height = 144;
        assert!(mpeg1(seq, pic, legacy).is_err());
        seq.width = 352;
        legacy.constrained_parameters = false;
        assert!(mpeg1(seq, pic, legacy).is_err());
        pic.coding_type = 4;
        assert_eq!(mpeg1(seq, pic, legacy), Ok(()));
    }

    #[test]
    fn signalled_bounds_and_cancelling_rate_extensions() {
        let mut seq = sequence(&[0x2d, 2, 0x40, 0x23, 0x24, 0x9f, 0x23, 0x80]).unwrap();
        seq.profile_and_level = Some(0x48);
        seq.bit_rate_value = 37_500;
        let mut pic = picture(&[0, 0x0f, 0xff, 0xf8]).unwrap();
        assert_eq!(check(seq, pic, &[]), Ok(()));
        assert_eq!(
            check(
                Sequence {
                    bit_rate_value: 37_501,
                    ..seq
                },
                pic,
                &[]
            ),
            Err("bit_rate")
        );
        assert_eq!(
            check(
                Sequence {
                    vbv_buffer_size: 113,
                    ..seq
                },
                pic,
                &[]
            ),
            Err("vbv_buffer_size")
        );
        assert_eq!(
            check(
                Sequence {
                    frame_rate: (30000, 1001),
                    ..seq
                },
                pic,
                &[]
            ),
            Err("frame_rate")
        );
        let mut coded = [
            0, 0, 1, 0xb3, 0x2d, 2, 0x40, 0x23, 0x24, 0x9f, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x8a,
            0, 1, 0, 0,
        ];
        assert_eq!(check(seq, pic, &coded), Ok(()));
        coded[21] = 0x21; // (n+1)/(d+1) = 2/2
        assert_eq!(check(seq, pic, &coded), Err("frame_rate"));
        pic.coding_type = 3;
        pic.f_code = [[8, 5]; 2];
        assert_eq!(check(seq, pic, &[]), Ok(()));
        assert_eq!(
            check(
                Sequence {
                    profile_and_level: Some(0x58),
                    ..seq
                },
                pic,
                &[]
            ),
            Err("B in Simple Profile")
        );
        pic.picture_structure = 1;
        assert_eq!(check(seq, pic, &[]), Err("f_code"));
        pic.f_code = [[8, 4]; 2];
        assert_eq!(check(seq, pic, &[]), Ok(()));
    }
}
