//! Presentation order for H.262 frame pictures (§6.1.1, Annex C).
use super::{DecodeError, Decoder, Frame, PictureInfo};

/// Decode in coded order and borrow frames in display order.
///
/// Supply one complete access unit and an application tag per call. The tag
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
///         if let Some((pts, frame)) = decoder.push(unit, pts)? {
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
        }
    }

    /// Discard headers, references and delayed output, retaining capacity.
    /// Use this on a seek or an input discontinuity.
    pub fn reset(&mut self) {
        self.pending = None;
        self.decoder.reset();
    }

    /// Invalidate prediction after loss. Completed output remains drainable.
    pub fn discard_reference(&mut self) {
        self.decoder.discard_reference();
    }

    /// Tag of the delayed reference picture, if any.
    pub fn pending(&self) -> Option<&T> {
        self.pending.as_ref().map(|(tag, _)| tag)
    }

    /// Format of the delayed reference picture. When switching to a
    /// low-delay sequence, [`Self::push`] may first return the last picture
    /// of the old sequence. If this reports `low_delay`, [`Self::drain`]
    /// can immediately deliver the first picture of the new sequence.
    pub fn pending_sequence(&self) -> Option<super::Sequence> {
        self.pending.as_ref().map(|(_, info)| info.sequence)
    }

    /// Decode one picture. A B-picture is ready immediately. An I- or
    /// P-picture releases the previous reference for display. In a low-delay
    /// sequence pictures are ready immediately if no older output is pending.
    /// A rejected input consumes its tag but never overwrites pending output.
    pub fn push(&mut self, data: &[u8], tag: T) -> Result<Option<(T, Frame<'_>)>, DecodeError> {
        let info = self.decoder.reconstruct(data, false)?;
        if info.picture.coding_type == 3 {
            return Ok(Some((tag, info.frame(&self.decoder.b_pixels))));
        }
        if info.sequence.low_delay && self.pending.is_none() {
            return Ok(Some((tag, info.frame(&self.decoder.latest))));
        }
        Ok(self
            .pending
            .replace((tag, info))
            .map(|(tag, prior)| (tag, prior.frame(&self.decoder.previous))))
    }

    /// Return the final delayed reference exactly once. Use when no more
    /// B-pictures preceding it can arrive. Prediction state is retained.
    pub fn drain(&mut self) -> Option<(T, Frame<'_>)> {
        self.pending
            .take()
            .map(|(tag, info)| (tag, info.frame(&self.decoder.latest)))
    }
}
