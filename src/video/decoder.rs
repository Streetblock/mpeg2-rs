//! Non-scalable H.262 I/P/B picture reconstruction (sections 6.2 and 7.1–7.6).
use super::{AccessUnit, Parser, Picture, Sequence, Step, slice, start_code};
use alloc::vec::Vec;
use core::fmt;

mod display;
pub use display::DisplayDecoder;
mod motion;
mod transform;
mod vlc;

/// Why the decoder could not produce a complete picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    /// P- or B-picture passed to the intra-only decoder.
    NotIntra,
    /// Inter prediction needs a complete, compatible reference frame.
    MissingReference,
    /// Unsupported dimensions, chroma format or field prediction mode.
    Unsupported,
    /// Missing sequence or malformed headers, or more than one input picture.
    InvalidPicture,
    /// End of a slice or matrix before all required bits were available.
    Truncated,
    /// Reserved code or invalid coefficient.
    InvalidVlc,
    /// The slice layout is incomplete, overlaps or has an illegal skip.
    Coverage,
    /// A frame buffer could not be reserved.
    Allocation,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotIntra => "picture type is not enabled for this decoder",
            Self::MissingReference => "missing MPEG-2 reference frame",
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
#[derive(Default)]
pub struct IntraDecoder(Decoder);

impl IntraDecoder {
    /// Creates an empty decoder. The first supported I-picture allocates storage.
    pub fn new() -> Self {
        Self::default()
    }

    /// Discards sequence state and matrices. Keeps the allocation for reuse.
    pub fn reset(&mut self) {
        self.0.reset();
    }

    /// Decode exactly one framed I-picture. P and B pictures still update
    /// sequence state but return [`DecodeError::NotIntra`].
    pub fn decode(&mut self, data: &[u8]) -> Result<Frame<'_>, DecodeError> {
        let info = self.0.reconstruct(data, true)?;
        Ok(info.frame(&self.0.latest))
    }
}

/// Decode MPEG-2 4:2:0 I-, P- and B-frame pictures up to 720 × 576.
///
/// Supply complete access units in coded order, starting with a sequence
/// header. Output borrows the current picture in **coded order**. For
/// playback use [`DisplayDecoder`] instead. Two reference buffers rotate on
/// successful I/P pictures. B-pictures use a separate buffer on demand.
/// Field pictures, field prediction and dual prime are unsupported.
///
/// ```
/// use mpeg2::video::{DecodeError, Decoder, Parser, Step};
/// # fn read(stream: &[u8]) -> Result<(), DecodeError> {
/// let mut parser = Parser::new();
/// let mut decoder = Decoder::new();
/// let mut rest = stream;
/// while !rest.is_empty() {
///     let Step::Picture(unit) = parser.parse(rest, true) else {
///         return Err(DecodeError::InvalidPicture);
///     };
///     let (coded, tail) = rest.split_at(unit.size);
///     let frame = decoder.decode(coded)?;
///     assert_eq!(frame.y.height(), frame.y.rows().count());
///     rest = tail;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Default)]
pub struct Decoder {
    parser: Parser,
    matrices: Matrices,
    latest: Vec<u8>,
    previous: Vec<u8>,
    b_pixels: Vec<u8>,
    reference: Option<Sequence>,
    have_previous: bool,
}

impl Decoder {
    /// Creates an empty decoder. Picture storage is allocated on demand.
    pub fn new() -> Self {
        Self::default()
    }

    /// Discards all prediction and header state, retaining buffer capacity.
    /// Call after seeking or switching inputs, then supply a sequence header.
    pub fn reset(&mut self) {
        self.parser.reset();
        self.matrices = Matrices::default();
        self.discard_reference();
    }

    /// Invalidate prediction after a lost reference, retaining valid headers.
    /// An independent picture is needed before inter prediction can resume.
    pub fn discard_reference(&mut self) {
        self.reference = None;
        self.have_previous = false;
    }

    /// Decode one complete access unit. A damaged reference picture never
    /// becomes available to subsequent predictions. A malformed header
    /// requires a new sequence header. No partial image is returned.
    pub fn decode(&mut self, data: &[u8]) -> Result<Frame<'_>, DecodeError> {
        let info = self.reconstruct(data, false)?;
        let pixels = if info.picture.coding_type == 3 {
            &self.b_pixels
        } else {
            &self.latest
        };
        Ok(info.frame(pixels))
    }

    fn reconstruct(&mut self, data: &[u8], intra_only: bool) -> Result<PictureInfo, DecodeError> {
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
        let mut sections = Sections(data).peekable();
        while let Some(&(code, body)) = sections.peek() {
            if (1..=0xaf).contains(&code) {
                break;
            }
            if let Err(e) = self.matrices.update(code, body) {
                self.reset();
                return Err(e);
            }
            sections.next();
        }
        // A group must start with an I-frame. Even without a group a
        // sequence header cannot introduce a B-frame (§§6.1.1.6–7).
        let is_b = pic.coding_type == 3;
        if (unit.gop.is_some() && pic.coding_type != 1)
            || (is_b && data.starts_with(&[0, 0, 1, 0xb3]))
        {
            self.discard_reference();
            return Err(DecodeError::InvalidPicture);
        }
        let ended = data.ends_with(&[0, 0, 1, 0xb7]);
        let have_latest = self.reference == Some(seq);
        let have_previous = have_latest && self.have_previous;
        // A failed reference cannot feed later predictions. A failed
        // B-picture, however, cannot poison the two completed references.
        if !is_b || ended {
            self.discard_reference();
        }
        if intra_only && pic.coding_type != 1 {
            return Err(DecodeError::NotIntra);
        }
        if pic.picture_structure != 3 {
            return Err(DecodeError::Unsupported);
        }
        if is_b && seq.low_delay {
            return Err(DecodeError::InvalidPicture);
        }
        let columns = usize::from(seq.width).div_ceil(16);
        let height = usize::from(seq.height);
        let rows = if seq.progressive_sequence {
            height.div_ceil(16)
        } else {
            2 * height.div_ceil(32)
        };
        // At most 45 × 36 macroblocks of 384 bytes per buffer. Decode an
        // anchor into the *older* slot. Rotate only on success, so pending
        // display of the newest picture survives errors and format changes.
        let luma = columns * rows * 256;
        let (target, references) = if intra_only {
            (&mut self.latest, [None, None])
        } else if is_b {
            if !have_latest {
                return Err(DecodeError::MissingReference);
            }
            (
                &mut self.b_pixels,
                [
                    have_previous.then(|| planes(&self.previous)),
                    Some(planes(&self.latest)),
                ],
            )
        } else {
            (
                &mut self.previous,
                [
                    (pic.coding_type == 2 && have_latest).then(|| planes(&self.latest)),
                    None,
                ],
            )
        };
        let bytes = luma + luma / 2;
        target
            .try_reserve_exact(bytes.saturating_sub(target.len()))
            .map_err(|_| DecodeError::Allocation)?;
        target.resize(bytes, 0);
        let (y, chroma) = target.split_at_mut(luma);
        let (cb, cr) = chroma.split_at_mut(luma / 4);
        let mut surface = Surface {
            planes: [y, cb, cr],
            references,
            matrices: &self.matrices,
            columns,
            next: 0,
        };
        for (code, body) in sections {
            match code {
                1..=0xaf => surface.decode_slice(unit, code, body)?,
                0xb7 => break,
                _ => return Err(DecodeError::InvalidPicture),
            }
        }
        if surface.next != columns * rows {
            return Err(DecodeError::Coverage);
        }
        if !intra_only && !is_b {
            core::mem::swap(&mut self.latest, &mut self.previous);
            if !ended {
                // In an open GOP, leading B-pictures can still need the
                // preceding group's final reference. A cut or closed group
                // forbids using it, but backward-only prediction is valid
                // from the new I-picture (§6.3.8).
                self.have_previous =
                    have_latest && !unit.gop.is_some_and(|g| g.closed || g.broken_link);
                self.reference = Some(seq);
            }
        }
        Ok(PictureInfo {
            sequence: seq,
            picture: pic,
        })
    }
}

// Storage layout for the 4:2:0 frames allocated above, including padding.
fn planes(pixels: &[u8]) -> [&[u8]; 3] {
    let chroma_size = pixels.len() / 6;
    let (y, chroma) = pixels.split_at(4 * chroma_size);
    let (cb, cr) = chroma.split_at(chroma_size);
    [y, cb, cr]
}

struct PictureInfo {
    sequence: Sequence,
    picture: Picture,
}

impl PictureInfo {
    fn frame(self, pixels: &[u8]) -> Frame<'_> {
        let width = usize::from(self.sequence.width);
        let height = usize::from(self.sequence.height);
        let stride = width.next_multiple_of(16);
        let [y, cb, cr] = planes(pixels);
        let chroma = |data| Plane {
            data,
            stride: stride / 2,
            width: width / 2,
            height: height / 2,
        };
        Frame {
            sequence: self.sequence,
            picture: self.picture,
            y: Plane {
                data: y,
                stride,
                width,
                height,
            },
            cb: chroma(cb),
            cr: chroma(cr),
        }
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
struct Matrices {
    intra: [u8; 64],
    inter: [u8; 64],
}

impl Default for Matrices {
    fn default() -> Self {
        Self {
            intra: transform::DEFAULT_INTRA,
            inter: [16; 64],
        }
    }
}

impl Matrices {
    fn update(&mut self, code: u8, body: &[u8]) -> Result<(), DecodeError> {
        let mut bits = Bits::new(body);
        match code {
            0xb3 => {
                *self = Self::default();
                bits.pos = 62;
            }
            0xb5 if body.first().is_some_and(|b| b >> 4 == 3) => bits.pos = 4,
            _ => return Ok(()),
        }
        for (matrix, intra) in [(&mut self.intra, true), (&mut self.inter, false)] {
            if bits.read(1)? != 0 {
                for pos in transform::ZIGZAG {
                    let value = bits.read(8)? as u8;
                    if value == 0 || (intra && pos == 0 && value != 8) {
                        return Err(DecodeError::InvalidPicture);
                    }
                    matrix[pos] = value;
                }
            }
        }
        // Both chroma load flags must be zero in 4:2:0 sequences.
        if code == 0xb5 && (bits.read(2)? != 0 || !bits.at_padding()) {
            return Err(DecodeError::InvalidPicture);
        }
        Ok(())
    }
}

struct Surface<'a> {
    planes: [&'a mut [u8]; 3],
    references: [Option<[&'a [u8]; 3]>; 2],
    matrices: &'a Matrices,
    columns: usize,
    next: usize,
}

impl Surface<'_> {
    fn predict(
        &mut self,
        column: usize,
        row: usize,
        vectors: [[i32; 2]; 2],
        directions: [bool; 2],
    ) -> Result<(), DecodeError> {
        // The second prediction is averaged with the first only after
        // each has undergone its own half-pel rounding (§7.6.7.1).
        for (i, active) in directions.into_iter().enumerate() {
            if !active {
                continue;
            }
            let reference = self.references[i].ok_or(DecodeError::MissingReference)?;
            let average = i == 1 && directions[0];
            let vector = vectors[i];
            motion::predict::<16>(
                self.planes[0],
                reference[0],
                self.columns,
                column,
                row,
                vector,
                average,
            )?;
            // 4:2:0 chroma vectors truncate toward zero before splitting
            // into integer and half-sample offsets (§7.6.3.7).
            let chroma = vector.map(|v| v / 2);
            for (dst, src) in self.planes[1..].iter_mut().zip(&reference[1..]) {
                motion::predict::<8>(dst, src, self.columns, column, row, chroma, average)?;
            }
        }
        Ok(())
    }

    fn decode_slice(&mut self, unit: AccessUnit, code: u8, body: &[u8]) -> Result<(), DecodeError> {
        let pic = unit.picture;
        let is_p = pic.coding_type == 2;
        let header = slice(code, body, &unit.sequence).map_err(|_| DecodeError::InvalidPicture)?;
        let mut bits = Bits {
            data: body,
            pos: header.header_bits,
        };
        let row = usize::from(header.vertical_position) - 1;
        let mut scale = transform::quantiser_scale(header.quantiser_scale_code, pic.q_scale_type);
        let initial_dc = [128i32 << pic.intra_dc_precision; 3];
        let mut dc = initial_dc;
        let mut vectors = [[0; 2]; 2];
        let mut column = vlc::address(&mut bits)? - 1;
        // The first increment locates this slice, never a run of skipped
        // macroblocks. Slices must exactly cover each row (§6.1.2).
        if column >= self.columns || row * self.columns + column != self.next {
            return Err(DecodeError::Coverage);
        }
        loop {
            let modes = vlc::modes(&mut bits, pic.coding_type)?;
            if header.intra_slice && !modes.intra {
                return Err(DecodeError::InvalidPicture);
            }
            if (modes.forward || modes.backward) && !pic.frame_pred_frame_dct {
                match bits.read(2)? {
                    2 => {} // frame_motion_type = frame-based
                    0 => return Err(DecodeError::InvalidPicture),
                    _ => return Err(DecodeError::Unsupported),
                }
            }
            let field_dct =
                !pic.frame_pred_frame_dct && (modes.intra || modes.pattern) && bits.read(1)? != 0;
            if modes.quant {
                let q = bits.read(5)? as u8;
                if q == 0 {
                    return Err(DecodeError::InvalidVlc);
                }
                scale = transform::quantiser_scale(q, pic.q_scale_type);
            }
            let conceal = modes.intra && pic.concealment_motion_vectors;
            // §7.6.3.4. Unused directions in a B macroblock keep their
            // predictors. Intra without concealment resets both. P without
            // forward motion implies a zero vector.
            if (modes.intra && !conceal) || (is_p && !modes.forward && !modes.intra) {
                vectors = [[0; 2]; 2];
            }
            if modes.forward || conceal {
                vectors[0] = vlc::motion_vector(&mut bits, pic.f_code[0], vectors[0])?;
            }
            if modes.backward {
                vectors[1] = vlc::motion_vector(&mut bits, pic.f_code[1], vectors[1])?;
            }
            if conceal && bits.read(1)? != 1 {
                return Err(DecodeError::InvalidPicture);
            }
            let directions = [is_p || modes.forward, modes.backward];
            let pattern = if modes.intra {
                0x3f
            } else {
                dc = initial_dc;
                self.predict(column, row, vectors, directions)?;
                if modes.pattern {
                    vlc::coded_pattern(&mut bits)?
                } else {
                    0
                }
            };
            if pattern != 0 {
                let block = BlockMode {
                    pic,
                    intra: modes.intra,
                    field_dct,
                    scale,
                    pattern,
                };
                self.blocks(&mut bits, block, &mut dc, column, row)?;
            }
            self.next += 1;
            column += 1;
            if bits.at_padding() {
                return Ok(());
            }
            if column >= self.columns {
                return Err(DecodeError::Coverage);
            }
            let skipped = vlc::address(&mut bits)? - 1;
            if skipped != 0 {
                if pic.coding_type == 1
                    || (!is_p && modes.intra)
                    || header.intra_slice
                    || skipped >= self.columns - column
                {
                    return Err(DecodeError::Coverage);
                }
                // §§7.6.6.2 and 7.6.6.4. Skipped P macroblocks use zero
                // motion. In B-pictures repeat the previous directions
                // and predictors. Neither carries residual data.
                if is_p {
                    vectors = [[0; 2]; 2];
                }
                dc = initial_dc;
                for _ in 0..skipped {
                    self.predict(column, row, vectors, directions)?;
                    self.next += 1;
                    column += 1;
                }
            }
        }
    }

    fn blocks(
        &mut self,
        bits: &mut Bits<'_>,
        mode: BlockMode,
        dc: &mut [i32; 3],
        column: usize,
        row: usize,
    ) -> Result<(), DecodeError> {
        // H.262 §6.2.6. Four luma blocks, then one per chroma plane.
        for (index, component) in [0, 0, 0, 0, 1, 2].into_iter().enumerate() {
            if mode.pattern & (0x20 >> index) == 0 {
                continue;
            }
            let luma = component == 0;
            let span = if luma { 16 } else { 8 };
            let stride = self.columns * span;
            let x = column * span + if luma { 8 * (index % 2) } else { 0 };
            // Figures 6-13 and 6-14. Field DCT interleaves luma only.
            let (dy, step) = match (luma, mode.field_dct) {
                (true, true) => (index / 2, 2),
                (true, false) => (8 * (index / 2), 1),
                (false, _) => (0, 1),
            };
            let plane = &mut self.planes[component][(row * span + dy) * stride + x..];
            let mut block = [0i32; 64];
            mode.coefficients(bits, luma, &mut dc[component], &mut block)?;
            let pitch = stride * step;
            if mode.intra {
                let samples = transform::reconstruct(
                    &mut block,
                    &self.matrices.intra,
                    mode.scale,
                    mode.pic.intra_dc_precision,
                );
                for (line, samples) in samples.as_chunks::<8>().0.iter().enumerate() {
                    let start = line * pitch;
                    plane[start..start + 8].copy_from_slice(samples);
                }
            } else {
                let diff = transform::residual(&mut block, &self.matrices.inter, mode.scale);
                for (line, residual) in diff.as_chunks::<8>().0.iter().enumerate() {
                    let start = line * pitch;
                    for (dst, &d) in plane[start..start + 8].iter_mut().zip(residual) {
                        *dst = (i16::from(*dst) + d).clamp(0, 255) as u8;
                    }
                }
            }
        }
        Ok(())
    }
}

struct BlockMode {
    pic: Picture,
    intra: bool,
    field_dct: bool,
    scale: i32,
    pattern: u8,
}

impl BlockMode {
    fn coefficients(
        &self,
        bits: &mut Bits<'_>,
        luma: bool,
        predictor: &mut i32,
        block: &mut [i32; 64],
    ) -> Result<(), DecodeError> {
        let scan = if self.pic.alternate_scan {
            &transform::ALTERNATE
        } else {
            &transform::ZIGZAG
        };
        let mut pos = 0;
        if self.intra {
            *predictor += vlc::dc(bits, luma)?;
            if !(0..(256 << self.pic.intra_dc_precision)).contains(predictor) {
                return Err(DecodeError::InvalidVlc);
            }
            block[0] = *predictor;
        } else {
            let (run, level) = vlc::first_coefficient(bits)?;
            pos = run;
            block[scan[pos]] = level; // Six-bit escape run, at most 63.
        }
        while let Some((run, level)) = vlc::ac(bits, self.intra && self.pic.intra_vlc_format)? {
            pos += run + 1;
            let &index = scan.get(pos).ok_or(DecodeError::InvalidVlc)?;
            block[index] = level;
        }
        Ok(())
    }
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
