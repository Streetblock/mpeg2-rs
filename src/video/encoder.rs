//! Internal H.262 output primitives for the encoder. Exercised by
//! interlaced_reference before the encoder is part of the public API.
//! Only the caller supplies storage. This module needs neither std nor alloc.
use super::{Picture, Sequence};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WriteError {
    Full,
    InvalidValue,
    Unsupported,
}

type Result<T> = core::result::Result<T, WriteError>;

/// MSB-first output into a reusable, possibly nonzero buffer. Each field
/// or header is checked before modifying any output bytes.
pub(super) struct BitWriter<'a> {
    bytes: &'a mut [u8],
    bits: usize,
}

impl<'a> BitWriter<'a> {
    pub(super) fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes, bits: 0 }
    }

    fn reserve(&self, bits: usize) -> Result<()> {
        let end = self.bits.checked_add(bits).ok_or(WriteError::Full)?;
        if end.div_ceil(8) > self.bytes.len() {
            return Err(WriteError::Full);
        }
        Ok(())
    }

    /// Write up to 32 bits without silently truncating the supplied value.
    pub(super) fn write(&mut self, width: u8, value: u32) -> Result<()> {
        if width > 32 || (width < 32 && value >> width != 0) {
            return Err(WriteError::InvalidValue);
        }
        self.reserve(usize::from(width))?;
        let mut left = width;
        while left > 0 {
            let at = &mut self.bytes[self.bits / 8];
            let free = 8 - (self.bits % 8) as u8;
            if free == 8 {
                *at = 0;
            }
            let take = free.min(left);
            left -= take;
            *at |= ((value >> left) as u8 & (0xff >> (8 - take))) << (free - take);
            self.bits += usize::from(take);
        }
        Ok(())
    }

    fn padding(&self) -> usize {
        (8 - self.bits % 8) % 8
    }

    /// Zero-align and emit a start code (§6.2.1).
    pub(super) fn start_code(&mut self, code: u8) -> Result<()> {
        self.reserve(self.padding() + 32)?;
        self.bits += self.padding();
        self.write(32, 0x100 | u32::from(code))
    }

    /// Sequence header and extension with default matrices (§§6.2.2.1–3).
    /// Only unscaled base rates and 4:2:0 without a display extension.
    pub(super) fn sequence(&mut self, seq: &Sequence) -> Result<()> {
        let Some(profile) = seq.profile_and_level else {
            return Err(WriteError::InvalidValue);
        };
        if seq.chroma_format != 1 || seq.display_size.is_some() || seq.color.is_some() {
            return Err(WriteError::Unsupported);
        }
        let rate = match seq.frame_rate {
            (24000, 1001) => 1,
            (24, 1) => 2,
            (25, 1) => 3,
            (30000, 1001) => 4,
            (30, 1) => 5,
            (50, 1) => 6,
            (60000, 1001) => 7,
            (60, 1) => 8,
            _ => return Err(WriteError::Unsupported),
        };
        if [seq.width, seq.height]
            .into_iter()
            .any(|v| v & 0x0fff == 0 || v >= 1 << 14 || v % 2 != 0)
            || !(1..=4).contains(&seq.aspect_ratio_code)
            || !(1..1 << 30).contains(&seq.bit_rate_value)
            || !(1..1 << 18).contains(&seq.vbv_buffer_size)
        {
            return Err(WriteError::InvalidValue);
        }
        self.reserve(self.padding() + 22 * 8)?;
        self.start_code(0xb3)?;
        self.write(12, u32::from(seq.width) & 0xfff)?;
        self.write(12, u32::from(seq.height) & 0xfff)?;
        self.write(4, seq.aspect_ratio_code.into())?;
        self.write(4, rate)?;
        self.write(18, seq.bit_rate_value & 0x3ffff)?;
        self.write(1, 1)?;
        self.write(10, seq.vbv_buffer_size & 0x3ff)?;
        self.write(3, 0)?; // unconstrained, no matrix downloads
        self.start_code(0xb5)?;
        self.write(4, 1)?;
        self.write(8, profile.into())?;
        self.write(1, seq.progressive_sequence.into())?;
        self.write(2, 1)?;
        self.write(2, u32::from(seq.width >> 12))?;
        self.write(2, u32::from(seq.height >> 12))?;
        self.write(12, seq.bit_rate_value >> 18)?;
        self.write(1, 1)?;
        self.write(8, seq.vbv_buffer_size >> 10)?;
        self.write(1, seq.low_delay.into())?;
        self.write(7, 0) // frame rate multiplier 1/1
    }

    /// Picture header and picture coding extension (§§6.2.3–6.2.3.1).
    /// Sequence-level and field-pair decisions belong to the caller.
    pub(super) fn picture(&mut self, p: &Picture) -> Result<()> {
        if !(1..=3).contains(&p.coding_type)
            || !(1..=3).contains(&p.picture_structure)
            || p.temporal_reference >= 1024
            || p.intra_dc_precision > 3
            || p.f_code.iter().flatten().any(|v| !matches!(v, 1..=9 | 15))
            || (p.coding_type < 3 && p.f_code[1] != [15; 2])
            || (p.coding_type == 1 && !p.concealment_motion_vectors && p.f_code[0] != [15; 2])
            || (p.picture_structure != 3
                && (p.top_field_first || p.frame_pred_frame_dct || p.progressive_frame))
            || (p.repeat_first_field && !p.progressive_frame)
            || p.chroma_420_type != p.progressive_frame
        {
            return Err(WriteError::InvalidValue);
        }
        let header_bytes = if p.coding_type == 1 { 8 } else { 9 };
        self.reserve(self.padding() + (header_bytes + 9) * 8)?;
        self.start_code(0)?;
        self.write(10, p.temporal_reference.into())?;
        self.write(3, p.coding_type.into())?;
        self.write(16, p.vbv_delay.into())?;
        for _ in 1..p.coding_type {
            self.write(4, 0b0111)?; // full_pel = 0, legacy f_code = 7
        }
        self.write(1, 0)?;
        self.start_code(0xb5)?;
        self.write(4, 8)?;
        for &code in p.f_code.iter().flatten() {
            self.write(4, code.into())?;
        }
        self.write(2, p.intra_dc_precision.into())?;
        self.write(2, p.picture_structure.into())?;
        for flag in [
            p.top_field_first,
            p.frame_pred_frame_dct,
            p.concealment_motion_vectors,
            p.q_scale_type,
            p.intra_vlc_format,
            p.alternate_scan,
            p.repeat_first_field,
            p.chroma_420_type,
            p.progressive_frame,
        ] {
            self.write(1, flag.into())?;
        }
        self.write(1, 0) // no composite display extension
    }

    /// Start a non-scalable slice with no extra data (§6.2.4).
    pub(super) fn slice(&mut self, row: u8, scale: u8) -> Result<()> {
        if !(1..=0xaf).contains(&row) || !(1..=31).contains(&scale) {
            return Err(WriteError::InvalidValue);
        }
        self.reserve(self.padding() + 38)?;
        self.start_code(row)?;
        self.write(5, scale.into())?;
        self.write(1, 0)
    }

    /// The final byte, if partial, is padded with zero bits.
    pub(super) fn finish(self) -> &'a [u8] {
        &self.bytes[..self.bits.div_ceil(8)]
    }
}
