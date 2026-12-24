//! Packetized MPEG-2 I/P pictures to raw I420 in a negotiated GstVideoDecoder pool.
use gst::{BufferFlags, FlowError, FlowSuccess, glib};
use gst_video::{
    VideoCodecFrame, VideoCodecFrameFlags, VideoCodecState, VideoFormat, VideoFrameRef, VideoInfo,
    prelude::*, subclass::prelude::*, video_codec_state::Readable,
};
use mpeg2::video::{DecodeError, Decoder, Sequence};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

struct Session {
    decoder: Decoder,
    input: VideoCodecState<'static, Readable>,
    output: Option<(Sequence, VideoInfo)>,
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
                "Rust MPEG-2 I/P decoder",
                "Codec/Decoder/Video",
                "Decode MPEG-2 I- and P-pictures to I420, skipping B-pictures",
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
}

impl VideoDecoderImpl for VideoDec {
    fn set_format(
        &self,
        input: &VideoCodecState<'static, Readable>,
    ) -> Result<(), gst::LoggableError> {
        *self.session() = Some(Box::new(Session {
            decoder: Decoder::new(),
            input: input.clone(),
            output: None,
        }));
        Ok(())
    }

    fn flush(&self) -> bool {
        if let Some(session) = self.session().as_mut() {
            session.decoder.reset();
        }
        true
    }

    fn sink_event(&self, event: gst::Event) -> bool {
        if let Some(session) = self.session().as_mut() {
            match event.view() {
                gst::EventView::StreamStart(_) => session.decoder.reset(),
                gst::EventView::Gap(_) => session.decoder.discard_reference(),
                _ => {}
            }
        }
        self.parent_sink_event(event)
    }

    fn stop(&self) -> Result<(), gst::ErrorMessage> {
        *self.session() = None;
        self.parent_stop()
    }

    fn handle_frame(&self, mut frame: VideoCodecFrame) -> Result<FlowSuccess, FlowError> {
        // GstVideoDecoder serializes frames with its stream lock. Let go of
        // our mutex before any downstream caps, allocation or buffer calls.
        let obj = self.obj();
        let mut session = self.session().take().ok_or(FlowError::NotNegotiated)?;
        let result = session.decode(&obj, &mut frame);
        *self.session() = Some(session);
        match result {
            Ok(true) => obj.finish_frame(frame),
            Ok(false) => obj.drop_frame(frame),
            Err(error) => {
                obj.release_frame(frame);
                Err(error)
            }
        }
    }
}

impl Session {
    fn decode(
        &mut self,
        obj: &crate::VideoDec,
        frame: &mut VideoCodecFrame,
    ) -> Result<bool, FlowError> {
        let picture = {
            let input = frame.input_buffer().ok_or(FlowError::Error)?;
            if input.flags().contains(BufferFlags::DISCONT) {
                self.decoder.reset();
            }
            // A missing or damaged picture may itself have been a reference.
            // Wait for an independent picture before accepting predictions.
            if input
                .flags()
                .intersects(BufferFlags::CORRUPTED | BufferFlags::GAP)
                || frame.flags().contains(VideoCodecFrameFlags::CORRUPTED)
            {
                self.decoder.discard_reference();
                return Ok(false);
            }
            let map = input.map_readable().map_err(|_| FlowError::Error)?;
            match self.decoder.decode(map.as_slice()) {
                Ok(picture) => picture,
                Err(DecodeError::NotIntra | DecodeError::MissingReference) => return Ok(false),
                Err(DecodeError::Allocation) => {
                    gst::element_error!(
                        obj,
                        gst::ResourceError::NoSpaceLeft,
                        ("Cannot allocate an MPEG-2 picture")
                    );
                    return Err(FlowError::Error);
                }
                Err(error) => {
                    gst::warning!(gst::CAT_RUST, obj = obj, "Dropping MPEG-2 picture: {error}");
                    return Ok(false);
                }
            }
        };
        // The coded picture determines random access even when upstream did
        // not supply DELTA_UNIT. The raw I420 output is always self-contained.
        if picture.picture.coding_type == 1 {
            frame.set_flags(VideoCodecFrameFlags::SYNC_POINT);
        } else {
            frame.unset_flags(VideoCodecFrameFlags::SYNC_POINT);
        }
        let seq = picture.sequence;
        if self.output.as_ref().is_none_or(|(old, _)| old != &seq) {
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
            self.output = Some((seq, info));
        }
        let (_, info) = self.output.as_ref().ok_or(FlowError::NotNegotiated)?;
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
        Ok(true)
    }
}
