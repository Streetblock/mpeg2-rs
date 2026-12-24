//! Packetized MPEG-2 I/P/B pictures to I420 in presentation order.
use gst::{BufferFlags, FlowError, FlowSuccess, glib};
use gst_video::{
    VideoCodecFrame, VideoCodecFrameFlags, VideoCodecState, VideoFormat, VideoFrameRef, VideoInfo,
    prelude::*, subclass::prelude::*, video_codec_state::Readable,
};
use mpeg2::video::{DecodeError, DisplayDecoder, Frame, Sequence};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

struct Session {
    // GstVideoDecoder retains its own reference to each unfinished frame.
    // Keep only the frame number alongside the core's delayed picture.
    decoder: DisplayDecoder<u32>,
    output: Output,
}

struct Output {
    input: VideoCodecState<'static, Readable>,
    negotiated: Option<(Sequence, VideoInfo)>,
}

#[derive(Default)]
pub struct VideoDec(Mutex<Option<Box<Session>>>);

#[glib::object_subclass]
impl ObjectSubclass for VideoDec {
    const NAME: &'static str = "RsMpeg2VideoDec";
    type Type = crate::VideoDec;
    type ParentType = gst_video::VideoDecoder;
}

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
                "Rust MPEG-2 video decoder",
                "Codec/Decoder/Video",
                "Decode MPEG-2 I-, P- and B-pictures to I420 in presentation order",
                "mpeg2-rs contributors",
            )
        });
        Some(&METADATA)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        use gst::{PadDirection::*, PadPresence::Always};
        static PADS: LazyLock<[gst::PadTemplate; 2]> = LazyLock::new(|| {
            let sink = gst::Caps::builder("video/mpeg")
                .field("mpegversion", 2i32)
                .field("systemstream", false)
                .field("parsed", true)
                .build();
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
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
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
        *self.session() = Some(Box::new(Session {
            decoder: DisplayDecoder::new(),
            output: Output {
                input: input.clone(),
                negotiated: None,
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
            gst::EventView::Gap(_) => {
                if self.drain().is_err() {
                    return false;
                }
                if let Some(session) = self.session().as_mut() {
                    session.decoder.discard_reference();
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

impl Session {
    fn reset(&mut self, obj: &crate::VideoDec) {
        if let Some(&id) = self.decoder.pending()
            && let Some(frame) = obj.frame(id as i32)
        {
            obj.release_frame(frame);
        }
        self.decoder.reset();
    }

    fn drain(&mut self, obj: &crate::VideoDec) -> Result<FlowSuccess, FlowError> {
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
        let decoded = {
            let Some(input) = frame.input_buffer() else {
                obj.release_frame(frame);
                return Err(FlowError::Error);
            };
            if input.flags().contains(BufferFlags::DISCONT) {
                self.reset(obj);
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
                return obj.drop_frame(frame);
            }
            let Ok(map) = input.map_readable() else {
                obj.release_frame(frame);
                return Err(FlowError::Error);
            };
            self.decoder.push(map.as_slice(), id)
        };
        match decoded {
            Ok(None) => {
                // A live pipeline may query latency before the first output.
                if let Some(seq) = self.decoder.pending_sequence() {
                    Output::set_latency(obj, seq);
                }
                Ok(FlowSuccess::Ok)
            }
            Ok(Some((ready, picture))) => {
                // A B-picture is ready immediately. When a new anchor
                // arrives, finish the previous anchor with its own PTS.
                let output = if ready == id {
                    frame
                } else {
                    obj.frame(ready as i32).ok_or(FlowError::Error)?
                };
                let flow = self.output.send(obj, output, picture)?;
                // A low-delay sequence can begin without a caps change.
                // Its first picture may have released the previous sequence's
                // final anchor. Deliver both before accepting the next input.
                if self.decoder.pending_sequence().is_some_and(|s| s.low_delay) {
                    self.drain(obj)
                } else {
                    Ok(flow)
                }
            }
            Err(DecodeError::Allocation) => {
                obj.release_frame(frame);
                gst::element_error!(
                    obj,
                    gst::ResourceError::NoSpaceLeft,
                    ("Cannot allocate an MPEG-2 picture")
                );
                Err(FlowError::Error)
            }
            Err(error) => {
                if error != DecodeError::MissingReference {
                    gst::warning!(gst::CAT_RUST, obj = obj, "Dropping MPEG-2 picture: {error}");
                }
                obj.drop_frame(frame)
            }
        }
    }
}

impl Output {
    fn set_latency(obj: &crate::VideoDec, seq: Sequence) {
        let (n, d) = seq.frame_rate;
        let latency = if seq.low_delay {
            gst::ClockTime::ZERO
        } else {
            gst::ClockTime::from_nseconds(1_000_000_000 * u64::from(d) / u64::from(n))
        };
        obj.set_latency(latency, latency);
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
        obj.finish_frame(frame)
    }

    fn write(
        &mut self,
        obj: &crate::VideoDec,
        frame: &mut VideoCodecFrame,
        picture: Frame<'_>,
    ) -> Result<(), FlowError> {
        // The coded picture determines random access even when upstream did
        // not supply DELTA_UNIT. The raw I420 output is always self-contained.
        if picture.picture.coding_type == 1 {
            frame.set_flags(VideoCodecFrameFlags::SYNC_POINT);
        } else {
            frame.unset_flags(VideoCodecFrameFlags::SYNC_POINT);
        }
        let seq = picture.sequence;
        if self.negotiated.as_ref().is_none_or(|(old, _)| old != &seq) {
            Self::set_latency(obj, seq);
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
            let color = seq.color.map(crate::video::colorimetry);
            let info = VideoInfo::builder_from_info(state.info())
                .fps(fraction(seq.frame_rate))
                .colorimetry_if_some(color.as_ref())
                .par_if_some(seq.pixel_aspect_ratio().map(fraction))
                .chroma_site(gst_video::VideoChromaSite::MPEG2)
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
