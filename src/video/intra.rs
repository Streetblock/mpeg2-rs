//! Non-scalable H.262 I-picture reconstruction (sections 6.2 and 7.1–7.5).
use super::{AccessUnit, Parser, Picture, Sequence, Step, slice, start_code};
use alloc::vec::Vec;
use core::fmt;

mod transform;
mod vlc;

/// Why the decoder could not produce a complete picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    /// A valid P or B picture needs inter-picture prediction.
    NotIntra,
    /// Unsupported dimensions, chroma format or separate field picture.
    Unsupported,
    /// Missing sequence or malformed headers, or more than one input picture.
    InvalidPicture,
    /// End of a slice or matrix before all required bits were available.
    Truncated,
    /// Reserved code or invalid coefficient.
    InvalidVlc,
    /// The slice layout is incomplete, overlaps, or skips macroblocks.
    Coverage,
    /// A frame buffer could not be reserved.
    Allocation,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotIntra => "picture requires inter prediction",
            Self::Unsupported => "unsupported MPEG-2 picture format",
            Self::InvalidPicture => "invalid MPEG-2 picture or sequence",
            Self::Truncated => "truncated MPEG-2 data",
            Self::InvalidVlc => "invalid MPEG-2 code or coefficient",
            Self::Coverage => "incomplete or overlapping macroblocks",
            Self::Allocation => "could not reserve a picture buffer",
        })
    }
}

impl core::error::Error for DecodeError {}

/// One borrowed 8-bit plane. The backing buffer includes macroblock padding.
#[derive(Clone, Copy, Debug)]
pub struct Plane<'a> {
    data: &'a [u8],
    stride: usize,
    width: usize,
    height: usize,
}

impl<'a> Plane<'a> {
    /// Complete plane in row order, including padding.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }
    /// Distance between successive row starts in bytes.
    pub fn stride(&self) -> usize {
        self.stride
    }
    /// Visible samples per row.
    pub fn width(&self) -> usize {
        self.width
    }
    /// Number of visible rows.
    pub fn height(&self) -> usize {
        self.height
    }

    /// Visible rows without horizontal or vertical padding.
    pub fn rows(&self) -> impl Iterator<Item = &'a [u8]> {
        self.data
            .chunks_exact(self.stride)
            .take(self.height)
            .map(|row| &row[..self.width])
    }
}

/// A decoded planar 4:2:0 image in display orientation.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// In-band format of this image.
    pub sequence: Sequence,
    /// Picture flags including display order and field repetition.
    pub picture: Picture,
    /// Full-resolution luma.
    pub y: Plane<'a>,
    /// Half-resolution blue difference samples.
    pub cb: Plane<'a>,
    /// Half-resolution red difference samples.
    pub cr: Plane<'a>,
}

/// Reconstruct MPEG-2 4:2:0 intra frame pictures up to 720 × 576.
///
/// The decoder reuses one padded picture buffer. Pass one complete coded
/// picture per call, including its leading headers. Feed P and B pictures
/// too, so any sequence and matrix updates take effect. After a seek call
/// [`Self::reset`] and resume with an in-band sequence header.
///
/// ```
/// use mpeg2::video::IntraDecoder;
/// // One constant 16 × 16 picture with an in-band sequence header.
/// let coded = [
///     0,0,1,0xb3, 1,0,16,0x13,9,0xc4,0x23,0x80,
///     0,0,1,0xb5, 0x14,0x8a,0,1,0,0,
///     0,0,1,0, 0,0x0f,0xff,0xf8,
///     0,0,1,0xb5, 0x8f,0xff,0xf3,0x41,0x80,
///     0,0,1,1, 0x13,0x34,0xa5,0x2a,0xa2,
/// ];
/// let mut decoder = IntraDecoder::new();
/// let image = decoder.decode(&coded)?;
/// assert_eq!(image.y.rows().next().unwrap(), [129; 16]);
/// # Ok::<(), mpeg2::video::DecodeError>(())
/// ```
pub struct IntraDecoder {
    parser: Parser,
    matrix: [u8; 64],
    pixels: Vec<u8>,
}

impl Default for IntraDecoder {
    fn default() -> Self {
        Self {
            parser: Parser::new(),
            matrix: transform::DEFAULT_INTRA,
            pixels: Vec::new(),
        }
    }
}

impl IntraDecoder {
    /// Creates an empty decoder. The first supported I-picture allocates storage.
    pub fn new() -> Self {
        Self::default()
    }

    /// Discards sequence state and matrices. Keeps the allocation for reuse.
    pub fn reset(&mut self) {
        self.parser.reset();
        self.matrix = transform::DEFAULT_INTRA;
    }

    /// Decode exactly one framed picture. An error never exposes a partial image.
    /// After malformed headers a fresh sequence is required. Invalid slice
    /// data can be followed by an independent I-picture in the same sequence.
    pub fn decode(&mut self, data: &[u8]) -> Result<Frame<'_>, DecodeError> {
        let unit = match self.parser.parse(data, true) {
            Step::Picture(u) if u.size == data.len() => u,
            _ => {
                self.reset();
                return Err(DecodeError::InvalidPicture);
            }
        };
        let seq = unit.sequence;
        let pic = unit.picture;
        if seq.width > 720
            || seq.height > 576
            || seq.chroma_format != 1
            || seq.width % 2 != 0
            || seq.height % 2 != 0
        {
            self.reset();
            return Err(DecodeError::Unsupported);
        }
        let mut sections = Sections(data);
        let mut matrix = self.matrix;
        let first = loop {
            let Some((code, body)) = sections.next() else {
                return Err(DecodeError::InvalidPicture);
            };
            if (1..=0xaf).contains(&code) {
                break (code, body);
            }
            if let Err(e) = update_matrix(&mut matrix, code, body) {
                self.reset();
                return Err(e);
            }
        };
        self.matrix = matrix;
        if pic.coding_type != 1 {
            return Err(DecodeError::NotIntra);
        }
        if pic.picture_structure != 3 {
            return Err(DecodeError::Unsupported);
        }
        let width = usize::from(seq.width);
        let height = usize::from(seq.height);
        let columns = width.div_ceil(16);
        let rows = if seq.progressive_sequence {
            height.div_ceil(16)
        } else {
            2 * height.div_ceil(32)
        };
        // Bounds checked above. At most 45 × 36 macroblocks of 384 bytes.
        let luma = columns * rows * 256;
        let bytes = luma + luma / 2;
        self.pixels
            .try_reserve_exact(bytes.saturating_sub(self.pixels.len()))
            .map_err(|_| DecodeError::Allocation)?;
        self.pixels.resize(bytes, 0);
        let (y, chroma) = self.pixels.split_at_mut(luma);
        let (cb, cr) = chroma.split_at_mut(luma / 4);
        let mut surface = Surface {
            planes: [y, cb, cr],
            columns,
            next: 0,
        };
        for (code, body) in core::iter::once(first).chain(sections) {
            match code {
                1..=0xaf => surface.decode_slice(unit, code, body, &matrix)?,
                0xb7 => break,
                _ => return Err(DecodeError::InvalidPicture),
            }
        }
        if surface.next != columns * rows {
            return Err(DecodeError::Coverage);
        }
        let [y, cb, cr] = surface.planes;
        Ok(Frame {
            sequence: seq,
            picture: pic,
            y: Plane {
                data: y,
                stride: columns * 16,
                width,
                height,
            },
            cb: Plane {
                data: cb,
                stride: columns * 8,
                width: width / 2,
                height: height / 2,
            },
            cr: Plane {
                data: cr,
                stride: columns * 8,
                width: width / 2,
                height: height / 2,
            },
        })
    }
}

// Input has already passed framing. Never interpret start code bytes as VLCs.
struct Sections<'a>(&'a [u8]);

impl<'a> Iterator for Sections<'a> {
    type Item = (u8, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let (&code, rest) = self.0.strip_prefix(&[0, 0, 1])?.split_first()?;
        let n = start_code(rest).map_or(rest.len(), |(i, _)| i);
        let (body, next) = rest.split_at(n);
        self.0 = next;
        Some((code, body))
    }
}

// H.262 §§6.2.2.1, 6.3.11 and 7.3.1. Matrix downloads use the normal
// zigzag scan even for pictures coded in alternate scan order.
fn update_matrix(matrix: &mut [u8; 64], code: u8, body: &[u8]) -> Result<(), DecodeError> {
    let mut bits = Bits::new(body);
    match code {
        0xb3 => {
            *matrix = transform::DEFAULT_INTRA;
            bits.pos = 62;
        }
        0xb5 if body.first().is_some_and(|b| b >> 4 == 3) => bits.pos = 4,
        _ => return Ok(()),
    }
    if bits.read(1)? != 0 {
        for pos in transform::ZIGZAG {
            let value = bits.read(8)? as u8;
            if value == 0 || (pos == 0 && value != 8) {
                return Err(DecodeError::InvalidPicture);
            }
            matrix[pos] = value;
        }
    }
    if code == 0xb5 {
        // Non-intra matrices do not affect I pictures. Both chroma load
        // flags must be zero in 4:2:0 sequences.
        if bits.read(1)? != 0 {
            for _ in 0..64 {
                if bits.read(8)? == 0 {
                    return Err(DecodeError::InvalidPicture);
                }
            }
        }
        if bits.read(2)? != 0 || !bits.at_padding() {
            return Err(DecodeError::InvalidPicture);
        }
    }
    Ok(())
}

struct Surface<'a> {
    planes: [&'a mut [u8]; 3],
    columns: usize,
    next: usize,
}

impl Surface<'_> {
    fn decode_slice(
        &mut self,
        unit: AccessUnit,
        code: u8,
        body: &[u8],
        matrix: &[u8; 64],
    ) -> Result<(), DecodeError> {
        let pic = unit.picture;
        let header = slice(code, body, &unit.sequence).map_err(|_| DecodeError::InvalidPicture)?;
        let mut bits = Bits {
            data: body,
            pos: header.header_bits,
        };
        let row = usize::from(header.vertical_position) - 1;
        let mut scale = transform::quantiser_scale(header.quantiser_scale_code, pic.q_scale_type);
        let mut predictors = [128i32 << pic.intra_dc_precision; 3];
        let mut column = vlc::address(&mut bits)? - 1;
        // I-pictures must cover every macroblock exactly once in raster
        // order. A new slice may start part way along a row (§6.3.17).
        if column >= self.columns || row * self.columns + column != self.next {
            return Err(DecodeError::Coverage);
        }
        loop {
            let quant = vlc::macroblock_quant(&mut bits)?;
            let field_dct = !pic.frame_pred_frame_dct && bits.read(1)? != 0;
            if quant {
                let q = bits.read(5)? as u8;
                if q == 0 {
                    return Err(DecodeError::InvalidVlc);
                }
                scale = transform::quantiser_scale(q, pic.q_scale_type);
            }
            if pic.concealment_motion_vectors {
                vlc::concealment_vector(&mut bits, pic.f_code[0])?;
            }
            // H.262 §6.2.6. Four luma blocks, then one per chroma plane.
            for (index, component) in [0, 0, 0, 0, 1, 2].into_iter().enumerate() {
                let luma = component == 0;
                let block = decode_block(
                    &mut bits,
                    pic,
                    luma,
                    &mut predictors[component],
                    matrix,
                    scale,
                )?;
                let span = if luma { 16 } else { 8 };
                let stride = self.columns * span;
                let x = column * span + if luma { 8 * (index % 2) } else { 0 };
                // H.262 Figures 6-13 and 6-14. Field DCT interleaves the
                // two luma block rows. The single 4:2:0 chroma block stays intact.
                let (dy, step) = match (luma, field_dct) {
                    (true, true) => (index / 2, 2),
                    (true, false) => (8 * (index / 2), 1),
                    (false, _) => (0, 1),
                };
                let y = row * span + dy;
                let plane = &mut self.planes[component];
                for (line, samples) in block.as_chunks::<8>().0.iter().enumerate() {
                    let start = (y + line * step) * stride + x;
                    plane[start..start + 8].copy_from_slice(samples);
                }
            }
            self.next += 1;
            column += 1;
            if bits.at_padding() {
                return Ok(());
            }
            if column >= self.columns || vlc::address(&mut bits)? != 1 {
                return Err(DecodeError::Coverage);
            }
        }
    }
}

fn decode_block(
    bits: &mut Bits<'_>,
    pic: Picture,
    luma: bool,
    predictor: &mut i32,
    matrix: &[u8; 64],
    scale: i32,
) -> Result<[u8; 64], DecodeError> {
    *predictor += vlc::dc(bits, luma)?;
    if !(0..(256 << pic.intra_dc_precision)).contains(predictor) {
        return Err(DecodeError::InvalidVlc);
    }
    let scan = if pic.alternate_scan {
        &transform::ALTERNATE
    } else {
        &transform::ZIGZAG
    };
    let mut block = [0i32; 64];
    block[0] = *predictor;
    let mut pos = 0;
    while let Some((run, level)) = vlc::ac(bits, pic.intra_vlc_format)? {
        pos += run + 1;
        let &index = scan.get(pos).ok_or(DecodeError::InvalidVlc)?;
        block[index] = level;
    }
    Ok(transform::reconstruct(
        &mut block,
        matrix,
        scale,
        pic.intra_dc_precision,
    ))
}

// Slice-local MSB-first lookahead for VLCs. The framing limit bounds all
// positions, including on 32-bit targets. Lookahead never crosses a slice.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.pos)
    }
    #[inline]
    fn peek(&self, n: u8) -> Result<u32, DecodeError> {
        debug_assert!((1..=24).contains(&n));
        if self.remaining() < usize::from(n) {
            return Err(DecodeError::Truncated);
        }
        let rest = &self.data[self.pos / 8..];
        let word = match rest.first_chunk::<4>() {
            Some(bytes) => u32::from_be_bytes(*bytes),
            None => {
                let mut bytes = [0; 4];
                bytes[..rest.len()].copy_from_slice(rest);
                u32::from_be_bytes(bytes)
            }
        };
        Ok((word << (self.pos % 8)) >> (32 - n))
    }
    #[inline]
    fn skip(&mut self, n: u8) -> Result<(), DecodeError> {
        if self.remaining() < usize::from(n) {
            return Err(DecodeError::Truncated);
        }
        self.pos += usize::from(n);
        Ok(())
    }
    #[inline]
    fn read(&mut self, n: u8) -> Result<u32, DecodeError> {
        let value = self.peek(n)?;
        self.pos += usize::from(n);
        Ok(value)
    }
    fn at_padding(&self) -> bool {
        let mut tail = &self.data[self.pos / 8..];
        let shift = self.pos % 8;
        if shift != 0 {
            if tail[0] << shift != 0 {
                return false;
            }
            tail = &tail[1..];
        }
        tail.iter().all(|&b| b == 0)
    }
}
