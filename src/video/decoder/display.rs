//! Presentation order for H.262 frames and paired fields (§6.1.1, Annex C).
use super::{DecodeError, Decoder, Frame, MacroblockBits, PictureInfo, PredictionCounts};

/// Decode in coded order and borrow frames in display order.
///
/// Supply one frame, a single field or a field pair and a tag per call. The tag
/// (for example a presentation timestamp) follows the picture, even across a
/// group boundary. Use `()` if no tag is needed. The decoder holds at most
/// one output back, borrowing the same storage used for motion compensation.
/// Call [`Self::drain`] at end of input, including after a sequence end code.
///
/// ```
/// use mpeg2::video::{DecodeError, DisplayDecoder, Frame};
/// fn play<'a>(
///     pictures: impl Iterator<Item = (&'a [u8], u64)>,
///     mut display: impl FnMut(u64, Frame<'_>),
/// ) -> Result<(), DecodeError> {
///     let mut decoder = DisplayDecoder::new();
///     for (unit, pts) in pictures {
///         match decoder.push(unit, pts) {
///             Ok(Some((pts, frame))) => display(pts, frame),
///             Ok(None) | Err(DecodeError::MissingReference) => continue,
///             Err(error) => return Err(error),
///         }
///         // At a sequence switch, both the old and new picture can be ready.
///         if (decoder.pending_sequence().is_some_and(|s| s.low_delay)
///             || decoder.pending_picture().is_some_and(|p| p.coding_type == 4))
///             && let Some((pts, frame)) = decoder.drain()
///         {
///             display(pts, frame);
///         }
///     }
///     if let Some((pts, frame)) = decoder.drain() {
///         display(pts, frame);
///     }
///     Ok(())
/// }
/// ```
pub struct DisplayDecoder<T = ()> {
    decoder: Decoder,
    // Always describes decoder.latest, even when a failed decode has
    // invalidated that picture for prediction. No frame storage is copied.
    pending: Option<(T, PictureInfo)>,
    first_tag: Option<T>,
}

impl<T> Default for DisplayDecoder<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> DisplayDecoder<T> {
    /// Start with empty sequence, prediction and output state.
    pub fn new() -> Self {
        Self {
            decoder: Decoder::new(),
            pending: None,
            first_tag: None,
        }
    }

    /// Decode pictures with reserved MPEG-2 aspect codes. This opt-in
    /// survives a reset. See [`crate::video::Parser::allow_reserved_aspect_ratio`].
    ///
    /// ```
    /// use mpeg2::video::{Parser, DisplayDecoder};
    /// let parser = Parser::new().allow_reserved_aspect_ratio();
    /// let decoder = DisplayDecoder::<u64>::new().allow_reserved_aspect_ratio();
    /// ```
    #[must_use]
    pub fn allow_reserved_aspect_ratio(mut self) -> Self {
        self.decoder = self.decoder.allow_reserved_aspect_ratio();
        self
    }

    /// Enable [`Decoder::check_prediction_counts`] before feeding pictures.
    ///
    /// ```
    /// use mpeg2::video::DisplayDecoder;
    /// let decoder = DisplayDecoder::<()>::new().check_prediction_counts();
    /// assert_eq!(decoder.prediction_counts().unwrap().macroblocks, 0);
    /// ```
    #[must_use]
    pub fn check_prediction_counts(mut self) -> Self {
        self.decoder = self.decoder.check_prediction_counts();
        self
    }

    /// Report for the last **input**, even when [`Self::push`] returns an
    /// older frame or no frame. Draining output leaves this report intact.
    pub fn prediction_counts(&self) -> Option<PredictionCounts> {
        self.decoder.prediction_counts()
    }

    /// See [`Decoder::macroblock_bits`]. This follows the coded input, even
    /// when a different frame is returned in display order.
    ///
    /// ```
    /// use mpeg2::video::DisplayDecoder;
    /// let decoder = DisplayDecoder::<()>::new().check_prediction_counts();
    /// assert_eq!(decoder.macroblock_bits().unwrap().coded, 0);
    /// ```
    pub fn macroblock_bits(&self) -> Option<MacroblockBits> {
        self.decoder.macroblock_bits()
    }

    /// Discard headers, references and delayed output, retaining capacity.
    /// Use this on a seek or an input discontinuity.
    pub fn reset(&mut self) {
        self.pending = None;
        self.first_tag = None;
        self.decoder.reset();
    }

    /// Invalidate prediction and partial refresh after loss. Completed
    /// output remains drainable. See [`Decoder::discard_reference`].
    pub fn discard_reference(&mut self) {
        self.first_tag = None;
        self.decoder.discard_reference();
    }

    /// Tag of the delayed reference picture, if any.
    pub fn pending(&self) -> Option<&T> {
        self.pending.as_ref().map(|(tag, _)| tag)
    }

    /// Tag of a first field awaiting its partner. This can coexist with
    /// a complete reference waiting for display in [`Self::pending`].
    pub fn pending_field(&self) -> Option<&T> {
        self.first_tag.as_ref()
    }

    /// Coding parameters of a completed picture waiting for display.
    pub fn pending_picture(&self) -> Option<super::Picture> {
        self.pending.as_ref().map(|(_, info)| info.picture)
    }

    /// Format of the delayed reference picture. When switching to a
    /// low-delay sequence, [`Self::push`] may first return the last picture
    /// of the old sequence. If this reports `low_delay`, [`Self::drain`]
    /// can immediately deliver the first picture of the new sequence.
    pub fn pending_sequence(&self) -> Option<super::Sequence> {
        self.pending.as_ref().map(|(_, info)| info.sequence)
    }

    /// Decode one picture. A B-picture is ready immediately. An I- or
    /// P-picture releases the previous reference for display. MPEG-1 D
    /// pictures and low-delay pictures are ready immediately if no older
    /// output is pending.
    /// The first field of a pair returns `None`. Its tag follows the woven
    /// frame and the second tag is dropped. A rejected input discards any
    /// unpaired field but never overwrites completed pending output.
    /// While gradual MPEG-2 intra refresh is in progress, continue feeding
    /// pictures after [`DecodeError::MissingReference`]. Only a complete
    /// picture can acquire a presentation tag and become pending output.
    pub fn push(&mut self, data: &[u8], tag: T) -> Result<Option<(T, Frame<'_>)>, DecodeError> {
        // A new sequence or group can replace an abandoned first field.
        let first = self
            .first_tag
            .take()
            .filter(|_| data.starts_with(&[0, 0, 1, 0]));
        let Some(info) = self.decoder.reconstruct(data, false)? else {
            self.first_tag = Some(tag);
            return Ok(None);
        };
        let tag = if info.picture.picture_structure != 3 {
            first.unwrap_or(tag)
        } else {
            tag
        };
        if info.picture.coding_type == 3 {
            return Ok(Some((tag, info.frame(&self.decoder.b_pixels))));
        }
        if (info.sequence.low_delay || info.picture.coding_type == 4) && self.pending.is_none() {
            return Ok(Some((tag, info.frame(&self.decoder.latest))));
        }
        Ok(self
            .pending
            .replace((tag, info))
            .map(|(tag, prior)| (tag, prior.frame(&self.decoder.previous))))
    }

    /// Return the final delayed reference exactly once. Use when no more
    /// B-pictures preceding it can arrive. Drop any unpaired field and
    /// retain completed references.
    pub fn drain(&mut self) -> Option<(T, Frame<'_>)> {
        self.first_tag = None;
        self.decoder.first_field = None;
        self.pending
            .take()
            .map(|(tag, info)| (tag, info.frame(&self.decoder.latest)))
    }
}
