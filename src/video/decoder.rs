//! Non-scalable H.262 and MPEG-1 picture reconstruction (H.262 §§6.2, 7.1–7.6, D.9).
use super::{AccessUnit, Parser, Picture, Sequence, Step, slice, start_code, syntax::mpeg1_slice};
use alloc::vec::Vec;
use core::fmt;

mod counts;
pub use counts::{MacroblockBits, PredictionCounts, PredictionPosition};
mod display;
pub use display::DisplayDecoder;
mod motion;
mod refresh;
#[cfg(test)]
mod static_check;
mod transform;
mod vectors;
mod vlc;

use vectors::{Prediction, Predictors};

/// Why the decoder could not produce a complete picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    /// P- or B-picture passed to the intra-only decoder.
    NotIntra,
    /// Unsupported dimensions or chroma format.
    Unsupported,
    /// Missing sequence, malformed headers, a coded picture exceeding
    /// [the parser limit](super::MAX_PICTURE_BYTES) or more than one input frame.
    InvalidPicture,
    /// End of a slice or matrix before all required bits were available.
    Truncated,
    /// Reserved code or invalid coefficient.
    InvalidVlc,
    /// The slice layout is incomplete, overlaps or has an illegal skip.
    Coverage,
    /// A picture buffer or the optional prediction count grid could not be reserved.
    Allocation,
    /// Some samples still depend on a missing reference. Keep feeding pictures
    /// in coded order so that gradual MPEG-2 intra refresh can finish.
    MissingReference,
    /// A valid first field was retained. Supply its partner to finish the frame.
    NeedSecondField,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotIntra => "picture type is not enabled for this decoder",
            Self::MissingReference => "missing video reference frame",
            Self::NeedSecondField => "waiting for the second MPEG-2 field",
            Self::Unsupported => "unsupported video picture format",
            Self::InvalidPicture => "invalid video picture or sequence",
            Self::Truncated => "truncated video data",
            Self::InvalidVlc => "invalid video code or coefficient",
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
    /// Picture flags including display order and field repetition. A pair
    /// reports the first field's coding parameters, with `picture_structure`
    /// set to 3 and `top_field_first` derived from the order of the fields.
    pub picture: Picture,
    /// Full-resolution luma.
    pub y: Plane<'a>,
    /// Half-resolution blue difference samples.
    pub cb: Plane<'a>,
    /// Half-resolution red difference samples.
    pub cr: Plane<'a>,
}

/// Reconstruct 4:2:0 intra pictures, including MPEG-1 DC-only pictures.
///
/// The decoder reuses one padded picture buffer. Pass a coded picture or
/// a field pair with its leading headers on each call. Feed P and B pictures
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

    /// Keep reserved MPEG-2 aspect codes as unknown, as in
    /// [`Parser::allow_reserved_aspect_ratio`]. This survives a reset.
    #[must_use]
    pub fn allow_reserved_aspect_ratio(self) -> Self {
        Self(self.0.allow_reserved_aspect_ratio())
    }

    /// Discards sequence state and matrices. Keeps the allocation for reuse.
    pub fn reset(&mut self) {
        self.0.reset();
    }

    /// Reconstruct one I- or D-picture. Returns [`DecodeError::NeedSecondField`]
    /// after a first I-field. Use [`Self::push`] to handle field pairs.
    pub fn decode(&mut self, data: &[u8]) -> Result<Frame<'_>, DecodeError> {
        self.push(data)?.ok_or(DecodeError::NeedSecondField)
    }

    /// Feed one picture or one field pair. Separate I-fields yield one
    /// frame on the second call. P and B pictures update headers but return
    /// [`DecodeError::NotIntra`]. Use [`Decoder`] for I/P pairs.
    pub fn push(&mut self, data: &[u8]) -> Result<Option<Frame<'_>>, DecodeError> {
        let info = self.0.reconstruct(data, true)?;
        Ok(info.map(|info| info.frame(&self.0.latest)))
    }
}

/// Decode MPEG-2 4:2:0 I/P/B pictures up to 720 × 576 and MPEG-1
/// I/P/B or D-only streams up to 768 × 576. Dimensions must be even.
///
/// Supply complete access units in coded order, starting with a sequence
/// header. Output borrows the current picture in **coded order**. For
/// playback use [`DisplayDecoder`] instead. Two reference buffers rotate on
/// successful I/P pictures. B-pictures use a separate buffer on demand.
/// Paired fields share a buffer and are returned as one interleaved frame.
/// After loss, MPEG-2 P-pictures can gradually rebuild a reference. Continue
/// after [`DecodeError::MissingReference`] without resetting the decoder.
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
///     if let Some(frame) = decoder.push(coded)? {
///         assert_eq!(frame.y.height(), frame.y.rows().count());
///     }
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
    // During recovery the partial anchor lives in b_pixels. The latest
    // complete picture may still be waiting for presentation.
    partial: bool,
    have_previous: bool,
    first_field: Option<FirstField>,
    counts: Option<counts::Tracker>,
    #[cfg(test)]
    oracle: Option<static_check::Oracle>,
}

// An incomplete anchor occupies the older buffer. Carry the original
// reference eligibility across both calls, including a GOP cut on field 1.
struct FirstField {
    picture: Picture,
    have_latest: bool,
    allow_previous: bool,
}

impl Decoder {
    /// Creates an empty decoder. Picture storage is allocated on demand.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable H.262 §7.6 prediction counts and §8.2 macroblock bit lengths.
    /// Configure before feeding pictures to include their history. A violation
    /// never suppresses a decoded frame. Storage is allocated on the first
    /// MPEG-2 P-picture and retained across resets.
    ///
    /// ```
    /// use mpeg2::video::Decoder;
    /// # fn check(units: &[&[u8]]) -> Result<(), mpeg2::video::DecodeError> {
    /// let mut decoder = Decoder::new().check_prediction_counts();
    /// for unit in units {
    ///     decoder.push(unit)?;
    ///     let counts = decoder.prediction_counts().unwrap();
    ///     assert_eq!((counts.violations, counts.indeterminate), (0, 0));
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn check_prediction_counts(mut self) -> Self {
        self.counts.get_or_insert_with(counts::Tracker::default);
        self
    }

    /// Report for the last call to [`Self::push`] or [`Self::decode`], or
    /// `None` if disabled. Includes complete P-picture syntax even while
    /// awaiting a partner field or recovering from a missing reference.
    pub fn prediction_counts(&self) -> Option<PredictionCounts> {
        self.counts.as_ref().map(|counts| counts.report)
    }

    /// Bit lengths for the last input, or `None` if diagnostics are disabled.
    /// Counts complete MPEG-2 pictures, including both fields when supplied
    /// together. A fresh report or an MPEG-1 input has all counts set to zero.
    ///
    /// ```
    /// use mpeg2::video::{Decoder, MacroblockBits};
    /// let decoder = Decoder::new().check_prediction_counts();
    /// assert_eq!(decoder.macroblock_bits(), Some(MacroblockBits::default()));
    /// ```
    pub fn macroblock_bits(&self) -> Option<MacroblockBits> {
        self.counts.as_ref().map(|counts| counts.bits)
    }

    /// Keep reserved MPEG-2 aspect codes as unknown, as in
    /// [`Parser::allow_reserved_aspect_ratio`]. This survives a reset.
    #[must_use]
    pub fn allow_reserved_aspect_ratio(mut self) -> Self {
        self.parser = self.parser.allow_reserved_aspect_ratio();
        self
    }

    /// Discards all prediction and header state, retaining buffer capacity.
    /// Call after seeking or switching inputs, then supply a sequence header.
    pub fn reset(&mut self) {
        self.parser.reset();
        self.matrices = Matrices::default();
        self.discard_reference();
    }

    /// Invalidate complete and partially refreshed references after a loss,
    /// retaining valid headers. Call once per loss, not on each picture that
    /// returns [`DecodeError::MissingReference`].
    pub fn discard_reference(&mut self) {
        self.clear_report();
        self.invalidate_buffers();
    }

    fn clear_report(&mut self) {
        if let Some(counts) = &mut self.counts {
            counts.report = PredictionCounts::default();
            counts.bits = MacroblockBits::default();
        }
    }

    fn invalidate_buffers(&mut self) {
        self.reference = None;
        self.partial = false;
        self.have_previous = false;
        self.first_field = None;
    }

    /// Decode one picture. A first field is retained and reported as
    /// [`DecodeError::NeedSecondField`]. Prefer [`Self::push`] for streams
    /// that can contain field pictures.
    pub fn decode(&mut self, data: &[u8]) -> Result<Frame<'_>, DecodeError> {
        self.push(data)?.ok_or(DecodeError::NeedSecondField)
    }

    /// Supply one frame or one or two fields in coded order. A single
    /// first field returns `Ok(None)`. Its partner completes the frame.
    /// A damaged reference never feeds subsequent predictions. A malformed
    /// header requires a new sequence header. No partial image is returned.
    pub fn push(&mut self, data: &[u8]) -> Result<Option<Frame<'_>>, DecodeError> {
        let info = self.reconstruct(data, false)?;
        Ok(info.map(|info| {
            let pixels = if info.picture.coding_type == 3 {
                &self.b_pixels
            } else {
                &self.latest
            };
            info.frame(pixels)
        }))
    }

    fn reconstruct(
        &mut self,
        data: &[u8],
        intra_only: bool,
    ) -> Result<Option<PictureInfo>, DecodeError> {
        self.clear_report();
        let Step::Picture(unit) = self.parser.parse(data, true) else {
            self.reset();
            return Err(DecodeError::InvalidPicture);
        };
        let (coded, tail) = data.split_at(unit.size);
        if tail.is_empty() {
            return self.reconstruct_unit(unit, coded, intra_only);
        }
        // Some demultiplexers deliver the two fields in one buffer. Check
        // both boundaries before decoding. The second field must start
        // directly with its picture header, without a new sequence or GOP.
        if unit.picture.picture_structure != 3
            && (self.first_field.is_none() || unit.picture_offset != 0)
            && !coded.ends_with(&[0, 0, 1, 0xb7])
            && tail.starts_with(&[0, 0, 1, 0])
            && let Step::Picture(second) = self.parser.parse(tail, true)
            && second.size == tail.len()
            && second.picture.picture_structure != 3
        {
            self.reconstruct_unit(unit, coded, intra_only)?;
            let result = self.reconstruct_unit(second, tail, intra_only);
            if matches!(result, Err(e) if e != DecodeError::MissingReference) {
                self.clear_report();
            }
            return result;
        }
        self.reset();
        Err(DecodeError::InvalidPicture)
    }

    fn reconstruct_unit(
        &mut self,
        unit: AccessUnit,
        data: &[u8],
        intra_only: bool,
    ) -> Result<Option<PictureInfo>, DecodeError> {
        let seq = unit.sequence;
        let pic = unit.picture;
        // H.262 D.9.10 permits 768-wide MPEG-1 constrained pictures.
        let max_width = if unit.mpeg1.is_some() { 768 } else { 720 };
        if seq.width > max_width
            || seq.height > 576
            || seq.chroma_format != 1
            || !seq.width.is_multiple_of(2)
            || !seq.height.is_multiple_of(2)
        {
            self.reset();
            return Err(DecodeError::Unsupported);
        }
        let mut sections = Sections(data).peekable();
        while let Some(&(code, body)) = sections.peek() {
            if (1..=0xaf).contains(&code) {
                break;
            }
            // MPEG-1 extension data has no H.262 quantisation semantics.
            if (unit.mpeg1.is_none() || code == 0xb3)
                && let Err(e) = self.matrices.update(code, body)
            {
                self.reset();
                return Err(e);
            }
            sections.next();
        }
        let is_b = pic.coding_type == 3;
        let independent = matches!(pic.coding_type, 1 | 4);
        let field = pic.picture_structure != 3;
        let ended = data.ends_with(&[0, 0, 1, 0xb7]);
        let header = data.starts_with(&[0, 0, 1, 0xb3]);
        let mut first = self.first_field.take();
        // An independent entry point can recover from a missing partner.
        // Never join fields across a group or sequence boundary (§6.1.1).
        if header || unit.gop.is_some() {
            if first.is_some() && !independent {
                self.discard_reference();
                return Err(DecodeError::InvalidPicture);
            }
            first = None;
        }
        let resume = self.partial && self.reference == Some(seq);
        let have_latest = first.as_ref().map_or_else(
            || !self.partial && self.reference == Some(seq),
            |f| f.have_latest,
        );
        let allow_previous = first.as_ref().map_or_else(
            || have_latest && !unit.gop.is_some_and(|g| g.closed || g.broken_link),
            |f| f.allow_previous,
        );
        let have_previous = have_latest && self.have_previous;
        // Only completed anchors can become references. A bad B-picture
        // does not invalidate either reference, except at a sequence end.
        if !is_b || ended {
            self.invalidate_buffers();
        }
        // Some MPEG-1 streams repeat the sequence and group headers
        // before a P-picture. Tolerate continuous playback only with
        // an intact matching anchor. This is never a random access point.
        // H.262 §6.3.8 still requires an I-picture after an MPEG-2 GOP.
        let continuation = unit.mpeg1.is_some()
            && pic.coding_type == 2
            && header
            && have_latest
            && unit.gop.is_some_and(|group| !group.broken_link);
        if (unit.gop.is_some() && !independent && !continuation) || (is_b && header) {
            self.discard_reference();
            return Err(DecodeError::InvalidPicture);
        }
        if intra_only && !independent {
            return Err(DecodeError::NotIntra);
        }
        if (is_b && seq.low_delay)
            || (field && (pic.frame_pred_frame_dct || pic.top_field_first))
            || pic.chroma_420_type != pic.progressive_frame
            || (seq.progressive_sequence
                && (!pic.frame_pred_frame_dct || (pic.top_field_first && !pic.repeat_first_field)))
            || (field && first.is_none() && ended)
        {
            return Err(DecodeError::InvalidPicture);
        }
        // §§6.3.9–10. Low-delay big pictures can advance the temporal
        // reference within a pair. Only I/P permits different coding types.
        if let Some(f) = &first {
            let prior = f.picture;
            if !field
                || prior.picture_structure == pic.picture_structure
                || (!seq.low_delay && prior.temporal_reference != pic.temporal_reference)
                || (prior.coding_type != pic.coding_type
                    && (prior.coding_type, pic.coding_type) != (1, 2))
            {
                return Err(DecodeError::InvalidPicture);
            }
        }
        let columns = usize::from(seq.width).div_ceil(16);
        let height = usize::from(seq.height);
        let rows = if seq.progressive_sequence {
            height.div_ceil(16)
        } else {
            2 * height.div_ceil(32)
        };
        // At most 48 × 36 macroblocks of 384 bytes per buffer. Decode an
        // anchor into the *older* slot. Rotate only on success, so pending
        // display of the newest picture survives errors and format changes.
        let luma = columns * rows * 256;
        let bytes = luma + luma / 2;
        // H.262 §§6.1.1.6–7. A P-picture can be the first picture after
        // random access. Use the B scratch slot only while B prediction is
        // impossible. Each scratch image then carries its own dependency map.
        let ip_pair = first.as_ref().is_some_and(|f| f.picture.coding_type == 1);
        let recovering = unit.mpeg1.is_none() && pic.coding_type == 2 && !have_latest && !ip_pair;
        let storage = if recovering {
            bytes + refresh::map_size(luma)
        } else {
            bytes
        };
        if recovering && first.is_none() && !resume {
            resize(&mut self.b_pixels, storage)?;
            self.b_pixels[..bytes].fill(0);
            self.b_pixels[bytes..].fill(0xff);
        }
        let mut source_map = None;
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
        } else if recovering {
            let (pixels, map) = self.b_pixels.split_at(bytes);
            source_map = Some(map);
            (&mut self.previous, [Some(planes(pixels)), None])
        } else {
            (
                &mut self.previous,
                [
                    // In an I/P pair only the first field of this same
                    // frame may be referenced, including in an open GOP.
                    (pic.coding_type == 2 && have_latest && !ip_pair).then(|| planes(&self.latest)),
                    None,
                ],
            )
        };
        resize(target, storage)?;
        let (pixels, damage) = target.split_at_mut(bytes);
        let (y, chroma) = pixels.split_at_mut(luma);
        let (cb, cr) = chroma.split_at_mut(luma / 4);
        let mut lengths = counts::BitLengths::default();
        let bit_lengths = self.counts.is_some().then_some(&mut lengths);
        let count_slots = match &mut self.counts {
            Some(counts) if unit.mpeg1.is_none() && pic.coding_type == 2 => {
                Some(counts.prepare(columns * rows, have_latest || resume || first.is_some())?)
            }
            _ => None,
        };
        let mut surface = Surface {
            #[cfg(test)]
            oracle: self.oracle.as_mut().map(|oracle| oracle.begin(luma)),
            planes: [y, cb, cr],
            references,
            count_slots,
            bit_lengths,
            refresh: source_map.map(|source| {
                if first.is_none() {
                    // Intra blocks have no dependencies. Inter prediction
                    // adds missing samples, including those of skipped MBs.
                    damage.fill(0);
                }
                refresh::Maps::new(source, damage, luma)
            }),
            // A second P-field reads the opposite parity directly from
            // the completed first field. B-fields always use the anchors.
            use_first: first.is_some() && pic.coding_type == 2,
            matrices: &self.matrices,
            columns,
            next: 0,
        };
        for (code, body) in sections {
            match code {
                // Keep format selection outside the coefficient loop.
                1..=0xaf if unit.mpeg1.is_some() => {
                    surface.decode_slice::<true>(unit, code, body)?
                }
                1..=0xaf => surface.decode_slice::<false>(unit, code, body)?,
                0xb7 => break,
                _ => return Err(DecodeError::InvalidPicture),
            }
        }
        if surface.next != columns * if field { rows / 2 } else { rows } {
            return Err(DecodeError::Coverage);
        }
        if let Some(counts) = &mut self.counts
            && unit.mpeg1.is_none()
        {
            counts.bits.merge(lengths.report);
            match pic.coding_type {
                1 => counts.intra(),
                2 => counts.finish(pic, columns, first.is_some()),
                _ => {}
            }
        }
        if field && first.is_none() {
            self.first_field = Some(FirstField {
                picture: pic,
                have_latest,
                allow_previous,
            });
            return Ok(None);
        }
        if !intra_only && !is_b {
            if recovering {
                if damage.iter().any(|&b| b != 0) {
                    if !ended {
                        core::mem::swap(&mut self.b_pixels, &mut self.previous);
                        self.partial = true;
                        self.reference = Some(seq);
                    }
                    return Err(DecodeError::MissingReference);
                }
                self.previous.truncate(bytes);
            }
            core::mem::swap(&mut self.latest, &mut self.previous);
            if !ended && pic.coding_type != 4 {
                // In an open GOP, leading B-pictures can still need the
                // preceding group's final reference. A cut or closed group
                // forbids using it, but backward-only prediction is valid
                // from the new I-picture (§6.3.8).
                self.have_previous = allow_previous;
                self.reference = Some(seq);
            }
        }
        Ok(Some(PictureInfo {
            sequence: seq,
            picture: first.map_or(pic, |f| f.picture),
        }))
    }
}

fn resize(target: &mut Vec<u8>, bytes: usize) -> Result<(), DecodeError> {
    target
        .try_reserve_exact(bytes.saturating_sub(target.len()))
        .map_err(|_| DecodeError::Allocation)?;
    target.resize(bytes, 0);
    Ok(())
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
        let mut picture = self.picture;
        if picture.picture_structure != 3 {
            picture.top_field_first = picture.picture_structure == 1;
            picture.picture_structure = 3;
        }
        Frame {
            sequence: self.sequence,
            picture,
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
    #[cfg(test)]
    oracle: Option<&'a mut static_check::Oracle>,
    planes: [&'a mut [u8]; 3],
    references: [Option<[&'a [u8]; 3]>; 2],
    count_slots: Option<&'a mut [counts::Slot]>,
    bit_lengths: Option<&'a mut counts::BitLengths>,
    refresh: Option<refresh::Maps<'a>>,
    use_first: bool,
    matrices: &'a Matrices,
    columns: usize,
    next: usize,
}

impl Surface<'_> {
    fn predict(
        &mut self,
        column: usize,
        row: usize,
        structure: u8,
        prediction: &Prediction,
    ) -> Result<(), DecodeError> {
        #[cfg(test)]
        if self.oracle.is_some() {
            return static_check::predict(self, column, row, structure, prediction);
        }
        match prediction {
            Prediction::Intra => Err(DecodeError::InvalidPicture),
            Prediction::Frame {
                vectors,
                directions,
            } => self.predict_frame(column, row, *vectors, *directions),
            Prediction::Fields { parts, len } => {
                let block = motion::FieldBlock {
                    columns: self.columns,
                    column,
                    row,
                    structure,
                };
                for part in &parts[..*len] {
                    let source = if self.use_first && part.source != structure - 1 {
                        None
                    } else {
                        Some(
                            self.references[usize::from(part.direction)]
                                .ok_or(DecodeError::MissingReference)?,
                        )
                    };
                    block.predict::<16>(self.planes[0], source.map(|p| p[0]), part)?;
                    for i in 1..=2 {
                        block.predict::<8>(self.planes[i], source.map(|p| p[i]), part)?;
                    }
                }
                Ok(())
            }
        }?;
        if let Some(maps) = &mut self.refresh {
            let block = motion::FieldBlock {
                columns: self.columns,
                column,
                row,
                structure,
            };
            maps.predict(&block, self.use_first, prediction)?;
        }
        Ok(())
    }

    fn predict_frame(
        &mut self,
        column: usize,
        row: usize,
        vectors: [[i32; 2]; 2],
        directions: [bool; 2],
    ) -> Result<(), DecodeError> {
        // Two co-located predictions need one rounded average and no
        // intermediate write of the forward reference (H.262 §7.6.7.1).
        if directions == [true, true] && vectors == [[0; 2]; 2] {
            let [Some(a), Some(b)] = self.references else {
                return Err(DecodeError::MissingReference);
            };
            motion::stationary_pair::<16>(self.planes[0], a[0], b[0], self.columns, column, row)?;
            for i in 1..=2 {
                motion::stationary_pair::<8>(
                    self.planes[i],
                    a[i],
                    b[i],
                    self.columns,
                    column,
                    row,
                )?;
            }
            return Ok(());
        }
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

    // H.262 §7.6.6. A run with one stationary predictor copies the
    // co-located rectangle. The caller has checked that it fits this row.
    fn copy_skipped(
        &mut self,
        prediction: Prediction,
        row: usize,
        column: usize,
        count: usize,
    ) -> bool {
        #[cfg(test)]
        if self.oracle.is_some() {
            return false;
        }
        if self.refresh.is_some() {
            return false;
        }
        let Prediction::Frame {
            vectors,
            directions,
        } = prediction
        else {
            return false;
        };
        let source = match directions {
            [true, false] if vectors[0] == [0, 0] => 0,
            [false, true] if vectors[1] == [0, 0] => 1,
            _ => return false,
        };
        let Some(reference) = self.references[source] else {
            return false;
        };
        for ((dst, src), n) in self.planes.iter_mut().zip(reference).zip([16, 8, 8]) {
            let stride = self.columns * n;
            for y in row * n..(row + 1) * n {
                let start = y * stride + column * n;
                let span = start..start + count * n;
                dst[span.clone()].copy_from_slice(&src[span]);
            }
        }
        true
    }

    fn decode_slice<const MPEG1: bool>(
        &mut self,
        unit: AccessUnit,
        code: u8,
        body: &[u8],
    ) -> Result<(), DecodeError> {
        let pic = unit.picture;
        let is_p = pic.coding_type == 2;
        let header = if MPEG1 {
            mpeg1_slice(code, body)
        } else {
            slice(code, body, &unit.sequence)
        }
        .map_err(|_| DecodeError::InvalidPicture)?;
        let mut bits = Bits {
            data: body,
            pos: header.header_bits,
        };
        let mut row = usize::from(header.vertical_position) - 1;
        let mut scale = transform::quantiser_scale(header.quantiser_scale_code, pic.q_scale_type);
        let initial_dc = [128i32 << pic.intra_dc_precision; 3];
        let mut dc = initial_dc;
        let mut predictors = Predictors::default();
        let mut address_start = bits.pos;
        let mut column = vlc::address::<MPEG1>(&mut bits)? - 1;
        // The first increment locates this slice, never a run of skipped
        // macroblocks. H.262 §6.1.2 ends a slice within the current row.
        // MPEG-1 permits a slice to cover the rest of the picture (D.9.5).
        let end = if MPEG1 {
            self.planes[0].len() / 256
        } else {
            (row + 1) * self.columns
        };
        if self.next >= end || column >= self.columns || row * self.columns + column != self.next {
            return Err(DecodeError::Coverage);
        }
        loop {
            let modes = vlc::modes(&mut bits, pic.coding_type)?;
            if header.intra_slice && !modes.intra {
                return Err(DecodeError::InvalidPicture);
            }
            // Tables 6-17 and 6-18. Only frame pictures carry dct_type.
            let motion_type = if !modes.forward && !modes.backward {
                0
            } else if pic.frame_pred_frame_dct {
                2
            } else {
                let kind = bits.read(2)? as u8;
                if kind == 0 || (kind == 3 && !is_p) {
                    return Err(DecodeError::InvalidPicture);
                }
                kind
            };
            let field_dct = pic.picture_structure == 3
                && !pic.frame_pred_frame_dct
                && (modes.intra || modes.pattern)
                && bits.read(1)? != 0;
            if modes.quant {
                let q = bits.read(5)? as u8;
                if q == 0 {
                    return Err(DecodeError::InvalidVlc);
                }
                scale = transform::quantiser_scale(q, pic.q_scale_type);
            }
            let prediction = predictors.read(&mut bits, pic, modes, motion_type)?;
            let convert = |prediction: Prediction| {
                // D.9.7. PMVs stay in coded units, including for B skips.
                // Convert to half samples only at the compensation boundary.
                if MPEG1 && let Some(mpeg1) = unit.mpeg1 {
                    return prediction.half_pel(mpeg1.full_pel);
                }
                prediction
            };
            let pattern = if modes.intra {
                0x3f
            } else {
                dc = initial_dc;
                self.predict(column, row, pic.picture_structure, &convert(prediction))?;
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
                self.blocks::<MPEG1>(&mut bits, block, &mut dc, column, row)?;
                // MPEG-1 D pictures have a marker after the six DC codes.
                if MPEG1 && pic.coding_type == 4 && bits.read(1)? != 1 {
                    return Err(DecodeError::InvalidVlc);
                }
            }
            if !MPEG1 && let Some(slots) = &mut self.count_slots {
                slots[self.next].coded(modes.intra);
            }
            if !MPEG1 && let Some(lengths) = &mut self.bit_lengths {
                lengths.record(column, bits.pos - address_start);
            }
            self.next += 1;
            column += 1;
            if bits.at_padding() {
                return Ok(());
            }
            if self.next >= end {
                return Err(DecodeError::Coverage);
            }
            address_start = bits.pos;
            let skipped = vlc::address::<MPEG1>(&mut bits)? - 1;
            if skipped != 0 {
                if pic.coding_type == 1
                    || (!is_p && modes.intra)
                    || header.intra_slice
                    || skipped >= end - self.next
                {
                    return Err(DecodeError::Coverage);
                }
                let skip = convert(predictors.skipped(pic, prediction)?);
                dc = initial_dc;
                if !MPEG1
                    && pic.picture_structure == 3
                    && skipped > 1
                    && self.copy_skipped(skip, row, column, skipped)
                {
                    self.next += skipped;
                    column += skipped;
                    continue;
                }
                for _ in 0..skipped {
                    if MPEG1 && column == self.columns {
                        row += 1;
                        column = 0;
                    }
                    self.predict(column, row, pic.picture_structure, &skip)?;
                    self.next += 1;
                    column += 1;
                }
            }
            if MPEG1 && column == self.columns {
                row += 1;
                column = 0;
            }
        }
    }

    fn blocks<const MPEG1: bool>(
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
            // In field pictures every plane occupies alternating lines.
            let (y, step) = if mode.pic.picture_structure == 3 {
                (row * span + dy, step)
            } else {
                (
                    2 * (row * span + dy) + usize::from(mode.pic.picture_structure - 1),
                    2,
                )
            };
            let plane = &mut self.planes[component][y * stride + x..];
            let mut block = [0i32; 64];
            let mask = mode.coefficients::<MPEG1>(bits, luma, &mut dc[component], &mut block)?;
            let pitch = stride * step;
            #[cfg(test)]
            if let Some(oracle) = &mut self.oracle {
                let (samples, transformed) = oracle.transform::<MPEG1>(block, &mode, self.matrices);
                for (line, values) in samples.as_chunks::<8>().0.iter().enumerate() {
                    let start = line * pitch;
                    oracle.transformed[component][(y * stride + x + start) / 8] = transformed;
                    for (dst, &value) in plane[start..start + 8].iter_mut().zip(values) {
                        let predicted = if mode.intra { 0 } else { i32::from(*dst) };
                        *dst = (predicted + value.clamp(-256, 255)).clamp(0, 255) as u8;
                    }
                }
                continue;
            }
            if mode.intra {
                let precision = mode.pic.intra_dc_precision;
                // Both scans start at DC. With no AC and an integral sample,
                // mismatch control adds less than a quarter sample everywhere.
                // The predictor range was checked while reading the block.
                if mask == 1 && block[0] & ((1 << precision) - 1) == 0 {
                    let sample = (block[0] >> precision) as u8;
                    for line in 0..8 {
                        let start = line * pitch;
                        plane[start..start + 8].fill(sample);
                    }
                    continue;
                }
                let samples = transform::intra_block::<MPEG1>(
                    mask,
                    &mut block,
                    &self.matrices.intra,
                    mode.scale,
                    precision,
                );
                for (line, samples) in samples.as_chunks::<8>().0.iter().enumerate() {
                    let start = line * pitch;
                    plane[start..start + 8].copy_from_slice(samples);
                }
            } else {
                let diff = transform::inter_block::<MPEG1>(
                    mask,
                    &mut block,
                    &self.matrices.inter,
                    mode.scale,
                );
                add_block(plane, pitch, &diff);
            }
        }
        Ok(())
    }
}

// Keep this loop separate so LLVM can vectorize the eight pixels of a row.
#[inline(never)]
fn add_block(plane: &mut [u8], pitch: usize, diff: &[i16; 64]) {
    for (line, residual) in diff.as_chunks::<8>().0.iter().enumerate() {
        let start = line * pitch;
        for (dst, &d) in plane[start..start + 8].iter_mut().zip(residual) {
            *dst = (i16::from(*dst) + d).clamp(0, 255) as u8;
        }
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
    // Bit i marks a coded coefficient at row-major position i, including intra DC.
    fn coefficients<const MPEG1: bool>(
        &self,
        bits: &mut Bits<'_>,
        luma: bool,
        predictor: &mut i32,
        block: &mut [i32; 64],
    ) -> Result<u64, DecodeError> {
        let scan = if self.pic.alternate_scan {
            &transform::ALTERNATE
        } else {
            &transform::ZIGZAG
        };
        let mut pos = 0;
        let mut mask = 1u64;
        if self.intra {
            *predictor += vlc::dc(bits, luma)?;
            if !(0..(256 << self.pic.intra_dc_precision)).contains(predictor) {
                return Err(DecodeError::InvalidVlc);
            }
            block[0] = *predictor;
            if MPEG1 && self.pic.coding_type == 4 {
                return Ok(mask); // No AC or EOB in D pictures (H.262 D.9.6).
            }
        } else {
            let (run, level) = vlc::first_coefficient::<MPEG1>(bits)?;
            pos = run;
            let index = scan[pos]; // Six-bit escape run, at most 63.
            mask = 1 << index;
            block[index] = level;
        }
        // A complete eight-byte window covers at least 57 real bits at
        // every alignment. Three B.14 codes need at most 3 * 17 bits.
        // The single-symbol reader handles B.15 and the slice tail.
        #[cfg(target_pointer_width = "64")]
        if !(self.intra && self.pic.intra_vlc_format) {
            let mut cursor = bits.pos;
            'windows: loop {
                let start = cursor / 8;
                let Some(&[a, b, c, d, e, f, g, h]) = bits.data.get(start..start + 8) else {
                    break;
                };
                let mut window = u64::from_be_bytes([a, b, c, d, e, f, g, h]) << (cursor % 8);
                for _ in 0..3 {
                    let word = (window >> 47) as usize;
                    if word >> 15 == 0b10 {
                        bits.pos = cursor + 2;
                        return Ok(mask);
                    }
                    let (width, run, level) = vlc::b14(word);
                    if level == 0 {
                        // An escape can extend past this window. Resume at
                        // its original position, including on invalid input.
                        bits.pos = cursor;
                        let Some((run, level)) = vlc::ac::<MPEG1>(bits, false)? else {
                            return Ok(mask);
                        };
                        pos += 1 + run;
                        let &index = scan.get(pos).ok_or(DecodeError::InvalidVlc)?;
                        block[index] = level;
                        mask |= 1 << index;
                        cursor = bits.pos;
                        continue 'windows;
                    }
                    cursor += usize::from(width);
                    pos += usize::from(run) + 1;
                    let Some(&index) = scan.get(pos) else {
                        bits.pos = cursor;
                        return Err(DecodeError::InvalidVlc);
                    };
                    block[index] = level;
                    mask |= 1 << index;
                    window <<= width;
                }
            }
            bits.pos = cursor;
        }
        while let Some((run, level)) =
            vlc::ac::<MPEG1>(bits, self.intra && self.pic.intra_vlc_format)?
        {
            pos += run + 1;
            let &index = scan.get(pos).ok_or(DecodeError::InvalidVlc)?;
            block[index] = level;
            mask |= 1 << index;
        }
        Ok(mask)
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
        if self.pos + usize::from(n) > self.data.len() * 8 {
            return Err(DecodeError::Truncated);
        }
        Ok(self.peek_padded(n))
    }

    // Load once even for a short VLC at the end of the slice. Only table
    // lookups may use padding. Consuming bits still checks the real length.
    #[inline]
    fn peek_padded(&self, n: u8) -> u32 {
        debug_assert!((1..=24).contains(&n));
        // Check the whole range once and keep the short tail off the hot path.
        let start = self.pos / 8;
        let word = match self.data.get(start..start + 4) {
            Some(&[a, b, c, d]) => u32::from_be_bytes([a, b, c, d]),
            _ => Self::tail(&self.data[start..]),
        };
        (word << (self.pos % 8)) >> (32 - n)
    }

    #[cold]
    fn tail(rest: &[u8]) -> u32 {
        let mut bytes = [0; 4];
        bytes[..rest.len()].copy_from_slice(rest);
        u32::from_be_bytes(bytes)
    }

    #[inline]
    fn skip(&mut self, n: u8) -> Result<(), DecodeError> {
        let end = self.pos + usize::from(n);
        if end > self.data.len() * 8 {
            return Err(DecodeError::Truncated);
        }
        self.pos = end;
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
