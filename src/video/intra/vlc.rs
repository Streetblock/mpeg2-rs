//! Intra-picture variable-length codes (ITU-T H.262, Annex B).
use super::{Bits, DecodeError};

// Short codes, including EOB, may end exactly at the slice boundary. The
// zero fill is only used for indexing. skip/read still require the real bits.
#[inline]
fn look(bits: &Bits<'_>, width: u8) -> Result<u32, DecodeError> {
    let n = bits.remaining().min(usize::from(width)) as u8;
    if n == 0 {
        return Err(DecodeError::Truncated);
    }
    Ok(bits.peek(n)? << (width - n))
}

// Table B.1 groups increments in descending order within each code length.
// An escape contributes 33 and must be followed by another address code.
pub(super) fn address(bits: &mut Bits<'_>) -> Result<usize, DecodeError> {
    let mut extra = 0usize;
    loop {
        let w = look(bits, 11)?;
        let (width, inc) = match w {
            1024.. => (1, 1),
            512.. => (3, 5 - (w >> 8)),
            256.. => (4, 7 - (w >> 7)),
            128.. => (5, 9 - (w >> 6)),
            96.. => (7, 15 - (w >> 4)),
            48.. => (8, 21 - (w >> 3)),
            36.. => (10, 39 - (w >> 1)),
            24.. => (11, 57 - w),
            8 => {
                bits.skip(11)?;
                extra = extra.checked_add(33).ok_or(DecodeError::InvalidVlc)?;
                continue;
            }
            _ if bits.remaining() < 11 => return Err(DecodeError::Truncated),
            _ => return Err(DecodeError::InvalidVlc),
        };
        bits.skip(width)?;
        return extra
            .checked_add(inc as usize)
            .ok_or(DecodeError::InvalidVlc);
    }
}

// Table B.2. The only legal types are Intra (1) and Intra, Quant (01).
pub(super) fn macroblock_quant(bits: &mut Bits<'_>) -> Result<bool, DecodeError> {
    if bits.read(1)? == 1 {
        Ok(false)
    } else if bits.read(1)? == 1 {
        Ok(true)
    } else {
        Err(DecodeError::InvalidVlc)
    }
}

// H.262 §6.3.17.1 and Table B.10. An intra macroblock in a frame picture
// may carry a forward vector for error concealment. Its value has no effect
// on reconstruction of an intact I-picture, but both residuals precede DC.
pub(super) fn concealment_vector(bits: &mut Bits<'_>, f_code: [u8; 2]) -> Result<(), DecodeError> {
    for f in f_code {
        if !(1..=9).contains(&f) {
            return Err(DecodeError::InvalidVlc);
        }
        let length = match look(bits, 11)? {
            1024.. => 1,
            512.. => 3,
            256.. => 4,
            128.. => 5,
            96.. => 7,
            48.. => 8,
            36.. => 10,
            24.. => 11,
            _ => return Err(DecodeError::InvalidVlc),
        };
        bits.skip(length)?;
        if length != 1 {
            bits.skip(f - 1)?;
        }
    }
    if bits.read(1)? != 1 {
        return Err(DecodeError::InvalidPicture);
    }
    Ok(())
}

// Tables B.12 and B.13. After the short codes, the size is determined
// by the leading ones. The longest code has no terminating zero.
pub(super) fn dc(bits: &mut Bits<'_>, luma: bool) -> Result<i32, DecodeError> {
    let w = look(bits, 10)?;
    let (width, size) = match (luma, w >> 8) {
        (true, 0) => (2, 1),
        (true, 1) => (2, 2),
        (true, 2) => (3, if w & 128 == 0 { 0 } else { 3 }),
        (false, head @ 0..=2) => (2, head as u8),
        _ => {
            let ones = ((w ^ 0x3ff).leading_zeros() - 22) as u8;
            let max_width = if luma { 9 } else { 10 };
            let size = ones + if luma { 2 } else { 1 };
            ((ones + 1).min(max_width), size.min(11))
        }
    };
    bits.skip(width)?;
    if size == 0 {
        return Ok(0);
    }
    // H.262 §7.2.1. Negative differentials use the lower half of the range.
    let raw = bits.read(size)? as i32;
    Ok(if raw < 1 << (size - 1) {
        raw + 1 - (1 << size)
    } else {
        raw
    })
}

// A prefix entry holds the length without the sign bit, run and magnitude.
// Magnitude zero marks EOB (run 0) or Escape (run 1).
type Entry = (u8, u8, u8);

const fn prefixes(codes: &[(u8, usize, u8, u8)]) -> [Entry; 1024] {
    let mut entries = [(0, 0, 0); 1024];
    let mut i = 0;
    while i < codes.len() {
        let (width, code, run, level) = codes[i];
        let first = code << (10 - width);
        let mut j = first;
        while j < first + (1 << (10 - width)) {
            assert!(entries[j].0 == 0);
            entries[j] = (width, run, level);
            j += 1;
        }
        i += 1;
    }
    // Prefixes 0..8 are reserved for the long-code path.
    let mut k = 8;
    while k < 1024 {
        assert!(entries[k].0 != 0);
        k += 1;
    }
    entries
}

// Table B.14 for subsequent coefficients. In an intra block the first
// coefficient was already decoded as differential DC (§7.2.2.2).
#[rustfmt::skip]
static ZERO: [Entry; 1024] = prefixes(&[
    (2, 0b10, 0, 0), (2, 0b11, 0, 1), (3, 0b011, 1, 1),
    (4, 0b0100, 0, 2), (4, 0b0101, 2, 1), (5, 0b00101, 0, 3),
    (5, 0b00110, 4, 1), (5, 0b00111, 3, 1), (6, 0b000001, 1, 0),
    (6, 0b000100, 7, 1), (6, 0b000101, 6, 1), (6, 0b000110, 1, 2),
    (6, 0b000111, 5, 1), (7, 0b0000100, 2, 2), (7, 0b0000101, 9, 1),
    (7, 0b0000110, 0, 4), (7, 0b0000111, 8, 1), (8, 0b00100000, 13, 1),
    (8, 0b00100001, 0, 6), (8, 0b00100010, 12, 1), (8, 0b00100011, 11, 1),
    (8, 0b00100100, 3, 2), (8, 0b00100101, 1, 3), (8, 0b00100110, 0, 5),
    (8, 0b00100111, 10, 1), (10, 0b0000001000, 16, 1), (10, 0b0000001001, 5, 2),
    (10, 0b0000001010, 0, 7), (10, 0b0000001011, 2, 3), (10, 0b0000001100, 1, 4),
    (10, 0b0000001101, 15, 1), (10, 0b0000001110, 14, 1), (10, 0b0000001111, 4, 2),
]);

// Table B.15 when intra_vlc_format is set.
#[rustfmt::skip]
static ONE: [Entry; 1024] = prefixes(&[
    (2, 0b10, 0, 1), (3, 0b010, 1, 1), (3, 0b110, 0, 2),
    (4, 0b0110, 0, 0), (4, 0b0111, 0, 3), (5, 0b00101, 2, 1),
    (5, 0b00110, 1, 2), (5, 0b00111, 3, 1), (5, 0b11100, 0, 4),
    (5, 0b11101, 0, 5), (6, 0b000001, 1, 0), (6, 0b000100, 0, 7),
    (6, 0b000101, 0, 6), (6, 0b000110, 4, 1), (6, 0b000111, 5, 1),
    (7, 0b0000100, 7, 1), (7, 0b0000101, 8, 1), (7, 0b0000110, 6, 1),
    (7, 0b0000111, 2, 2), (7, 0b1111000, 9, 1), (7, 0b1111001, 1, 3),
    (7, 0b1111010, 10, 1), (7, 0b1111011, 0, 8), (7, 0b1111100, 0, 9),
    (8, 0b00100000, 1, 5), (8, 0b00100001, 11, 1), (8, 0b00100010, 0, 11),
    (8, 0b00100011, 0, 10), (8, 0b00100100, 13, 1), (8, 0b00100101, 12, 1),
    (8, 0b00100110, 3, 2), (8, 0b00100111, 1, 4), (8, 0b11111010, 0, 12),
    (8, 0b11111011, 0, 13), (8, 0b11111100, 2, 3), (8, 0b11111101, 4, 2),
    (8, 0b11111110, 0, 14), (8, 0b11111111, 0, 15), (9, 0b000000100, 5, 2),
    (9, 0b000000101, 14, 1), (9, 0b000000111, 15, 1), (10, 0b0000001100, 2, 4),
    (10, 0b0000001101, 16, 1),
]);

// Codes longer than ten bits have 7..=11 leading zeros, a one and a
// four-bit suffix. Rows are indexed by the zero count, columns by suffix.
#[rustfmt::skip]
const LONG: [[(u8, u8); 16]; 5] = [
    [(0,11), (8,2), (4,3), (0,10), (2,4), (7,2), (21,1), (20,1),
     (0,9), (19,1), (18,1), (1,5), (3,3), (0,8), (6,2), (17,1)],
    [(10,2), (9,2), (5,3), (3,4), (2,5), (1,7), (1,6), (0,15),
     (0,14), (0,13), (0,12), (26,1), (25,1), (24,1), (23,1), (22,1)],
    [(0,31), (0,30), (0,29), (0,28), (0,27), (0,26), (0,25), (0,24),
     (0,23), (0,22), (0,21), (0,20), (0,19), (0,18), (0,17), (0,16)],
    [(0,40), (0,39), (0,38), (0,37), (0,36), (0,35), (0,34), (0,33),
     (0,32), (1,14), (1,13), (1,12), (1,11), (1,10), (1,9), (1,8)],
    [(1,18), (1,17), (1,16), (1,15), (6,3), (16,2), (15,2), (14,2),
     (13,2), (12,2), (11,2), (31,1), (30,1), (29,1), (28,1), (27,1)],
];

fn long_code(word: u32, alternate: bool, remaining: usize) -> Result<Entry, DecodeError> {
    let zeros = (word.leading_zeros() - 15) as u8; // 17-bit lookahead
    if zeros > 11 {
        return Err(if remaining < 12 {
            DecodeError::Truncated
        } else {
            DecodeError::InvalidVlc
        });
    }
    let width = zeros + 5;
    let suffix = (word >> (17 - width)) & 15;
    let (run, level) = LONG[usize::from(zeros - 7)][suffix as usize];
    // These pairs moved to short codes in Table B.15. Their former
    // positions are unassigned, not alternative spellings.
    if alternate && matches!((run, level), (0, 8..=15) | (1, 5) | (2, 4)) {
        return Err(if remaining < usize::from(width) {
            DecodeError::Truncated
        } else {
            DecodeError::InvalidVlc
        });
    }
    Ok((width, run, level))
}

// H.262 §7.2.2. Return the number of preceding zeros and the signed
// coefficient, or None for end of block. The caller checks the scan index.
#[inline]
pub(super) fn ac(
    bits: &mut Bits<'_>,
    alternate: bool,
) -> Result<Option<(usize, i32)>, DecodeError> {
    let word = look(bits, 17)?;
    let prefix = (word >> 7) as usize;
    let (width, run, level) = if prefix < 8 {
        long_code(word, alternate, bits.remaining())?
    } else if alternate {
        ONE[prefix]
    } else {
        ZERO[prefix]
    };
    if level == 0 {
        bits.skip(width)?;
        if run == 0 {
            return Ok(None);
        }
        // Table B.16. An escape uses a signed 12-bit two's complement
        // value and no separate sign bit. Two values are unavailable.
        let run = bits.read(6)? as usize;
        let level = ((bits.read(12)? as i32) << 20) >> 20;
        if matches!(level, 0 | -2048) {
            return Err(DecodeError::InvalidVlc);
        }
        return Ok(Some((run, level)));
    }
    bits.skip(width + 1)?;
    let negative = word & (1 << (16 - width)) != 0;
    let value = i32::from(level);
    Ok(Some((
        usize::from(run),
        if negative { -value } else { value },
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use DecodeError::{InvalidVlc, Truncated};

    // Align the end of the last code with the end of input. Any attempts
    // to consume the lookahead padding must fail here.
    fn exact<T>(
        word: u32,
        len: u8,
        decode: impl FnOnce(&mut Bits<'_>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        let bytes = word.to_be_bytes();
        let mut bits = Bits::new(&bytes[usize::from((32 - len) / 8)..]);
        let pad = (8 - len % 8) % 8;
        if pad != 0 {
            bits.skip(pad).unwrap();
        }
        let result = decode(&mut bits)?;
        assert_eq!(bits.remaining(), 0, "word {word:b}, length {len}");
        Ok(result)
    }

    #[test]
    fn address_groups_escapes_and_intra_types() {
        let codes = [
            (1, 1, 1),
            (3, 3, 2),
            (4, 3, 2),
            (5, 3, 2),
            (7, 7, 6),
            (8, 11, 6),
            (10, 23, 18),
            (11, 35, 24),
        ];
        let mut increment = 1;
        for (len, high, low) in codes {
            for word in (low..=high).rev() {
                assert_eq!(exact(word, len, address), Ok(increment));
                increment += 1;
            }
        }
        assert_eq!(increment, 34);
        assert_eq!(exact((8 << 12) | (8 << 1) | 1, 23, address), Ok(67));
        assert_eq!(exact(8, 11, address), Err(Truncated));
        assert_eq!(exact(15, 11, address), Err(InvalidVlc)); // MPEG-1 stuffing
        assert_eq!(exact(1, 1, macroblock_quant), Ok(false));
        assert_eq!(exact(1, 2, macroblock_quant), Ok(true));
        assert_eq!(exact(0, 2, macroblock_quant), Err(InvalidVlc));
    }

    #[test]
    fn dc_size_and_both_signs() {
        let y = [
            (4, 3),
            (0, 2),
            (1, 2),
            (5, 3),
            (6, 3),
            (14, 4),
            (30, 5),
            (62, 6),
            (126, 7),
            (254, 8),
            (510, 9),
            (511, 9),
        ];
        let c = [
            (0, 2),
            (1, 2),
            (2, 2),
            (6, 3),
            (14, 4),
            (30, 5),
            (62, 6),
            (126, 7),
            (254, 8),
            (510, 9),
            (1022, 10),
            (1023, 10),
        ];
        for (luma, codes) in [(true, y), (false, c)] {
            for (size, (prefix, width)) in codes.into_iter().enumerate() {
                let max = (1 << size) - 1;
                let len = width + size as u8;
                let parse = |b: &mut Bits<'_>| dc(b, luma);
                assert_eq!(exact((prefix << size) | max, len, parse), Ok(max as i32));
                assert_eq!(exact(prefix << size, len, parse), Ok(-(max as i32)));
                assert_eq!(exact(prefix << size >> 1, len - 1, parse), Err(Truncated));
            }
        }
    }

    #[test]
    fn ac_signs_endpoints_and_table_selection() {
        // Prefix, prefix length, run, absolute level. Append the sign.
        for (alt, code, len, run, level) in [
            (false, 0b11, 2, 0, 1),
            (true, 0b10, 2, 0, 1),
            (false, 0b0101, 4, 2, 1),
            (true, 0b11111111, 8, 0, 15),
            (true, 4, 9, 5, 2),
            (false, 10, 10, 0, 7),
            (true, 12, 10, 2, 4),
            (false, 16, 12, 0, 11),
            (true, 17, 12, 8, 2),
            (false, 26, 13, 0, 12),
            (true, 31, 14, 0, 16),
            (false, 16, 15, 0, 40),
            (false, 20, 16, 6, 3),
            (true, 27, 16, 31, 1),
        ] {
            let parse = |b: &mut Bits<'_>| ac(b, alt);
            assert_eq!(exact(code << 1, len + 1, parse), Ok(Some((run, level))));
            assert_eq!(
                exact((code << 1) | 1, len + 1, parse),
                Ok(Some((run, -level)))
            );
            for n in 0..=len {
                assert_eq!(exact(code >> (len - n), n, parse), Err(Truncated));
            }
        }
        assert_eq!(exact(2, 2, |b| ac(b, false)), Ok(None));
        assert_eq!(exact(6, 4, |b| ac(b, true)), Ok(None));
        assert_eq!(exact(16, 12, |b| ac(b, true)), Err(InvalidVlc));
        assert_eq!(exact(0, 17, |b| ac(b, false)), Err(InvalidVlc));
    }

    #[test]
    fn escape_signed_levels_and_unavailable_values() {
        for alternate in [false, true] {
            let parse = |b: &mut Bits<'_>| ac(b, alternate);
            let escape = (1 << 18) | (37 << 12);
            for level in [-2047, -1, 1, 2047] {
                let word = escape | (level as u32 & 0xfff);
                assert_eq!(exact(word, 24, parse), Ok(Some((37, level))));
                assert_eq!(exact(word >> 1, 23, parse), Err(Truncated));
            }
            assert_eq!(exact(escape, 24, parse), Err(InvalidVlc));
            assert_eq!(exact(escape | 0x800, 24, parse), Err(InvalidVlc));
        }
    }
}
