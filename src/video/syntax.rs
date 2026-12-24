//! H.262 §§6.2–6.3 and ISO/IEC 11172-2 §2.4.3. Each parser receives the
//! bytes after one start code. Extension bodies include the four-bit ID.
//! An error never partially applies an extension.

use core::fmt;

/// A malformed or incomplete video header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Input ended before the last required bit.
    Truncated,
    /// A mandatory marker bit was zero.
    InvalidMarker,
    /// A field is forbidden, reserved or outside its allowed range.
    InvalidValue,
    /// The extension identifier is wrong or the extension is out of place.
    InvalidExtension,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "truncated video header",
            Self::InvalidMarker => "missing video marker bit",
            Self::InvalidValue => "invalid video header value",
            Self::InvalidExtension => "unexpected video extension",
        })
    }
}

impl core::error::Error for Error {}

// MSB-first. All fields here fit in 20 bits. At most seven cached bits
// precede the next read, so refilling cannot displace an unread bit.
struct Bits<'a> {
    rest: &'a [u8],
    cache: u32,
    left: u8,
}

impl<'a> Bits<'a> {
    fn new(rest: &'a [u8]) -> Self {
        Self {
            rest,
            cache: 0,
            left: 0,
        }
    }

    fn extension(body: &'a [u8], id: u32) -> Result<Self, Error> {
        let mut bits = Self::new(body);
        if bits.read(4)? != id {
            return Err(Error::InvalidExtension);
        }
        Ok(bits)
    }

    #[inline]
    fn read(&mut self, width: u8) -> Result<u32, Error> {
        debug_assert!((1..=20).contains(&width));
        while self.left < width {
            let (&byte, rest) = self.rest.split_first().ok_or(Error::Truncated)?;
            self.rest = rest;
            self.cache = (self.cache << 8) | u32::from(byte);
            self.left += 8;
        }
        self.left -= width;
        Ok((self.cache >> self.left) & ((1 << width) - 1))
    }

    fn flag(&mut self) -> Result<bool, Error> {
        Ok(self.read(1)? != 0)
    }

    fn marker(&mut self) -> Result<(), Error> {
        if self.flag()? {
            Ok(())
        } else {
            Err(Error::InvalidMarker)
        }
    }

    // Every iteration consumes nine bits, including the continuation flag.
    fn extra_information(&mut self) -> Result<(), Error> {
        while self.flag()? {
            self.read(8)?;
        }
        Ok(())
    }
}

/// Colour description codes from H.262 Tables 6-7 through 6-9.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Color {
    /// Colour primaries.
    pub primaries: u8,
    /// Transfer characteristics.
    pub transfer: u8,
    /// Matrix coefficients.
    pub matrix: u8,
}

/// Sequence metadata. The dimensions are in luma samples, before rounding
/// to the macroblock grid. The sequence extension completes these values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sequence {
    /// Horizontal size in samples.
    pub width: u16,
    /// Vertical size in lines per frame, even for field pictures.
    pub height: u16,
    /// Raw H.262 Table 6-3 aspect code or MPEG-1 pel aspect code.
    /// Values 5–15 are reserved in MPEG-2 and require explicit opt-in.
    pub aspect_ratio_code: u8,
    /// Reduced frame rate as (numerator, denominator).
    pub frame_rate: (u32, u32),
    /// Raw profile and level indication. Absent for MPEG-1 or before an
    /// MPEG-2 sequence extension has been applied.
    pub profile_and_level: Option<u8>,
    /// Chroma format code, 1 for 4:2:0, 2 for 4:2:2 or 3 for 4:4:4.
    pub chroma_format: u8,
    /// True if every picture in the sequence is a progressive frame.
    pub progressive_sequence: bool,
    /// Bit rate upper bound in units of 400 bits/s.
    pub bit_rate_value: u32,
    /// Video buffering verifier size in units of 16,384 bits.
    pub vbv_buffer_size: u32,
    /// Low-delay operation signalled by the sequence extension.
    pub low_delay: bool,
    /// Display width and height in samples when signalled.
    pub display_size: Option<(u16, u16)>,
    /// Explicit colour description, including unspecified codes.
    pub color: Option<Color>,
}

fn ratio(mut n: u32, mut d: u32) -> Option<(u32, u32)> {
    if n == 0 || d == 0 {
        return None;
    }
    let pair = (n, d);
    while d != 0 {
        (n, d) = (d, n % d);
    }
    Some((pair.0 / n, pair.1 / n))
}

impl Sequence {
    /// MPEG-2 pixel width divided by pixel height, using the display aperture when
    /// available. This is the reciprocal of the SAR convention in H.262 §6.3.3.
    /// Returns `None` if no ratio can be derived.
    pub fn pixel_aspect_ratio(&self) -> Option<(u32, u32)> {
        let (w, h) = self.display_size.unwrap_or((self.width, self.height));
        let (n, d) = match self.aspect_ratio_code {
            1 => return Some((1, 1)),
            2 => (4, 3),
            3 => (16, 9),
            4 => (221, 100),
            _ => return None,
        };
        ratio(n * u32::from(h), d * u32::from(w))
    }

    /// Pixel width divided by pixel height for MPEG-1. Use this method when
    /// [`AccessUnit::mpeg1`](super::AccessUnit::mpeg1) is present. The MPEG-1
    /// code specifies the reciprocal ratio directly (ISO/IEC 11172-2
    /// §2.4.3.2 and H.262 Annex D.9.8). Reserved codes return `None`.
    ///
    /// ```
    /// use mpeg2::video::sequence;
    /// let seq = sequence(&[1, 0, 16, 0x23, 0, 3, 0x20, 0x0c])?;
    /// assert_eq!(seq.mpeg1_pixel_aspect_ratio(), Some((2000, 1347)));
    /// # Ok::<(), mpeg2::video::Error>(())
    /// ```
    pub fn mpeg1_pixel_aspect_ratio(&self) -> Option<(u32, u32)> {
        // Vertical sample spacing divided by horizontal spacing, in 1/10000.
        const PEL: [u32; 15] = [
            0, 10000, 6735, 7031, 7615, 8055, 8437, 8935, 9157, 9815, 10255, 10695, 10950, 11575,
            12015,
        ];
        ratio(10000, *PEL.get(usize::from(self.aspect_ratio_code))?)
    }
}

/// Reads a sequence header (0xB3, H.262 §§6.2.2.1, 6.3.3). Inline
/// quantisation matrices are consumed but not retained.
///
/// ```
/// use mpeg2::video::sequence;
/// let seq = sequence(&[0x2d, 0x02, 0x40, 0x23, 0xff, 0xff, 0xe0, 0x00])?;
/// assert_eq!((seq.width, seq.height), (720, 576));
/// assert_eq!(seq.pixel_aspect_ratio(), Some((16, 15)));
/// # Ok::<(), mpeg2::video::Error>(())
/// ```
pub fn sequence(body: &[u8]) -> Result<Sequence, Error> {
    sequence_header(body, SequenceSyntax::Mpeg2).map(|(seq, _)| seq)
}

pub(super) enum SequenceSyntax {
    Mpeg1,
    Mpeg2,
    Mpeg2WithReservedAspect,
}

pub(super) fn sequence_header(
    body: &[u8],
    syntax: SequenceSyntax,
) -> Result<(Sequence, bool), Error> {
    let mut b = Bits::new(body);
    let width = b.read(12)? as u16;
    let height = b.read(12)? as u16;
    let aspect_ratio_code = b.read(4)? as u8;
    let max_aspect = match syntax {
        SequenceSyntax::Mpeg1 => 14,
        SequenceSyntax::Mpeg2 => 4,
        SequenceSyntax::Mpeg2WithReservedAspect => 15,
    };
    if width == 0 || height == 0 || !(1..=max_aspect).contains(&aspect_ratio_code) {
        return Err(Error::InvalidValue);
    }
    let frame_rate = match b.read(4)? {
        1 => (24000, 1001),
        2 => (24, 1),
        3 => (25, 1),
        4 => (30000, 1001),
        5 => (30, 1),
        6 => (50, 1),
        7 => (60000, 1001),
        8 => (60, 1),
        _ => return Err(Error::InvalidValue),
    };
    let bit_rate_value = b.read(18)?;
    // MPEG-2 can supply the high bits later in the sequence extension.
    if matches!(syntax, SequenceSyntax::Mpeg1) && bit_rate_value == 0 {
        return Err(Error::InvalidValue);
    }
    b.marker()?;
    let vbv_buffer_size = b.read(10)?;
    let constrained = b.flag()?;
    for _ in 0..2 {
        if b.flag()? {
            for _ in 0..64 {
                if b.read(8)? == 0 {
                    return Err(Error::InvalidValue);
                }
            }
        }
    }
    let seq = Sequence {
        width,
        height,
        aspect_ratio_code,
        frame_rate,
        bit_rate_value,
        vbv_buffer_size,
        profile_and_level: None,
        chroma_format: 1,
        progressive_sequence: true,
        low_delay: false,
        display_size: None,
        color: None,
    };
    Ok((seq, constrained))
}

/// Applies the sequence extension (ID 1, H.262 §§6.2.2.3, 6.3.5) once
/// to a fresh [`sequence`] header. Dimensions and rates include their high bits.
pub fn sequence_extension(body: &[u8], sequence: &mut Sequence) -> Result<(), Error> {
    let mut b = Bits::extension(body, 1)?;
    if sequence.profile_and_level.is_some() {
        return Err(Error::InvalidExtension);
    }
    let mut s = *sequence;
    s.profile_and_level = Some(b.read(8)? as u8);
    s.progressive_sequence = b.flag()?;
    s.chroma_format = b.read(2)? as u8;
    s.width |= (b.read(2)? as u16) << 12;
    s.height |= (b.read(2)? as u16) << 12;
    s.bit_rate_value |= b.read(12)? << 18;
    b.marker()?;
    s.vbv_buffer_size |= b.read(8)? << 10;
    s.low_delay = b.flag()?;
    let n = b.read(2)? + 1;
    let d = b.read(5)? + 1;
    if s.chroma_format == 0 || s.bit_rate_value == 0 {
        return Err(Error::InvalidValue);
    }
    let (num, den) = s.frame_rate;
    s.frame_rate = ratio(
        num.checked_mul(n).ok_or(Error::InvalidValue)?,
        den.checked_mul(d).ok_or(Error::InvalidValue)?,
    )
    .ok_or(Error::InvalidValue)?;
    *sequence = s;
    Ok(())
}

/// Applies a sequence display extension (ID 2, H.262 §§6.2.2.4, 6.3.6).
pub fn display_extension(body: &[u8], sequence: &mut Sequence) -> Result<(), Error> {
    let mut b = Bits::extension(body, 2)?;
    b.read(3)?; // video_format
    let color = if b.flag()? {
        Some(Color {
            primaries: b.read(8)? as u8,
            transfer: b.read(8)? as u8,
            matrix: b.read(8)? as u8,
        })
    } else {
        None
    };
    let w = b.read(14)? as u16;
    b.marker()?;
    let h = b.read(14)? as u16;
    if w == 0 || h == 0 {
        return Err(Error::InvalidValue);
    }
    sequence.display_size = Some((w, h));
    sequence.color = color;
    Ok(())
}

/// Group-of-pictures time code and random access flags (H.262 §6.3.8).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Gop {
    /// Drop-frame numbering is in use.
    pub drop_frame: bool,
    /// Time code hours.
    pub hours: u8,
    /// Time code minutes.
    pub minutes: u8,
    /// Time code seconds.
    pub seconds: u8,
    /// Picture number within the second.
    pub pictures: u8,
    /// The group can be decoded without previous pictures.
    pub closed: bool,
    /// A previous reference picture may be unavailable after an edit.
    pub broken_link: bool,
}

/// Reads a group-of-pictures header (0xB8, H.262 §6.2.2.6).
pub fn gop(body: &[u8]) -> Result<Gop, Error> {
    let mut b = Bits::new(body);
    let drop_frame = b.flag()?;
    let hours = b.read(5)? as u8;
    let minutes = b.read(6)? as u8;
    b.marker()?;
    let seconds = b.read(6)? as u8;
    let pictures = b.read(6)? as u8;
    if hours > 23 || minutes > 59 || seconds > 59 {
        return Err(Error::InvalidValue);
    }
    Ok(Gop {
        drop_frame,
        hours,
        minutes,
        seconds,
        pictures,
        closed: b.flag()?,
        broken_link: b.flag()?,
    })
}

/// A coded picture. For MPEG-2 the picture coding extension supplies the
/// field layout and decoding flags. MPEG-1 pictures are progressive frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Picture {
    /// Ten-bit display-order reference.
    pub temporal_reference: u16,
    /// 1 for I, 2 for P, 3 for B or 4 for MPEG-1 D.
    pub coding_type: u8,
    /// VBV delay in 90 kHz ticks, or 0xffff if unspecified.
    pub vbv_delay: u16,
    /// Motion vector range codes, by prediction direction then by component.
    pub f_code: [[u8; 2]; 2],
    /// Intra DC precision code, 0 through 3 for 8 through 11 bits.
    pub intra_dc_precision: u8,
    /// 1 for top field, 2 for bottom field, 3 for a frame.
    pub picture_structure: u8,
    /// Top field displayed first for interlaced frame pictures.
    pub top_field_first: bool,
    /// Frame prediction and frame DCT are implicit.
    pub frame_pred_frame_dct: bool,
    /// Concealment motion vectors present in intra macroblocks.
    pub concealment_motion_vectors: bool,
    /// Selects the non-linear quantiser scale table.
    pub q_scale_type: bool,
    /// Selects the alternate intra coefficient VLC table.
    pub intra_vlc_format: bool,
    /// Alternate coefficient scan order.
    pub alternate_scan: bool,
    /// Repeat the first field or the progressive frame.
    pub repeat_first_field: bool,
    /// Chroma sampling flag for 4:2:0 pictures.
    pub chroma_420_type: bool,
    /// The fields are from the same time instant.
    pub progressive_frame: bool,
}

/// Reads a picture header (0x00, H.262 §§6.2.3, 6.3.9).
pub fn picture(body: &[u8]) -> Result<Picture, Error> {
    picture_header(body, false).map(|(pic, _)| pic)
}

pub(super) fn picture_header(body: &[u8], mpeg1: bool) -> Result<(Picture, [bool; 2]), Error> {
    let mut b = Bits::new(body);
    let temporal_reference = b.read(10)? as u16;
    let coding_type = b.read(3)? as u8;
    if !(1..=3).contains(&coding_type) && !(mpeg1 && coding_type == 4) {
        return Err(Error::InvalidValue);
    }
    let vbv_delay = b.read(16)? as u16;
    // ISO/IEC 11172-2 §2.4.3.4. A single f_code covers both axes in a
    // direction. The MPEG-2 coding extension replaces these legacy fields.
    let mut f_code = [[15; 2]; 2];
    let mut full_pel = [false; 2];
    if matches!(coding_type, 2 | 3) {
        for direction in 0..usize::from(coding_type - 1) {
            let motion = b.read(4)? as u8;
            if mpeg1 {
                if motion & 7 == 0 {
                    return Err(Error::InvalidValue);
                }
                full_pel[direction] = motion & 8 != 0;
                f_code[direction] = [motion & 7; 2];
            }
        }
    }
    b.extra_information()?;
    let pic = Picture {
        temporal_reference,
        coding_type,
        vbv_delay,
        f_code,
        intra_dc_precision: 0,
        picture_structure: 3,
        top_field_first: false,
        frame_pred_frame_dct: true,
        concealment_motion_vectors: false,
        q_scale_type: false,
        intra_vlc_format: false,
        alternate_scan: false,
        repeat_first_field: false,
        chroma_420_type: true,
        progressive_frame: true,
    };
    Ok((pic, full_pel))
}

/// Applies a picture coding extension (ID 8, H.262 §§6.2.3.1, 6.3.10).
pub fn picture_extension(body: &[u8], picture: &mut Picture) -> Result<(), Error> {
    let mut b = Bits::extension(body, 8)?;
    let mut p = *picture;
    for code in p.f_code.iter_mut().flatten() {
        *code = b.read(4)? as u8;
        if !matches!(*code, 1..=9 | 15) {
            return Err(Error::InvalidValue);
        }
    }
    p.intra_dc_precision = b.read(2)? as u8;
    p.picture_structure = b.read(2)? as u8;
    p.top_field_first = b.flag()?;
    p.frame_pred_frame_dct = b.flag()?;
    p.concealment_motion_vectors = b.flag()?;
    p.q_scale_type = b.flag()?;
    p.intra_vlc_format = b.flag()?;
    p.alternate_scan = b.flag()?;
    p.repeat_first_field = b.flag()?;
    p.chroma_420_type = b.flag()?;
    p.progressive_frame = b.flag()?;
    if b.flag()? {
        b.read(20)?; // composite display parameters
    }
    if p.picture_structure == 0
        || (p.progressive_frame && p.picture_structure != 3)
        || (p.repeat_first_field && !p.progressive_frame)
    {
        return Err(Error::InvalidValue);
    }
    *picture = p;
    Ok(())
}

/// Slice header metadata before macroblock decoding (H.262 §6.3.16).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slice {
    /// One-based macroblock row, including the vertical extension.
    pub vertical_position: u16,
    /// Initial quantiser scale code, 1 through 31.
    pub quantiser_scale_code: u8,
    /// Optional indication that all macroblocks in the slice are intra-coded.
    pub intra_slice: bool,
    /// Application-defined picture ID, if enabled.
    pub picture_id: Option<u8>,
    /// Number of bits from the start of the body to the first macroblock.
    pub header_bits: usize,
}

/// Reads a slice header (0x01 through 0xAF, H.262 §6.2.4). Pass the start
/// code's final byte separately. This covers non-scalable video and does
/// not inspect the following macroblocks.
pub fn slice(code: u8, body: &[u8], sequence: &Sequence) -> Result<Slice, Error> {
    slice_header(code, body, sequence.height > 2800, false)
}

// ISO/IEC 11172-2 §2.4.3.5. No intra_slice or picture_id fields.
pub(crate) fn mpeg1_slice(code: u8, body: &[u8]) -> Result<Slice, Error> {
    slice_header(code, body, false, true)
}

fn slice_header(code: u8, body: &[u8], extended: bool, mpeg1: bool) -> Result<Slice, Error> {
    let mut b = Bits::new(body);
    if !(1..=0xaf).contains(&code) || (extended && code > 128) {
        return Err(Error::InvalidValue);
    }
    let high = if extended { b.read(3)? as u16 } else { 0 };
    let vertical_position = (high << 7) + u16::from(code);
    let quantiser_scale_code = b.read(5)? as u8;
    if quantiser_scale_code == 0 {
        return Err(Error::InvalidValue);
    }
    let mut intra_slice = false;
    let mut picture_id = None;
    if mpeg1 {
        b.extra_information()?;
    } else if b.flag()? {
        intra_slice = b.flag()?;
        let enabled = b.flag()?;
        let id = b.read(6)? as u8;
        if enabled {
            picture_id = Some(id);
        }
        b.extra_information()?;
    }
    let header_bits = (body.len() - b.rest.len())
        .checked_mul(8)
        .ok_or(Error::InvalidValue)?
        - usize::from(b.left);
    Ok(Slice {
        vertical_position,
        quantiser_scale_code,
        intra_slice,
        picture_id,
        header_bits,
    })
}
