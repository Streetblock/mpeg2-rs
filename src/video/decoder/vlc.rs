//! I-, P- and B-picture variable-length codes (ITU-T H.262, Annex B).
use super::{Bits, DecodeError};

// Short codes, including EOB, may end exactly at the slice boundary. The
// zero fill is only used for indexing. skip/read still require the real bits.
#[inline]
fn look(bits: &Bits<'_>, width: u8) -> Result<u32, DecodeError> {
    if bits.pos / 8 >= bits.data.len() {
        return Err(DecodeError::Truncated);
    }
    Ok(bits.peek_padded(width))
}

// Table B.1 groups increments in descending order within each code length.
// Zero denotes the address escape. Table B.10 shares codes 1..=33.
#[inline]
fn address_code(bits: &mut Bits<'_>) -> Result<u32, DecodeError> {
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
        8 => (11, 0),
        _ if bits.remaining() < 11 => return Err(DecodeError::Truncated),
        _ => return Err(DecodeError::InvalidVlc),
    };
    bits.skip(width)?;
    Ok(inc)
}

// An escape contributes 33 and must be followed by another address code.
pub(super) fn address<const MPEG1: bool>(bits: &mut Bits<'_>) -> Result<usize, DecodeError> {
    // MPEG-1 stuffing can repeat before the increment and its escapes.
    // It never contributes to the address (H.262 Annex D.9.2).
    if MPEG1 {
        while bits.remaining() >= 11 && bits.peek(11)? == 15 {
            bits.skip(11)?;
        }
    }
    let mut extra = 0usize;
    loop {
        let inc = address_code(bits)?;
        if inc != 0 {
            return extra
                .checked_add(inc as usize)
                .ok_or(DecodeError::InvalidVlc);
        }
        extra = extra.checked_add(33).ok_or(DecodeError::InvalidVlc)?;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Modes {
    pub intra: bool,
    pub quant: bool,
    pub forward: bool,
    pub backward: bool,
    pub pattern: bool,
}

// Tables B.2–B.4. The five flags are the non-scalable columns of
// macroblock_type. Short prefixes occupy all their six-bit suffixes.
pub(super) fn modes(bits: &mut Bits<'_>, coding_type: u8) -> Result<Modes, DecodeError> {
    const QUANT: u8 = 16;
    const FORWARD: u8 = 8;
    const BACKWARD: u8 = 4;
    const PATTERN: u8 = 2;
    const INTRA: u8 = 1;

    let (width, flags) = match coding_type {
        1 => match look(bits, 2)? {
            2.. => (1, INTRA),
            1 => (2, QUANT | INTRA),
            _ if bits.remaining() < 2 => return Err(DecodeError::Truncated),
            _ => return Err(DecodeError::InvalidVlc),
        },
        2 => match look(bits, 6)? {
            32.. => (1, FORWARD | PATTERN),
            16.. => (2, PATTERN),
            8.. => (3, FORWARD),
            6.. => (5, INTRA),
            4.. => (5, QUANT | FORWARD | PATTERN),
            2.. => (5, QUANT | PATTERN),
            1 => (6, QUANT | INTRA),
            _ if bits.remaining() < 6 => return Err(DecodeError::Truncated),
            _ => return Err(DecodeError::InvalidVlc),
        },
        3 => match look(bits, 6)? {
            48.. => (2, FORWARD | BACKWARD | PATTERN),
            32.. => (2, FORWARD | BACKWARD),
            24.. => (3, BACKWARD | PATTERN),
            16.. => (3, BACKWARD),
            12.. => (4, FORWARD | PATTERN),
            8.. => (4, FORWARD),
            6.. => (5, INTRA),
            4.. => (5, QUANT | FORWARD | BACKWARD | PATTERN),
            3 => (6, QUANT | FORWARD | PATTERN),
            2 => (6, QUANT | BACKWARD | PATTERN),
            1 => (6, QUANT | INTRA),
            _ if bits.remaining() < 6 => return Err(DecodeError::Truncated),
            _ => return Err(DecodeError::InvalidVlc),
        },
        4 => match bits.peek(1)? {
            1 => (1, INTRA),
            _ => return Err(DecodeError::InvalidVlc),
        },
        _ => return Err(DecodeError::InvalidPicture),
    };
    bits.skip(width)?;
    Ok(Modes {
        intra: flags & INTRA != 0,
        quant: flags & QUANT != 0,
        forward: flags & FORWARD != 0,
        backward: flags & BACKWARD != 0,
        pattern: flags & PATTERN != 0,
    })
}

// Table B.9 in descending code order by length. Expand all suffixes at
// compile time. 000000000 is reserved and 000000001 is illegal in 4:2:0.
static PATTERNS: [(u8, u8); 512] = {
    let groups: [&[u8]; 7] = [
        &[60],
        &[4, 8, 16, 32],
        &[12, 48, 20, 40, 28, 44, 52, 56, 1, 61, 2, 62],
        &[24, 36, 3, 63],
        &[5, 9, 17, 33, 6, 10, 18, 34],
        &[
            7, 11, 19, 35, 13, 49, 21, 41, 14, 50, 22, 42, 15, 51, 23, 43, 25, 37, 26, 38, 29, 45,
            53, 57, 30, 46, 54, 58,
        ],
        &[31, 47, 55, 59, 27, 39],
    ];
    let mut table = [(0, 0); 512];
    let mut end = table.len();
    let mut width = 3;
    while width <= 9 {
        let group = groups[width - 3];
        let mut i = 0;
        while i < group.len() {
            let start = end - (1 << (9 - width));
            while end > start {
                end -= 1;
                table[end] = (width as u8, group[i]);
            }
            i += 1;
        }
        width += 1;
    }
    assert!(end == 2);
    table
};

pub(super) fn coded_pattern(bits: &mut Bits<'_>) -> Result<u8, DecodeError> {
    let (width, pattern) = PATTERNS[look(bits, 9)? as usize];
    if width == 0 {
        return Err(if bits.remaining() < 9 {
            DecodeError::Truncated
        } else {
            DecodeError::InvalidVlc
        });
    }
    bits.skip(width)?;
    Ok(pattern)
}

// H.262 §7.6.3.1. In dual prime a differential code follows each
// component, so the horizontal and vertical VLCs can also be read apart.
#[inline(always)]
pub(super) fn motion_component(
    bits: &mut Bits<'_>,
    code: u8,
    predictor: i32,
) -> Result<i32, DecodeError> {
    if !(1..=9).contains(&code) {
        return Err(DecodeError::InvalidVlc);
    }
    // A one-bit code repeats the predictor without a residual (Table B.10).
    // Avoid an 11-bit lookahead, including the short tail of a slice.
    if bits
        .data
        .get(bits.pos / 8)
        .is_some_and(|&b| b & (0x80 >> (bits.pos % 8)) != 0)
    {
        bits.pos += 1;
        return Ok(predictor);
    }
    motion_delta(bits, code, predictor)
}

#[inline(never)]
fn motion_delta(bits: &mut Bits<'_>, code: u8, mut predictor: i32) -> Result<i32, DecodeError> {
    // Remaining Table B.10 entries in Table B.1 order: −1, +1, ..., +16.
    let index = address_code(bits)?;
    if index < 2 {
        return Err(DecodeError::InvalidVlc);
    }
    let size = code - 1;
    let residual = if size == 0 {
        0
    } else {
        bits.read(size)? as i32
    };
    let magnitude = (((index / 2) as i32 - 1) << size) + residual + 1;
    let delta = if index & 1 == 0 {
        -magnitude
    } else {
        magnitude
    };
    let limit = 16 << size;
    // Positive limit is excluded, even before predictor addition.
    if delta >= limit {
        return Err(DecodeError::InvalidVlc);
    }
    predictor += delta;
    if predictor < -limit {
        predictor += 2 * limit;
    } else if predictor >= limit {
        predictor -= 2 * limit;
    }
    Ok(predictor)
}

#[inline]
pub(super) fn motion_vector(
    bits: &mut Bits<'_>,
    f_code: [u8; 2],
    predictor: [i32; 2],
) -> Result<[i32; 2], DecodeError> {
    Ok([
        motion_component(bits, f_code[0], predictor[0])?,
        motion_component(bits, f_code[1], predictor[1])?,
    ])
}

// §7.2.2.2. A non-intra block cannot start with EOB. Instead the prefix
// 1 carries a sign bit for (run 0, level ±1). Other codes use Table B.14.
#[cfg_attr(target_pointer_width = "64", inline(always))]
pub(super) fn first_coefficient<const MPEG1: bool>(
    bits: &mut Bits<'_>,
) -> Result<(usize, i32), DecodeError> {
    let word = bits.peek_padded(17) as usize;
    if word >> 16 != 0 {
        bits.skip(2)?;
        return Ok((0, if word >> 15 == 0b10 { 1 } else { -1 }));
    }
    decode_ac::<MPEG1>(bits, &ZERO, word)?.ok_or(DecodeError::InvalidVlc)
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

// Prefix length without the sign bit, code, run and magnitude.
// Magnitude zero marks EOB (run 0) or Escape (run 1).
type Code = (u8, usize, u8, u8);

// Table B.14 for subsequent coefficients. In an intra block the first
// coefficient was already decoded as differential DC (§7.2.2.2).
#[rustfmt::skip]
const B14: &[Code] = &[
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
];

// Table B.15 when intra_vlc_format is set.
#[rustfmt::skip]
const B15: &[Code] = &[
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
];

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

// Each entry holds the total length, run and signed level. The first
// 11 bits cover every short code including its sign. Long codes have
// at least seven leading zeros, leaving ten bits of the 17-bit window.
// Four-byte stride for indexed loads in the VLC loop.
#[derive(Clone, Copy)]
#[cfg_attr(target_pointer_width = "64", repr(align(4)))]
struct Entry(u8, u8, i8);
const SHORT_SIZE: usize = 1 << 11;
const LONG_SIZE: usize = 1 << 10;
type AcTable = [Entry; SHORT_SIZE + LONG_SIZE];
const INVALID: u8 = 2; // Third zero-level marker, after EOB and Escape.

const fn fill(table: &mut AcTable, base: usize, bits: u8, code: Code) {
    let (width, prefix, run, level) = code;
    let length = width + (level != 0) as u8;
    let start = prefix << (bits - width);
    let mut i = start;
    while i < start + (1 << (bits - width)) {
        assert!(table[base + i].0 == 0);
        let negative = i & (1 << (bits - length)) != 0;
        let value = level as i8;
        table[base + i] = Entry(length, run, if negative { -value } else { value });
        i += 1;
    }
}

const fn prefixes(codes: &[Code], alternate: bool) -> AcTable {
    let mut table = [Entry(0, 0, 0); SHORT_SIZE + LONG_SIZE];
    let mut i = 0;
    while i < codes.len() {
        fill(&mut table, 0, 11, codes[i]);
        i += 1;
    }
    // Twelve consecutive zeros are invalid even without a sign bit.
    fill(&mut table, SHORT_SIZE, 17, (12, 0, INVALID, 0));
    let mut row = 0;
    while row < LONG.len() {
        let mut suffix = 0;
        while suffix < 16 {
            let (run, level) = LONG[row][suffix];
            // B.15 reassigns these pairs to short codes only.
            let (run, level) = if alternate && matches!((run, level), (0, 8..=15) | (1, 5) | (2, 4))
            {
                (INVALID, 0)
            } else {
                (run, level)
            };
            let code = (12 + row as u8, 16 + suffix, run, level);
            fill(&mut table, SHORT_SIZE, 17, code);
            suffix += 1;
        }
        row += 1;
    }
    // The first 16 short indices are routed to the long table.
    let mut k = 16;
    while k < table.len() {
        assert!(table[k].0 != 0);
        k += 1;
    }
    table
}

static ZERO: AcTable = prefixes(B14, false);
static ONE: AcTable = prefixes(B15, true);

// H.262 §7.2.2. Return the number of preceding zeros and the signed
// coefficient, or None for end of block. The caller checks the scan index.
#[inline]
pub(super) fn ac<const MPEG1: bool>(
    bits: &mut Bits<'_>,
    alternate: bool,
) -> Result<Option<(usize, i32)>, DecodeError> {
    // Check the frequent B.14 end-of-block before accessing the table.
    // Even an empty window is safe: its padded zeros select the invalid
    // twelve-zero prefix, which requires twelve real bits to reject.
    let word = bits.peek_padded(17) as usize;
    if !alternate && word >> 15 == 0b10 {
        bits.skip(2)?;
        return Ok(None);
    }
    decode_ac::<MPEG1>(bits, if alternate { &ONE } else { &ZERO }, word)
}

#[inline]
fn lookup(table: &AcTable, word: usize) -> (u8, u8, i32) {
    let index = if word < LONG_SIZE {
        SHORT_SIZE + word
    } else {
        word >> 6
    };
    let Entry(width, run, level) = table[index];
    (width, run, i32::from(level))
}

// B.14 for a complete window. A zero level leaves escape and invalid
// prefixes to the checked single-symbol reader.
#[cfg(target_pointer_width = "64")]
#[inline]
pub(super) fn b14(word: usize) -> (u8, u8, i32) {
    lookup(&ZERO, word)
}

#[inline]
fn decode_ac<const MPEG1: bool>(
    bits: &mut Bits<'_>,
    table: &AcTable,
    word: usize,
) -> Result<Option<(usize, i32)>, DecodeError> {
    let (width, run, level) = lookup(table, word);
    if level != 0 {
        bits.skip(width)?;
        return Ok(Some((usize::from(run), level)));
    }
    if run == INVALID {
        return Err(if bits.remaining() < usize::from(width) {
            DecodeError::Truncated
        } else {
            DecodeError::InvalidVlc
        });
    }
    bits.skip(width)?;
    if run == 0 {
        return Ok(None);
    }
    escape::<MPEG1>(bits).map(Some)
}

fn escape<const MPEG1: bool>(bits: &mut Bits<'_>) -> Result<(usize, i32), DecodeError> {
    let run = bits.read(6)? as usize;
    if MPEG1 {
        // ISO/IEC 11172-2 Table B.5, H.262 D.9.3. The sentinels
        // extend the signed byte to +128..255 or -255..-128.
        let level = match bits.read(8)? as i8 {
            0 => match bits.read(8)? {
                n @ 128..=255 => n as i32,
                _ => return Err(DecodeError::InvalidVlc),
            },
            -128 => match bits.read(8)? {
                n @ 1..=128 => n as i32 - 256,
                _ => return Err(DecodeError::InvalidVlc),
            },
            n => i32::from(n),
        };
        return Ok((run, level));
    }
    // H.262 Table B.16 uses a signed 12-bit two's complement value.
    let level = ((bits.read(12)? as i32) << 20) >> 20;
    if matches!(level, 0 | -2048) {
        return Err(DecodeError::InvalidVlc);
    }
    Ok((run, level))
}

#[cfg(test)]
mod tests {
    use super::*;
    use DecodeError::{InvalidVlc, Truncated};

    #[test]
    fn lookahead_pads_only_the_table_index_at_every_bit_offset() {
        let bytes = [0x9d, 0x42, 0xef, 0x08, 0x75];
        for end in 0..=bytes.len() {
            let data = &bytes[..end];
            for pos in 0..=end * 8 {
                for width in 1..=24 {
                    let mut bits = Bits { data, pos };
                    let mut expected = 0;
                    for i in pos..pos + usize::from(width) {
                        expected <<= 1;
                        if let Some(byte) = data.get(i / 8) {
                            expected |= u32::from((byte >> (7 - i % 8)) & 1);
                        }
                    }
                    assert_eq!(
                        look(&bits, width),
                        (pos < end * 8).then_some(expected).ok_or(Truncated)
                    );
                    if usize::from(width) <= bits.remaining() {
                        assert_eq!(bits.read(width), Ok(expected));
                        assert_eq!(bits.pos, pos + usize::from(width));
                    } else {
                        assert_eq!(bits.read(width), Err(Truncated));
                        assert_eq!(bits.skip(width), Err(Truncated));
                        assert_eq!(bits.pos, pos);
                    }
                }
            }
        }
    }

    #[test]
    fn mixed_reads_match_individual_bits_across_window_boundaries() {
        let data: [u8; 41] = core::array::from_fn(|i| (i * 73 + 29) as u8);
        for start in 0..8 {
            let mut bits = Bits {
                data: &data,
                pos: start,
            };
            let mut pos = start;
            let widths = [1, 17, 7, 24, 11, 2, 8, 19];
            let limit = data.len() * 8;
            for (step, width) in widths.into_iter().cycle().enumerate() {
                // Use individual input bits as the oracle, including short tails.
                for n in [width, 24, 1, width] {
                    let end = pos + usize::from(n);
                    let mut value = 0u32;
                    for i in pos..end {
                        value <<= 1;
                        if i < limit {
                            value |= u32::from(data[i / 8] >> (7 - i % 8) & 1);
                        }
                    }
                    assert_eq!(bits.peek_padded(n), value);
                    if end <= limit {
                        assert_eq!(bits.peek(n), Ok(value));
                    } else {
                        assert_eq!(bits.peek(n), Err(Truncated));
                        assert_eq!(bits.read(n), Err(Truncated));
                        assert_eq!(bits.skip(n), Err(Truncated));
                    }
                    assert_eq!(bits.pos, pos);
                    assert_eq!(bits.remaining(), limit - pos);
                }
                if pos == limit {
                    break;
                }
                let n = usize::from(width).min(limit - pos) as u8;
                if step % 3 == 0 {
                    bits.skip(n).unwrap();
                } else {
                    let value = bits.peek(n).unwrap();
                    assert_eq!(bits.read(n), Ok(value));
                }
                pos += usize::from(n);
            }
        }
    }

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
    fn address_groups_and_escapes() {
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
                assert_eq!(exact(word, len, address::<false>), Ok(increment));
                increment += 1;
            }
        }
        assert_eq!(increment, 34);
        assert_eq!(
            exact((8 << 12) | (8 << 1) | 1, 23, address::<false>),
            Ok(67)
        );
        assert_eq!(exact(8, 11, address::<false>), Err(Truncated));
        assert_eq!(exact(15, 11, address::<false>), Err(InvalidVlc)); // MPEG-1 stuffing
    }

    #[test]
    fn mpeg1_stuffing_and_escape_levels() {
        assert_eq!(
            exact((15 << 12) | (15 << 1) | 1, 23, address::<true>),
            Ok(1)
        );
        assert_eq!(
            exact((15 << 12) | (8 << 1) | 1, 23, address::<true>),
            Ok(34)
        );
        assert_eq!(exact(15, 11, address::<true>), Err(Truncated));
        let short = (1 << 14) | (63 << 8);
        for (byte, level) in [(1, 1), (127, 127), (129, -127), (255, -1)] {
            assert_eq!(
                exact(short | byte, 20, first_coefficient::<true>),
                Ok((63, level))
            );
        }
        for (word, level) in [(128, 128), (255, 255), (0x8001, -255), (0x8080, -128)] {
            assert_eq!(
                exact((short << 8) | word, 28, first_coefficient::<true>),
                Ok((63, level))
            );
        }
        for sentinel in [0, 128] {
            assert_eq!(
                exact(short | sentinel, 20, first_coefficient::<true>),
                Err(Truncated)
            );
        }
        for word in [0, 127, 0x8000, 0x8081] {
            assert_eq!(
                exact((short << 8) | word, 28, first_coefficient::<true>),
                Err(InvalidVlc)
            );
        }
        assert!(exact(1, 1, |b| modes(b, 4)).unwrap().intra);
        assert_eq!(exact(0, 1, |b| modes(b, 4)), Err(InvalidVlc));
    }

    #[test]
    fn macroblock_modes_and_unassigned_prefixes() {
        for (coding_type, code, width, flags) in [
            (1, 1, 1, [true, false, false, false]),
            (1, 1, 2, [true, true, false, false]),
            (2, 1, 1, [false, false, true, true]),
            (2, 1, 2, [false, false, false, true]),
            (2, 1, 3, [false, false, true, false]),
            (2, 3, 5, [true, false, false, false]),
            (2, 2, 5, [false, true, true, true]),
            (2, 1, 5, [false, true, false, true]),
            (2, 1, 6, [true, true, false, false]),
        ] {
            let parse = |b: &mut Bits<'_>| modes(b, coding_type);
            let m = exact(code, width, parse).unwrap();
            assert!(!m.backward);
            assert_eq!([m.intra, m.quant, m.forward, m.pattern], flags);
            assert_eq!(exact(code >> 1, width - 1, parse), Err(Truncated));
        }
        assert_eq!(exact(0, 2, |b| modes(b, 1)), Err(InvalidVlc));
        assert_eq!(exact(0, 6, |b| modes(b, 2)), Err(InvalidVlc));
        assert_eq!(
            exact(1, 1, |b| modes(b, 5)),
            Err(DecodeError::InvalidPicture)
        );
    }

    #[test]
    fn b_macroblock_types_consume_only_their_own_prefix() {
        let parse = |b: &mut Bits<'_>| modes(b, 3);
        // Table B.4 column order: quant, forward, backward, pattern, intra.
        for (word, width, flags) in [
            (0b10, 2, [false, true, true, false, false]),
            (0b11, 2, [false, true, true, true, false]),
            (0b010, 3, [false, false, true, false, false]),
            (0b011, 3, [false, false, true, true, false]),
            (0b0010, 4, [false, true, false, false, false]),
            (0b0011, 4, [false, true, false, true, false]),
            (0b00011, 5, [false, false, false, false, true]),
            (0b00010, 5, [true, true, true, true, false]),
            (0b000011, 6, [true, true, false, true, false]),
            (0b000010, 6, [true, false, true, true, false]),
            (0b000001, 6, [true, false, false, false, true]),
        ] {
            let m = exact(word, width, parse).unwrap();
            assert_eq!([m.quant, m.forward, m.backward, m.pattern, m.intra], flags);
            for n in 0..width {
                assert_eq!(exact(word >> (width - n), n, parse), Err(Truncated));
            }
            for suffix in 0..(1 << (6 - width)) {
                let bytes = [((word << (6 - width) | suffix) << 2) as u8];
                let mut bits = Bits::new(&bytes);
                assert_eq!(parse(&mut bits), Ok(m));
                assert_eq!(bits.remaining(), 8 - usize::from(width));
            }
        }
        assert_eq!(exact(0, 6, parse), Err(InvalidVlc));
    }

    #[test]
    fn all_420_patterns_are_nonzero_unique_and_prefix_free() {
        let mut seen = 0u64;
        // (width, lowest code, highest code, pattern at each endpoint).
        for (width, low, high, first, last) in [
            (3, 7, 7, 60, 60),
            (4, 10, 13, 32, 4),
            (5, 8, 19, 62, 12),
            (6, 12, 15, 63, 24),
            (7, 16, 23, 34, 5),
            (8, 4, 31, 58, 7),
            (9, 2, 7, 39, 31),
        ] {
            assert_eq!(exact(low, width, coded_pattern), Ok(first));
            assert_eq!(exact(high, width, coded_pattern), Ok(last));
            for word in low..=high {
                let p = exact(word, width, coded_pattern).unwrap();
                seen |= 1u64 << p;
                assert_eq!(exact(word >> 1, width - 1, coded_pattern), Err(Truncated));
            }
        }
        assert_eq!(seen, !1u64);
        assert_eq!(exact(0, 9, coded_pattern), Err(InvalidVlc));
        assert_eq!(exact(1, 9, coded_pattern), Err(InvalidVlc));
    }

    #[test]
    fn zero_motion_needs_one_real_bit_at_every_alignment() {
        for offset in 0..8 {
            let bytes = [0x80 >> offset];
            let mut bits = Bits {
                data: &bytes,
                pos: offset,
            };
            assert_eq!(motion_component(&mut bits, 9, -17), Ok(-17));
            assert_eq!(bits.pos, offset + 1);
            assert_eq!(motion_component(&mut bits, 9, -17), Err(Truncated));
        }
    }

    #[test]
    fn signed_motion_codes_residuals_and_wrapping() {
        // Table B.10 positive codes. Append residuals and a zero y code.
        let positive = [
            (2, 3),
            (2, 4),
            (2, 5),
            (6, 7),
            (10, 8),
            (8, 8),
            (6, 8),
            (22, 10),
            (20, 10),
            (18, 10),
            (34, 11),
            (32, 11),
            (30, 11),
            (28, 11),
            (26, 11),
            (24, 11),
        ];
        for (index, (prefix, width)) in positive.into_iter().enumerate() {
            for size in 0..=8 {
                let f = 1 << size;
                let limit = 16 * f;
                for sign in [0, 1] {
                    for residual in [0, f - 1] {
                        let word = (((prefix | sign) << size | residual as u32) << 1) | 1;
                        let len = width + size + 1;
                        let d = index as i32 * f + 1 + residual;
                        let delta = if sign == 0 { d } else { -d };
                        let start = if sign == 0 { limit - 1 } else { -limit };
                        let parse = |b: &mut Bits<'_>| motion_vector(b, [size + 1, 9], [start, -7]);
                        if delta == limit {
                            assert_eq!(exact(word, len, parse), Err(InvalidVlc));
                            continue;
                        }
                        let x = (start + delta + limit).rem_euclid(2 * limit) - limit;
                        assert_eq!(exact(word, len, parse), Ok([x, -7]));
                        assert_eq!(exact(word >> 1, len - 1, parse), Err(Truncated));
                        assert_eq!(exact(word >> 2, len - 2, parse), Err(Truncated));
                    }
                }
            }
        }
        // Each component has its own f_code. Bits are 010 1 and 0011 10.
        assert_eq!(
            exact(0b0101_001110, 10, |b| motion_vector(b, [2, 3], [0; 2])),
            Ok([2, -7])
        );
        for f in [0, 10, 15] {
            assert_eq!(
                exact(3, 2, |b| motion_vector(b, [1, f], [0; 2])),
                Err(InvalidVlc)
            );
        }
        assert_eq!(
            exact(8, 11, |b| motion_vector(b, [1; 2], [0; 2])),
            Err(InvalidVlc)
        );
    }

    #[test]
    fn first_inter_coefficient_cannot_be_eob() {
        assert_eq!(exact(0b10, 2, first_coefficient::<false>), Ok((0, 1)));
        assert_eq!(exact(0b11, 2, first_coefficient::<false>), Ok((0, -1)));
        assert_eq!(exact(0b0111, 4, first_coefficient::<false>), Ok((1, -1)));
        assert_eq!(exact(1, 1, first_coefficient::<false>), Err(Truncated));
        let escape = (1 << 18) | (63 << 12);
        assert_eq!(
            exact(escape | 17, 24, first_coefficient::<false>),
            Ok((63, 17))
        );
        assert_eq!(
            exact(escape, 24, first_coefficient::<false>),
            Err(InvalidVlc)
        );
    }

    #[test]
    fn b14_escape_crosses_the_last_bit_of_a_full_window() {
        let mode = super::super::BlockMode {
            pic: crate::video::picture(&[0, 0x17, 0xff, 0xfb, 0x80]).unwrap(),
            intra: false,
            field_dct: false,
            scale: 16,
            pattern: 0x20,
        };
        // At offset 5 the first +1 leaves 57 bits in the window. Two
        // 17-bit codes (+18, -18) leave only 23 bits for a 24-bit escape.
        let pair = (0b10_u128 << 34) | (32 << 17) | 33;
        let escape = (1 << 18) | (58 << 12) | 3;
        let prefix = ((pair << 24) | escape) << 63;
        let decode = |suffix: u128, len: usize| {
            let bytes = (prefix | (suffix << 60)).to_be_bytes();
            let mut bits = Bits {
                data: &bytes[..len],
                pos: 5,
            };
            let mut block = [0; 64];
            let mut dc = 0;
            let mask = mode.coefficients::<false>(&mut bits, true, &mut dc, &mut block);
            (mask, bits.pos, block)
        };
        let (mask, end, block) = decode(0b100, 16); // EOB
        assert_eq!(mask, Ok(1 | (1 << 8) | (1 << 9) | (1 << 63)));
        assert_eq!(end, 67);
        assert_eq!((block[0], block[8], block[9], block[63]), (1, 18, -18, 3));
        let (overrun, end, partial) = decode(0b110, 16); // extra coefficient
        assert_eq!((overrun, end, partial), (Err(InvalidVlc), 68, block));
        let (short, end, partial) = decode(0b100, 8); // incomplete level
        assert_eq!((short, end, partial[63]), (Err(Truncated), 53, 0));
    }

    #[test]
    fn coefficient_mask_uses_row_major_positions_after_scanning() {
        let mut pic = crate::video::picture(&[0, 0x17, 0xff, 0xfb, 0x80]).unwrap();
        for (alternate, first, third) in [(false, 1, 16), (true, 8, 24)] {
            pic.alternate_scan = alternate;
            let decode = |intra, word, len| {
                let mode = super::super::BlockMode {
                    pic,
                    intra,
                    field_dct: false,
                    scale: 16,
                    pattern: 0x20,
                };
                let mut block = [0; 64];
                let mut dc = 0;
                let mask = exact(word, len, |bits| {
                    mode.coefficients::<false>(bits, true, &mut dc, &mut block)
                });
                (mask, block)
            };
            // B.14: 0111, 0110, EOB. Both runs skip one coefficient.
            let (mask, block) = decode(false, 0b0111011010, 10);
            assert_eq!(mask, Ok((1 << first) | (1 << third)));
            assert_eq!((block[0], block[first], block[third]), (0, -1, 1));

            // A coded intra DC of zero still counts. AC starts at scan index 1.
            let (mask, block) = decode(true, 0b10011010, 8);
            assert_eq!(mask, Ok(1 | (1 << first)));
            assert_eq!((block[0], block[first]), (0, 1));

            // Escape to index 63. Only EOB may follow.
            let last = (1 << 18) | (63 << 12) | 3;
            let (mask, block) = decode(false, (last << 2) | 0b10, 26);
            assert_eq!(mask, Ok(1 << 63));
            assert_eq!(block[63], 3);
            assert_eq!(decode(false, (last << 3) | 0b110, 27).0, Err(InvalidVlc));
        }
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

    // Walk the original codes without the generated lookup or zero padding.
    // These windows are too short to contain a complete Escape payload.
    fn read_ac_prefix(
        bits: &mut Bits<'_>,
        alternate: bool,
    ) -> Result<Option<(usize, i32)>, DecodeError> {
        let codes = if alternate { B15 } else { B14 };
        let (width, run, level) = if let Some(&(width, _, run, level)) = codes
            .iter()
            .find(|&&(width, code, _, _)| bits.peek(width) == Ok(code as u32))
        {
            if level == 0 {
                bits.skip(width)?;
                if run == 0 {
                    return Ok(None);
                }
                bits.skip(6)?;
                return Err(Truncated);
            }
            (width, run, level)
        } else {
            // 7..=11 leading zeros, a one, then four suffix bits.
            let mut zeros = 0;
            while bits.peek(zeros + 1)? == 0 {
                zeros += 1;
                if zeros == 12 {
                    return Err(InvalidVlc);
                }
            }
            if zeros < 7 {
                return Err(Truncated);
            }
            let width = zeros + 5;
            let suffix = bits.peek(width)? & 15;
            let (run, level) = LONG[usize::from(zeros - 7)][suffix as usize];
            if codes.iter().any(|&(_, _, r, l)| (r, l) == (run, level)) {
                return Err(InvalidVlc);
            }
            (width, run, level)
        };
        let sign = bits.read(width + 1)? & 1;
        let level = i32::from(level);
        Ok(Some((
            usize::from(run),
            if sign == 0 { level } else { -level },
        )))
    }

    #[test]
    fn all_ac_prefixes_and_truncations_match_the_code_lists() {
        for alternate in [false, true] {
            for len in 0..=17 {
                for word in 0..1u32 << len {
                    let bytes = word.to_be_bytes();
                    let mut expected = Bits {
                        data: &bytes,
                        pos: 32 - len,
                    };
                    let mut actual = Bits { ..expected };
                    let mut first = Bits { ..expected };
                    let reference = read_ac_prefix(&mut expected, alternate);
                    assert_eq!(
                        (ac::<false>(&mut actual, alternate), actual.pos),
                        (reference, expected.pos),
                        "alternate {alternate}, length {len}, word {word:b}"
                    );
                    if !alternate {
                        // Only the two-bit 1s codes differ in first position.
                        let special = len >= 2 && word >> (len - 1) == 1;
                        let (value, end) = if special {
                            let level = if word >> (len - 2) == 2 { 1 } else { -1 };
                            (Ok((0, level)), first.pos + 2)
                        } else {
                            (reference.map(Option::unwrap), expected.pos)
                        };
                        assert_eq!(
                            (first_coefficient::<false>(&mut first), first.pos),
                            (value, end),
                            "first, length {len}, word {word:b}"
                        );
                    }
                }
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
            let parse = |b: &mut Bits<'_>| ac::<false>(b, alt);
            assert_eq!(exact(code << 1, len + 1, parse), Ok(Some((run, level))));
            assert_eq!(
                exact((code << 1) | 1, len + 1, parse),
                Ok(Some((run, -level)))
            );
            for n in 0..=len {
                assert_eq!(exact(code >> (len - n), n, parse), Err(Truncated));
            }
        }
        assert_eq!(exact(2, 2, |b| ac::<false>(b, false)), Ok(None));
        assert_eq!(exact(6, 4, |b| ac::<false>(b, true)), Ok(None));
        assert_eq!(exact(16, 12, |b| ac::<false>(b, true)), Err(InvalidVlc));
        assert_eq!(exact(0, 17, |b| ac::<false>(b, false)), Err(InvalidVlc));
    }

    #[test]
    fn escape_signed_levels_and_unavailable_values() {
        for alternate in [false, true] {
            let parse = |b: &mut Bits<'_>| ac::<false>(b, alternate);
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
