//! MPEG-1 and MPEG-2 video elementary streams (ISO/IEC 11172-2 §2.4,
//! ITU-T H.262 §§6.2–6.3).
//!
//! [`Parser`] finds coded pictures independently of PES boundaries. The
//! caller retains the input. No frame storage or decoder is required.
//! Header functions accept bytes *after* the four-byte start code.

mod syntax;
pub use syntax::*;

#[cfg(feature = "alloc")]
mod decoder;
#[cfg(feature = "alloc")]
pub use decoder::{
    DecodeError, Decoder, DisplayDecoder, Frame, IntraDecoder, MacroblockBits, Plane,
    PredictionCounts, PredictionPosition,
};

/// Upper bound on one coded picture, including its leading headers.
/// This is a resource limit of this implementation, not a syntax limit.
pub const MAX_PICTURE_BYTES: usize = 16 * 1024 * 1024;

/// Find the first complete, byte-aligned `00 00 01 xx` (H.262 §6.2.1).
/// Returns the offset of the first zero and the start code value.
///
/// ```
/// use mpeg2::video::start_code;
/// assert_eq!(start_code(&[7, 0, 0, 1, 0xb3]), Some((1, 0xb3)));
/// assert_eq!(start_code(&[0, 0, 1]), None);
/// ```
pub fn start_code(data: &[u8]) -> Option<(usize, u8)> {
    if data.len() < 4 {
        return None;
    }
    // Search for 01 in eight candidate positions at a time. XOR turns
    // matches into zero bytes. Subtraction can also flag a neighbour on
    // borrow, so verify all three prefix bytes at each candidate.
    const ONES: u64 = 0x0101_0101_0101_0101;
    let (words, tail) = data[2..data.len() - 1].as_chunks::<8>();
    for (i, &word) in words.iter().enumerate() {
        let x = u64::from_le_bytes(word) ^ ONES;
        let mut mask = x.wrapping_sub(ONES) & !x & (ONES << 7);
        while mask != 0 {
            let pos = i * 8 + mask.trailing_zeros() as usize / 8;
            if data[pos..pos + 3] == [0, 0, 1] {
                return Some((pos, data[pos + 3]));
            }
            mask &= mask - 1;
        }
    }
    for (i, &byte) in tail.iter().enumerate() {
        let pos = words.len() * 8 + i;
        if byte == 1 && data[pos..pos + 2] == [0, 0] {
            return Some((pos, data[pos + 3]));
        }
    }
    None
}

/// MPEG-1 fields not present in the MPEG-2 decoding process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mpeg1 {
    /// The sequence header signals constrained parameters. The flag alone
    /// does not establish that the stream meets all the constraints.
    pub constrained_parameters: bool,
    /// Full-pixel motion flags, forward then backward. Inactive directions
    /// are false. The corresponding range codes are in [`Picture::f_code`].
    pub full_pel: [bool; 2],
}

/// A delimited coded picture and its in-band configuration.
/// A field picture represents a single field. Slice headers are checked,
/// but the coded macroblocks remain opaque until decoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessUnit {
    /// Bytes to consume, including leading headers and any sequence end.
    pub size: usize,
    /// Offset of the picture start code within this unit.
    pub picture_offset: usize,
    /// Active sequence, including extensions.
    pub sequence: Sequence,
    /// Group header immediately preceding this picture, if present.
    pub gop: Option<Gop>,
    /// Picture header and, for MPEG-2, the picture coding extension.
    pub picture: Picture,
    /// Present only for MPEG-1. Use [`Sequence::mpeg1_pixel_aspect_ratio`]
    /// for the pixel aspect ratio in this case.
    pub mpeg1: Option<Mpeg1>,
    /// Number of slice start codes with valid slice headers.
    pub slices: usize,
}

/// Why bytes were rejected by the video parser.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reject {
    /// Bytes outside a sequence, group or picture.
    Unsynchronized,
    /// Invalid or truncated syntax in a known header.
    Header(Error),
    /// Missing mandatory header, coding extension or slice, or invalid order.
    Incomplete,
    /// No complete picture within the configured resource limit.
    TooLarge,
    /// Scalable sequences require a different slice parser.
    UnsupportedScalability,
}

/// Action to take on the prefix of the caller's input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    /// Append more bytes to the same unconsumed prefix.
    NeedMore,
    /// Remove exactly this many bytes, then retry with the remaining input.
    Skip {
        /// Positive number of rejected bytes.
        size: usize,
        /// Reason for rejecting the prefix.
        reason: Reject,
    },
    /// Deliver the first [`AccessUnit::size`] bytes, then remove them.
    Picture(AccessUnit),
}

#[derive(Default)]
struct Pending {
    code: Option<(usize, u8)>,
    search: usize,
    sequence: Option<Sequence>,
    gop: Option<Gop>,
    picture: Option<Picture>,
    mpeg1: Option<Mpeg1>,
    picture_offset: usize,
    picture_ready: bool,
    slices: usize,
}

struct Active {
    sequence: Sequence,
    constrained_parameters: bool,
    d_only: bool,
}

/// Incrementally frame a caller-owned MPEG-1 or MPEG-2 video stream.
///
/// Pass the unconsumed prefix again after [`Step::NeedMore`], with further
/// input appended. The parser resumes at the last possible start code. At
/// EOF, set `eof` on every call until the input is empty. Call [`Self::reset`]
/// when seeking or replacing the input. No references survive the call.
///
/// ```
/// use mpeg2::video::{Parser, Step};
/// let mut parser = Parser::new();
/// let data = [0, 0, 1, 0xb3, 0x16];
/// assert_eq!(parser.parse(&data[..3], false), Step::NeedMore);
/// assert_eq!(parser.parse(&data, false), Step::NeedMore);
/// assert!(matches!(parser.parse(&data, true), Step::Skip { size: 5, .. }));
/// ```
pub struct Parser {
    // MAX_PICTURE_BYTES fits in u32, leaving room for the playback flag.
    limit: u32,
    allow_reserved_aspect_ratio: bool,
    active: Option<Active>,
    pending: Pending,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    /// Starts without a sequence and uses [`MAX_PICTURE_BYTES`].
    pub fn new() -> Self {
        Self::with_limit(MAX_PICTURE_BYTES)
    }

    /// Sets a smaller picture limit, clamped to 1..=[`MAX_PICTURE_BYTES`].
    /// Up to four more bytes of lookahead identify the following start code.
    pub fn with_limit(bytes: usize) -> Self {
        Self {
            limit: bytes.clamp(1, MAX_PICTURE_BYTES) as u32,
            allow_reserved_aspect_ratio: false,
            active: None,
            pending: Pending::default(),
        }
    }

    /// Preserve reserved MPEG-2 aspect codes 5–15 for playback (H.262 Table 6-3).
    ///
    /// The original code stays in [`Sequence::aspect_ratio_code`] and
    /// [`Sequence::pixel_aspect_ratio`] returns `None`. Code 0 is still forbidden.
    /// MPEG-1 and the standalone [`sequence`] function are unaffected. When
    /// decoding framed pictures, enable this on the decoder as well.
    ///
    /// ```
    /// use mpeg2::video::Parser;
    /// let mut parser = Parser::with_limit(65536).allow_reserved_aspect_ratio();
    /// parser.reset(); // keeps the limit and playback option
    /// ```
    #[must_use]
    pub fn allow_reserved_aspect_ratio(mut self) -> Self {
        self.allow_reserved_aspect_ratio = true;
        self
    }

    /// Forget all headers and scan progress, retaining the limit and playback option.
    pub fn reset(&mut self) {
        self.active = None;
        self.pending = Pending::default();
    }

    /// Discard just the incomplete unit, retaining the last emitted sequence.
    pub fn discard_partial(&mut self) {
        self.pending = Pending::default();
    }

    fn reject(&mut self, size: usize, reason: Reject) -> Step {
        self.discard_partial();
        Step::Skip { size, reason }
    }

    /// Inspect at most one unit. Every result except [`Step::NeedMore`]
    /// consumes a nonempty prefix. Empty input always returns `NeedMore`.
    pub fn parse(&mut self, data: &[u8], eof: bool) -> Step {
        let scan_limit = self.limit as usize + 4;
        let end = data.len().min(scan_limit);
        let at_eof = eof && end == data.len();
        let data = &data[..end];
        if self.pending.search > end {
            // The caller discarded a prefix without notifying the parser.
            self.reset();
        }
        loop {
            let from = self.pending.search;
            let next = start_code(&data[from..]).map(|(i, code)| (from + i, code));
            let Some((pos, code)) = next else {
                if self.pending.code.is_none() {
                    let skip = if at_eof { end } else { end.saturating_sub(3) };
                    if skip != 0 {
                        return self.reject(skip, Reject::Unsynchronized);
                    }
                } else if end >= scan_limit {
                    return self.reject(end - 3, Reject::TooLarge);
                } else if at_eof {
                    // Report a final prefix without its code byte separately.
                    let size = if data[from..].ends_with(&[0, 0, 1]) {
                        end - 3
                    } else {
                        end
                    };
                    if let Err(reason) = self.read_body(&data[..size], None) {
                        return self.reject(size, reason);
                    }
                    return self.finish(size, false);
                }
                // Retry a split prefix, never rescan the whole pending body.
                self.pending.search = from.max(end.saturating_sub(3));
                return Step::NeedMore;
            };

            if self.pending.code.is_none() {
                if pos != 0 {
                    return self.reject(pos, Reject::Unsynchronized);
                }
                if !matches!(code, 0xb3 | 0xb8 | 0x00) {
                    if code == 0xb7 {
                        self.active = None;
                    }
                    return self.reject(4, Reject::Unsynchronized);
                }
                if code == 0xb3 {
                    // A broken sequence replacement must not inherit stale caps.
                    self.active = None;
                }
            } else {
                if let Err(reason) = self.read_body(&data[..pos], Some(code)) {
                    return self.reject(pos, reason);
                }
                match code {
                    0xb7 => return self.finish(pos + 4, true),
                    0x00 | 0xb3 | 0xb8 if self.pending.picture.is_some() => {
                        return self.finish(pos, false);
                    }
                    0xb3 => return self.reject(pos, Reject::Incomplete),
                    _ => {}
                }
            }
            self.pending.code = Some((pos, code));
            self.pending.search = pos + 4;
        }
    }

    fn finish(&mut self, size: usize, ended: bool) -> Step {
        let state = core::mem::take(&mut self.pending);
        if ended {
            self.active = None;
        }
        if size > self.limit as usize {
            return Step::Skip {
                size,
                reason: Reject::TooLarge,
            };
        }
        if let (Some(sequence), Some(picture)) = (state.sequence, state.picture)
            && state.picture_ready
            && state.slices != 0
        {
            if !ended {
                self.active = Some(Active {
                    sequence,
                    constrained_parameters: state.mpeg1.is_some_and(|m| m.constrained_parameters),
                    d_only: picture.coding_type == 4,
                });
            }
            return Step::Picture(AccessUnit {
                size,
                picture_offset: state.picture_offset,
                sequence,
                gop: state.gop,
                picture,
                mpeg1: state.mpeg1,
                slices: state.slices,
            });
        }
        Step::Skip {
            size,
            reason: Reject::Incomplete,
        }
    }

    // H.262 §6.2.2. Headers are only parsed after the body is delimited.
    fn read_body(&mut self, data: &[u8], next: Option<u8>) -> Result<(), Reject> {
        let p = &mut self.pending;
        let (offset, code) = p.code.ok_or(Reject::Incomplete)?;
        let body = &data[offset + 4..];
        // The two mandatory extensions immediately follow their headers.
        // Only then may optional extensions and user data be skipped.
        if (p.mpeg1.is_none()
            && p.sequence.is_some_and(|s| s.profile_and_level.is_none())
            && (code != 0xb5 || body.first().is_none_or(|b| b >> 4 != 1)))
            || (p.picture.is_some()
                && !p.picture_ready
                && (code != 0xb5 || body.first().is_none_or(|b| b >> 4 != 8)))
        {
            return Err(Reject::Incomplete);
        }
        match code {
            0xb3 => {
                // H.262 §6.1.1.6. Select syntax only at the sequence
                // boundary. A damaged extension must never trigger fallback.
                let mpeg1 = matches!(next, Some(0x00 | 0xb2 | 0xb8));
                let syntax = if mpeg1 {
                    syntax::SequenceSyntax::Mpeg1
                } else if self.allow_reserved_aspect_ratio {
                    syntax::SequenceSyntax::Mpeg2WithReservedAspect
                } else {
                    syntax::SequenceSyntax::Mpeg2
                };
                let (seq, constrained_parameters) =
                    syntax::sequence_header(body, syntax).map_err(Reject::Header)?;
                p.sequence = Some(seq);
                p.mpeg1 = mpeg1.then_some(Mpeg1 {
                    constrained_parameters,
                    full_pel: [false; 2],
                });
            }
            0xb8 if p.gop.is_none() => p.gop = Some(gop(body).map_err(Reject::Header)?),
            0x00 => {
                if p.sequence.is_none() {
                    let active = self.active.as_ref().ok_or(Reject::Incomplete)?;
                    p.sequence = Some(active.sequence);
                    p.mpeg1 = active
                        .sequence
                        .profile_and_level
                        .is_none()
                        .then_some(Mpeg1 {
                            constrained_parameters: active.constrained_parameters,
                            full_pel: [false; 2],
                        });
                }
                let (pic, full_pel) =
                    syntax::picture_header(body, p.mpeg1.is_some()).map_err(Reject::Header)?;
                if let Some(mpeg1) = &mut p.mpeg1 {
                    // MPEG-1 D pictures form a sequence of their own.
                    if self
                        .active
                        .as_ref()
                        .is_some_and(|a| a.d_only != (pic.coding_type == 4))
                    {
                        return Err(Reject::Header(Error::InvalidValue));
                    }
                    mpeg1.full_pel = full_pel;
                    p.picture_ready = true;
                }
                p.picture = Some(pic);
                p.picture_offset = offset;
            }
            0xb5 if p.mpeg1.is_some() => return Err(Reject::Incomplete),
            0xb5 => match body.first().ok_or(Reject::Header(Error::Truncated))? >> 4 {
                1 if p.picture.is_none() && p.gop.is_none() => {
                    let seq = p.sequence.as_mut().ok_or(Reject::Incomplete)?;
                    if seq.profile_and_level.is_some() {
                        return Err(Reject::Incomplete);
                    }
                    sequence_extension(body, seq).map_err(Reject::Header)?;
                }
                2 if p.picture.is_none() && p.gop.is_none() => {
                    let seq = p.sequence.as_mut().ok_or(Reject::Incomplete)?;
                    if seq.profile_and_level.is_none() || seq.display_size.is_some() {
                        return Err(Reject::Incomplete);
                    }
                    display_extension(body, seq).map_err(Reject::Header)?;
                }
                8 if !p.picture_ready && p.slices == 0 => {
                    let pic = p.picture.as_mut().ok_or(Reject::Incomplete)?;
                    picture_extension(body, pic).map_err(Reject::Header)?;
                    let seq = p.sequence.as_ref().ok_or(Reject::Incomplete)?;
                    if seq.progressive_sequence && !pic.progressive_frame {
                        return Err(Reject::Header(Error::InvalidValue));
                    }
                    p.picture_ready = true;
                }
                // Quantisation matrices belong to the picture extension
                // area, before the first slice (§6.2.2.2.1).
                3 if !p.picture_ready || p.slices != 0 => return Err(Reject::Incomplete),
                // Sequence scalability can change the slice syntax (§6.2.4).
                5 => return Err(Reject::UnsupportedScalability),
                1 | 2 | 8 => return Err(Reject::Incomplete),
                _ => {} // Other extensions are delimited by the next start code.
            },
            0x01..=0xaf if p.picture_ready => {
                let seq = p.sequence.as_ref().ok_or(Reject::Incomplete)?;
                let pic = p.picture.as_ref().ok_or(Reject::Incomplete)?;
                let header = if p.mpeg1.is_some() {
                    syntax::mpeg1_slice(code, body)
                } else {
                    slice(code, body, seq)
                }
                .map_err(Reject::Header)?;
                let rows = if pic.picture_structure != 3 {
                    seq.height.div_ceil(32)
                } else if seq.progressive_sequence {
                    seq.height.div_ceil(16)
                } else {
                    2 * seq.height.div_ceil(32)
                };
                if header.vertical_position > rows {
                    return Err(Reject::Header(Error::InvalidValue));
                }
                // Even the longest macroblock_address_increment has a set
                // bit within 11 bits (H.262 Table B.1). Padding alone is
                // not a macroblock.
                if !(header.header_bits..header.header_bits + 11).any(|bit| {
                    body.get(bit / 8)
                        .is_some_and(|b| b & (0x80 >> (bit % 8)) != 0)
                }) {
                    return Err(Reject::Incomplete);
                }
                p.slices += 1;
            }
            0xb2 => {} // user_data()
            _ => return Err(Reject::Incomplete),
        }
        Ok(())
    }
}
