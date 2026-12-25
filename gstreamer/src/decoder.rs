//! Packetized MPEG-1/2 pictures to I420 in presentation order.
use gst::{BufferFlags, FlowError, FlowSuccess, glib};
use gst_video::{
    VideoCodecFrame, VideoCodecFrameFlags, VideoCodecState, VideoFormat, VideoFrameRef, VideoInfo,
    prelude::*, subclass::prelude::*, video_codec_state::Readable,
};
use mpeg2::video::{DecodeError, DisplayDecoder, Frame, MAX_PICTURE_BYTES, Sequence};
use std::sync::{
    LazyLock, Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, Ordering},
};

struct Session {
    // GstVideoDecoder retains its own reference to each unfinished frame.
    // The core retains just the numbers of the delayed anchor and first field.
    decoder: DisplayDecoder<u32>,
    output: Output,
}

struct Output {
    input: VideoCodecState<'static, Readable>,
    negotiated: Option<(Sequence, VideoInfo)>,
    next_pts: Option<NextPts>,
}

#[derive(Clone, Copy)]
enum NextPts {
    SegmentStart(gst::ClockTime),
    Interpolated {
        time: gst::ClockTime,
        rate: (u32, u32),
        remainder: u64,
    },
}

#[derive(Default, glib::Properties)]
#[properties(wrapper_type = crate::VideoDec)]
pub struct VideoDec {
    session: Mutex<Option<Box<Session>>>,
    #[property(
        get, set,
        builder().mutable_ready().blurb("Decode reserved MPEG-2 aspect codes with square pixels on raw output")
    )]
    allow_reserved_aspect_ratio: AtomicBool,
}

#[glib::object_subclass]
impl ObjectSubclass for VideoDec {
    const NAME: &'static str = "RsMpeg2VideoDec";
    type Type = crate::VideoDec;
    type ParentType = gst_video::VideoDecoder;
}

#[glib::derived_properties]
impl ObjectImpl for VideoDec {
    fn constructed(&self) {
        self.parent_constructed();
        self.obj().set_packetized(true);
        self.obj().set_needs_format(true);
    }
}

impl GstObjectImpl for VideoDec {}

impl ElementImpl for VideoDec {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static METADATA: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new(
                "Rust MPEG-1/2 video decoder",
                "Codec/Decoder/Video",
                "Decode MPEG-1/2 video to I420 in presentation order",
                "mpeg2-rs contributors",
            )
        });
        Some(&METADATA)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        use gst::{PadDirection::*, PadPresence::Always};
        static PADS: LazyLock<[gst::PadTemplate; 2]> = LazyLock::new(|| {
            let sink = crate::video::template_caps().field("parsed", true).build();
            let src = gst_video::VideoCapsBuilder::new()
                .format(VideoFormat::I420)
                .build();
            [
                gst::PadTemplate::new("sink", Sink, Always, &sink).expect("fixed sink template"),
                gst::PadTemplate::new("src", Src, Always, &src).expect("fixed source template"),
            ]
        });
        PADS.as_ref()
    }
}

impl VideoDec {
    fn session(&self) -> MutexGuard<'_, Option<Box<Session>>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // GstVideoDecoder serializes frames with its stream lock. Never hold
    // the session mutex across negotiation, buffer allocation or a push.
    fn process(&self, frame: Option<VideoCodecFrame>) -> Result<FlowSuccess, FlowError> {
        let obj = self.obj();
        let Some(mut session) = self.session().take() else {
            if let Some(frame) = frame {
                obj.release_frame(frame);
                return Err(FlowError::NotNegotiated);
            }
            return Ok(FlowSuccess::Ok);
        };
        let result = match frame {
            Some(frame) => session.submit(&obj, frame),
            None => session.drain(&obj),
        };
        if result.is_err() {
            session.reset(&obj);
        }
        *self.session() = Some(session);
        result
    }

    fn reset(&self) {
        let Some(mut session) = self.session().take() else {
            return;
        };
        session.reset(&self.obj());
        *self.session() = Some(session);
    }
}

impl VideoDecoderImpl for VideoDec {
    fn set_format(
        &self,
        input: &VideoCodecState<'static, Readable>,
    ) -> Result<(), gst::LoggableError> {
        // Finish the old sequence before switching the input caps used
        // for output negotiation. The base class may already have drained.
        self.drain().map_err(|error| {
            gst::loggable_error!(gst::CAT_RUST, "Cannot drain before format change: {error}")
        })?;
        let mut session = self.session();
        let next_pts = session.as_ref().and_then(|s| s.output.next_pts);
        *session = Some(Box::new(Session {
            decoder: if self.allow_reserved_aspect_ratio.load(Ordering::Relaxed) {
                DisplayDecoder::new().allow_reserved_aspect_ratio()
            } else {
                DisplayDecoder::new()
            },
            output: Output {
                input: input.clone(),
                negotiated: None,
                next_pts,
            },
        }));
        Ok(())
    }

    fn flush(&self) -> bool {
        self.reset();
        true
    }

    fn sink_event(&self, event: gst::Event) -> bool {
        match event.view() {
            gst::EventView::StreamStart(_) => self.reset(),
            gst::EventView::Segment(e) => {
                if let Some(session) = self.session().as_mut() {
                    session.output.next_pts = e
                        .segment()
                        .downcast_ref::<gst::ClockTime>()
                        .filter(|s| s.rate() > 0.0)
                        .and_then(|s| s.start())
                        .map(NextPts::SegmentStart);
                }
            }
            gst::EventView::Gap(_) => {
                if self.drain().is_err() {
                    return false;
                }
                if let Some(session) = self.session().as_mut() {
                    session.decoder.discard_reference();
                    session.output.next_pts = None;
                }
            }
            _ => {}
        }
        self.parent_sink_event(event)
    }

    fn stop(&self) -> Result<(), gst::ErrorMessage> {
        *self.session() = None;
        self.parent_stop()
    }

    fn handle_frame(&self, frame: VideoCodecFrame) -> Result<FlowSuccess, FlowError> {
        self.process(Some(frame))
    }

    fn drain(&self) -> Result<FlowSuccess, FlowError> {
        self.process(None)
    }

    fn finish(&self) -> Result<FlowSuccess, FlowError> {
        self.drain()
    }
}

// mpegvideoparse can keep zero stuffing after sequence_end_code (H.262
// §6.2.2). Never trim a slice or search beyond the size of one field pair.
fn without_sequence_padding(data: &[u8]) -> &[u8] {
    if data.len() <= 2 * MAX_PICTURE_BYTES
        && data.last() == Some(&0)
        && let Some(end) = data.iter().rposition(|&b| b != 0)
        && data[..=end].ends_with(&[0, 0, 1, 0xb7])
    {
        return &data[..=end];
    }
    data
}

impl Session {
    fn release(obj: &crate::VideoDec, id: u32) {
        if let Some(frame) = obj.frame(id as i32) {
            obj.release_frame(frame);
        }
    }

    fn reset(&mut self, obj: &crate::VideoDec) {
        if let Some(&id) = self.decoder.pending() {
            Self::release(obj, id);
        }
        if let Some(&id) = self.decoder.pending_field() {
            Self::release(obj, id);
        }
        self.decoder.reset();
        self.output.next_pts = None;
    }

    fn drain(&mut self, obj: &crate::VideoDec) -> Result<FlowSuccess, FlowError> {
        if let Some(&id) = self.decoder.pending_field() {
            Self::release(obj, id);
        }
        let Some((id, picture)) = self.decoder.drain() else {
            return Ok(FlowSuccess::Ok);
        };
        let frame = obj.frame(id as i32).ok_or(FlowError::Error)?;
        self.output.send(obj, frame, picture)
    }

    fn submit(
        &mut self,
        obj: &crate::VideoDec,
        frame: VideoCodecFrame,
    ) -> Result<FlowSuccess, FlowError> {
        let id = frame.system_frame_number();
        let first;
        let (decoded, sequence_end) = {
            let Some(input) = frame.input_buffer() else {
                obj.release_frame(frame);
                return Err(FlowError::Error);
            };
            if input.flags().contains(BufferFlags::DISCONT) {
                // The first buffer of a new segment commonly has DISCONT.
                let start = self
                    .output
                    .next_pts
                    .filter(|p| matches!(p, NextPts::SegmentStart(_)));
                self.reset(obj);
                self.output.next_pts = start;
            }
            // Deliver the last known-good picture before a gap, then
            // invalidate prediction until an independent reference arrives.
            if input
                .flags()
                .intersects(BufferFlags::CORRUPTED | BufferFlags::GAP)
                || frame.flags().contains(VideoCodecFrameFlags::CORRUPTED)
            {
                if let Err(error) = self.drain(obj) {
                    obj.release_frame(frame);
                    return Err(error);
                }
                self.decoder.discard_reference();
                self.output.next_pts = None;
                return obj.drop_frame(frame);
            }
            let Ok(map) = input.map_readable() else {
                obj.release_frame(frame);
                return Err(FlowError::Error);
            };
            // The upstream parser may packetize one field per buffer or
            // bundle both fields under a single system frame number.
            first = self.decoder.pending_field().copied();
            let coded = without_sequence_padding(map.as_slice());
            let result = self.decoder.push(coded, id);
            let end = result.is_ok() && coded.ends_with(&[0, 0, 1, 0xb7]);
            (result, end)
        };
        let flow = match decoded {
            Ok(None) => {
                // A live pipeline may query latency before the first output.
                if let Some(seq) = self.decoder.pending_sequence() {
                    Output::set_latency(obj, seq, false);
                }
                Ok(FlowSuccess::Ok)
            }
            Ok(Some((ready, picture))) => {
                // A B-picture is ready immediately. When a new anchor
                // arrives, finish the previous anchor with its own PTS.
                let output = if ready == id {
                    Some(frame)
                } else {
                    obj.frame(ready as i32)
                };
                output.ok_or(FlowError::Error).and_then(|mut output| {
                    if first == Some(ready) {
                        output.set_duration(Output::frame_period(picture.sequence));
                    }
                    self.output.send(obj, output, picture)
                })
            }
            Err(DecodeError::Allocation) => {
                obj.release_frame(frame);
                gst::element_error!(
                    obj,
                    gst::ResourceError::NoSpaceLeft,
                    ("Cannot allocate an MPEG video picture")
                );
                Err(FlowError::Error)
            }
            Err(error) => {
                self.output.next_pts = None;
                if error != DecodeError::MissingReference {
                    gst::warning!(
                        gst::CAT_RUST,
                        obj = obj,
                        "Dropping MPEG video picture: {error}"
                    );
                }
                obj.drop_frame(frame)
            }
        };
        if let Some(first) = first {
            // A pair inherits the first field's PTS and spans two display
            // periods. Update a delayed pair before it can be drained.
            if self.decoder.pending() == Some(&first)
                && let Some(seq) = self.decoder.pending_sequence()
                && let Some(mut anchor) = obj.frame(first as i32)
            {
                anchor.set_duration(Output::frame_period(seq));
            }
            // The second field no longer owns an output. A damaged pair or
            // new sequence can also leave the first field unclaimed.
            for number in [first, id] {
                if self.decoder.pending() != Some(&number)
                    && self.decoder.pending_field() != Some(&number)
                {
                    Self::release(obj, number);
                }
            }
        }
        // A sequence end releases the last anchor even if the transport
        // stays open. No later B-picture can precede this anchor.
        // A low-delay or MPEG-1 D-only sequence can begin without a caps
        // change. Its first picture may have released the last old anchor.
        if flow.is_ok()
            && (sequence_end
                || self.decoder.pending_sequence().is_some_and(|s| s.low_delay)
                || self
                    .decoder
                    .pending_picture()
                    .is_some_and(|p| p.coding_type == 4))
        {
            self.drain(obj)
        } else {
            flow
        }
    }
}

impl Output {
    fn frame_period(seq: Sequence) -> gst::ClockTime {
        let (n, d) = seq.frame_rate;
        gst::ClockTime::from_nseconds(1_000_000_000 * u64::from(d) / u64::from(n))
    }

    fn set_latency(obj: &crate::VideoDec, seq: Sequence, d_only: bool) {
        let latency = if seq.low_delay || d_only {
            gst::ClockTime::ZERO
        } else {
            Self::frame_period(seq)
        };
        if obj.latency() != (latency, Some(latency)) {
            obj.set_latency(latency, latency);
        }
    }

    fn send(
        &mut self,
        obj: &crate::VideoDec,
        mut frame: VideoCodecFrame,
        picture: Frame<'_>,
    ) -> Result<FlowSuccess, FlowError> {
        if let Err(error) = self.write(obj, &mut frame, picture) {
            obj.release_frame(frame);
            return Err(error);
        }
        self.timestamp(&mut frame, &picture);
        obj.finish_frame(frame)
    }

    fn timestamp(&mut self, frame: &mut VideoCodecFrame, picture: &Frame<'_>) {
        let rate = picture.sequence.frame_rate;
        let mut carry = 0;
        // For untimed ES input the base class would start at the segment
        // but advance by its fixed frame period, ignoring repetitions.
        // Use this fallback only once, never to restart after a gap.
        if frame.pts().is_none() {
            match self.next_pts {
                Some(NextPts::SegmentStart(start)) if frame.dts().is_none() => frame.set_pts(start),
                Some(NextPts::Interpolated {
                    time,
                    rate: previous,
                    remainder,
                }) => {
                    frame.set_pts(time);
                    if previous == rate {
                        carry = remainder;
                    }
                }
                _ => {}
            }
        }
        // At fractional rates a sequence of individually truncated parser
        // durations drifts. Carry the remainder in display order, resetting
        // at explicit timestamps, rate changes and non-nominal durations.
        let (nominal, fraction) = crate::video::picture_duration(picture.sequence, picture.picture);
        let (duration, remainder) = match frame.duration() {
            Some(d) if !picture.picture.repeat_first_field && d != nominal => (d, 0),
            _ => {
                let total = carry + fraction;
                let n = u64::from(rate.0);
                (
                    nominal + gst::ClockTime::from_nseconds(total / n),
                    total % n,
                )
            }
        };
        frame.set_duration(duration);
        self.next_pts = frame
            .pts()
            .or(frame.dts())
            .and_then(|pts| pts.checked_add(duration))
            .map(|time| NextPts::Interpolated {
                time,
                rate,
                remainder,
            });
    }

    fn write(
        &mut self,
        obj: &crate::VideoDec,
        frame: &mut VideoCodecFrame,
        picture: Frame<'_>,
    ) -> Result<(), FlowError> {
        // The coded picture determines random access even when upstream did
        // not supply DELTA_UNIT. The raw I420 output is always self-contained.
        if matches!(picture.picture.coding_type, 1 | 4) {
            frame.set_flags(VideoCodecFrameFlags::SYNC_POINT);
        } else {
            frame.unset_flags(VideoCodecFrameFlags::SYNC_POINT);
        }
        let seq = picture.sequence;
        let changed = self.negotiated.as_ref().is_none_or(|(old, _)| old != &seq);
        let d_only = picture.picture.coding_type == 4;
        if changed || d_only {
            Self::set_latency(obj, seq, d_only);
        }
        if changed {
            let mut state = obj.set_interlaced_output_state(
                VideoFormat::I420,
                if seq.progressive_sequence {
                    gst_video::VideoInterlaceMode::Progressive
                } else {
                    gst_video::VideoInterlaceMode::Mixed
                },
                u32::from(seq.width),
                u32::from(seq.height),
                Some(&self.input),
            )?;
            let fraction = |(n, d): (u32, u32)| gst::Fraction::new(n as i32, d as i32);
            // GStreamer 1.24 also resets chroma-site when it has to infer
            // colorimetry. Signal the SD I420 default explicitly if neither
            // the sequence nor the input caps provide a usable YUV matrix.
            use gst_video::VideoColorMatrix as Matrix;
            let color = seq
                .color
                .map(crate::video::colorimetry)
                .into_iter()
                .chain([state.info().colorimetry()])
                .find(|c| !matches!(c.matrix(), Matrix::Unknown | Matrix::Rgb))
                .unwrap_or_else(|| {
                    gst_video::VideoColorimetry::new(
                        gst_video::VideoColorRange::Range16_235,
                        Matrix::Bt601,
                        gst_video::VideoTransferFunction::Bt601,
                        gst_video::VideoColorPrimaries::Smpte170m,
                    )
                });
            // Do not inherit a guessed MPEG-1 ratio from an upstream parser
            // for a reserved MPEG-2 code. Raw video defaults to square pixels.
            let par = crate::video::pixel_aspect_ratio(seq).unwrap_or_else(|| {
                gst::warning!(
                    gst::CAT_RUST,
                    obj = obj,
                    "Unknown MPEG-2 aspect code {}, using square pixels for raw output",
                    seq.aspect_ratio_code
                );
                gst::Fraction::new(1, 1)
            });
            let info = VideoInfo::builder_from_info(state.info())
                .fps(fraction(seq.frame_rate))
                .colorimetry(&color)
                .par(par)
                // MPEG-1 centres chroma horizontally, MPEG-2 cosites it
                // with the left luma column (H.262 Annex D.9.4).
                .chroma_site(if seq.profile_and_level.is_some() {
                    gst_video::VideoChromaSite::MPEG2
                } else {
                    gst_video::VideoChromaSite::JPEG
                })
                .build()
                .map_err(|_| FlowError::NotNegotiated)?;
            state.set_info(info.clone());
            obj.negotiate(state)?;
            self.negotiated = Some((seq, info));
        }
        let (_, info) = self.negotiated.as_ref().ok_or(FlowError::NotNegotiated)?;
        obj.allocate_output_frame(frame, None)?;
        let buffer = frame.output_buffer_mut().ok_or(FlowError::Error)?;
        crate::video::set_field_flags(buffer, picture.picture);
        let mut output =
            VideoFrameRef::from_buffer_ref_writable(buffer, info).map_err(|_| FlowError::Error)?;
        // Coded macroblocks and the downstream pool can have different padding.
        // Respect GstVideoMeta strides and write just the visible samples.
        for (i, plane) in [picture.y, picture.cb, picture.cr].into_iter().enumerate() {
            let width = plane.width();
            let height = plane.height();
            let stride = output
                .plane_stride()
                .get(i)
                .and_then(|&s| usize::try_from(s).ok())
                .filter(|&s| s >= width)
                .ok_or(FlowError::Error)?;
            let target = output
                .plane_data_mut(i as u32)
                .map_err(|_| FlowError::Error)?;
            let size = height.checked_mul(stride).ok_or(FlowError::Error)?;
            let target = target.get_mut(..size).ok_or(FlowError::Error)?;
            if stride == width && plane.stride() == width {
                target.copy_from_slice(plane.data().get(..size).ok_or(FlowError::Error)?);
            } else {
                for (row, samples) in target.chunks_exact_mut(stride).zip(plane.rows()) {
                    row[..width].copy_from_slice(samples);
                    row[width..].fill(0);
                }
            }
        }
        Ok(())
    }
}
