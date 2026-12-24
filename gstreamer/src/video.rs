//! Frame MPEG-1/2 elementary video with the storage and scheduling of GstBaseParse.
use gst::{BufferFlags, ClockTime, Fraction, glib};
use gst_base::{BaseParseFrame, BaseParseFrameFlags, prelude::*, subclass::prelude::*};
use mpeg2::video::{AccessUnit, Color, Parser, Sequence, Step};
use std::sync::{
    LazyLock, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
struct State {
    parser: Parser,
    negotiated: Option<Sequence>,
}

#[derive(Default, glib::Properties)]
#[properties(wrapper_type = crate::VideoParse)]
pub struct VideoParse {
    state: Mutex<State>,
    #[property(
        get, set,
        builder().mutable_ready().blurb("Keep reserved MPEG-2 aspect codes without signalling a pixel aspect ratio")
    )]
    allow_reserved_aspect_ratio: AtomicBool,
}

#[glib::object_subclass]
impl ObjectSubclass for VideoParse {
    const NAME: &'static str = "RsMpeg2VideoParse";
    type Type = crate::VideoParse;
    type ParentType = gst_base::BaseParse;
}

#[glib::derived_properties]
impl ObjectImpl for VideoParse {}
impl GstObjectImpl for VideoParse {}

pub(super) fn template_caps() -> gst::caps::Builder<gst::caps::NoFeature> {
    gst::Caps::builder("video/mpeg")
        .field("mpegversion", gst::IntRange::new(1i32, 2))
        .field("systemstream", false)
}

impl ElementImpl for VideoParse {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static METADATA: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new(
                "Rust MPEG-1/2 video parser",
                "Codec/Parser/Video",
                "Frame MPEG-1/2 elementary video and report sequence changes",
                "mpeg2-rs contributors",
            )
        });
        Some(&METADATA)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        use gst::{PadDirection::*, PadPresence::Always};
        static PADS: LazyLock<[gst::PadTemplate; 2]> = LazyLock::new(|| {
            let sink = template_caps().build();
            let src = template_caps().field("parsed", true).build();
            [
                gst::PadTemplate::new("sink", Sink, Always, &sink).unwrap(),
                gst::PadTemplate::new("src", Src, Always, &src).unwrap(),
            ]
        });
        PADS.as_ref()
    }
}

impl BaseParseImpl for VideoParse {
    fn start(&self) -> Result<(), gst::ErrorMessage> {
        self.parent_start()?;
        let mut state = State::default();
        if self.allow_reserved_aspect_ratio.load(Ordering::Relaxed) {
            state.parser = state.parser.allow_reserved_aspect_ratio();
        }
        *self.state.lock().unwrap() = state;
        let obj = self.obj();
        obj.set_min_frame_size(4);
        // Presentation order can differ from decoding order for B pictures.
        obj.set_pts_interpolation(false);
        obj.set_infer_ts(false);
        Ok(())
    }

    fn sink_event(&self, event: gst::Event) -> bool {
        if matches!(
            event.view(),
            gst::EventView::FlushStop(_) | gst::EventView::StreamStart(_)
        ) {
            let mut state = self.state.lock().unwrap();
            state.parser.reset();
            state.negotiated = None;
        }
        self.parent_sink_event(event)
    }

    fn handle_frame(
        &self,
        mut frame: BaseParseFrame,
    ) -> Result<(gst::FlowSuccess, u32), gst::FlowError> {
        let obj = self.obj();
        let eof = obj.is_draining();
        let (unit, changed) = {
            let buffer = frame.buffer().ok_or(gst::FlowError::Error)?;
            let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
            let mut state = self.state.lock().unwrap();
            if frame.flags().contains(BaseParseFrameFlags::NEW_FRAME) {
                state.parser.discard_partial();
            }
            match state.parser.parse(map.as_slice(), eof) {
                Step::NeedMore => return Ok((gst::FlowSuccess::Ok, 0)),
                Step::Skip { size, .. } => return Ok((gst::FlowSuccess::Ok, size as u32)),
                Step::Picture(unit) => (unit, state.negotiated != Some(unit.sequence)),
            }
        };
        // Never hold the parser lock across negotiation or a downstream push.
        if changed {
            let sequence = unit.sequence;
            let rate = fraction(sequence.frame_rate);
            let caps = output_caps(sequence, rate);
            if !obj.src_pad().push_event(gst::event::Caps::new(&caps)) {
                return Err(gst::FlowError::NotNegotiated);
            }
            obj.set_frame_rate(rate, 0, 0);
            self.state.lock().unwrap().negotiated = Some(sequence);
        }
        if unit.picture_offset != 0 {
            // BaseParse looks strictly before the offset. Include a PES
            // timestamp attached to the first byte of the picture prefix.
            obj.set_ts_at_offset(unit.picture_offset + 1);
        }
        let buffer = frame.buffer_mut().ok_or(gst::FlowError::Error)?;
        set_picture_metadata(buffer, unit);
        obj.finish_frame(frame, unit.size as u32)
            .map(|flow| (flow, 0))
    }
}

fn fraction((n, d): (u32, u32)) -> Fraction {
    // H.262 dimensions and rates fit comfortably in a signed GStreamer fraction.
    Fraction::new(n as i32, d as i32)
}

// A complete MPEG-2 sequence always carries profile_and_level_indication.
// MPEG-1 signals pel aspect ratio instead of display aspect ratio (H.262 D.9.8).
pub(super) fn pixel_aspect_ratio(seq: Sequence) -> Option<Fraction> {
    if seq.profile_and_level.is_some() {
        seq.pixel_aspect_ratio()
    } else {
        seq.mpeg1_pixel_aspect_ratio()
    }
    .map(fraction)
}

fn output_caps(seq: Sequence, rate: Fraction) -> gst::Caps {
    let mut caps = gst::Caps::builder("video/mpeg")
        .field(
            "mpegversion",
            if seq.profile_and_level.is_some() {
                2i32
            } else {
                1
            },
        )
        .field("systemstream", false)
        .field("parsed", true)
        .field("width", i32::from(seq.width))
        .field("height", i32::from(seq.height))
        .field("framerate", rate)
        .field(
            "interlace-mode",
            if seq.progressive_sequence {
                "progressive"
            } else {
                "mixed"
            },
        );
    if let Some(par) = pixel_aspect_ratio(seq) {
        caps = caps.field("pixel-aspect-ratio", par);
    }
    // H.262 §8.2. Escape combinations do not follow the regular bit layout.
    if let Some(code @ 0..=127) = seq.profile_and_level {
        let profile = match code >> 4 {
            1 => Some("high"),
            2 => Some("spatial"),
            3 => Some("snr"),
            4 => Some("main"),
            5 => Some("simple"),
            _ => None,
        };
        let level = match code & 15 {
            4 => Some("high"),
            6 => Some("high-1440"),
            8 => Some("main"),
            10 => Some("low"),
            _ => None,
        };
        if let Some(name) = profile {
            caps = caps.field("profile", name);
        }
        if let Some(name) = level {
            caps = caps.field("level", name);
        }
    }
    if let Some(c) = seq.color {
        caps = caps.field("colorimetry", colorimetry(c).to_string());
    }
    caps.build()
}

// H.262 Tables 6-7..6-9 use the ISO colour description codes.
pub(super) fn colorimetry(c: Color) -> gst_video::VideoColorimetry {
    use gst_video::{
        VideoColorMatrix, VideoColorPrimaries, VideoColorRange, VideoTransferFunction,
    };
    gst_video::VideoColorimetry::new(
        VideoColorRange::Range16_235,
        VideoColorMatrix::from_iso(c.matrix.into()),
        VideoTransferFunction::from_iso(c.transfer.into()),
        VideoColorPrimaries::from_iso(c.primaries.into()),
    )
}

pub(super) fn set_field_flags(buffer: &mut gst::BufferRef, pic: mpeg2::video::Picture) {
    use gst_video::{VideoBufferFlags as Flags, prelude::VideoBufferExt};
    let field = pic.picture_structure != 3;
    let mut flags = Flags::empty();
    flags.set(Flags::INTERLACED, !pic.progressive_frame);
    flags.set(
        Flags::TFF,
        pic.picture_structure == 1 || (!field && pic.top_field_first),
    );
    flags.set(Flags::RFF, pic.repeat_first_field);
    flags.set(Flags::ONEFIELD, field);
    buffer.unset_video_flags(Flags::INTERLACED | Flags::TFF | Flags::RFF | Flags::ONEFIELD);
    buffer.set_video_flags(flags);
}

fn set_picture_metadata(buffer: &mut gst::BufferRef, unit: AccessUnit) {
    let pic = unit.picture;
    set_field_flags(buffer, pic);
    buffer.unset_flags(BufferFlags::DELTA_UNIT);
    buffer.set_flags(BufferFlags::MARKER);
    if !matches!(pic.coding_type, 1 | 4) {
        buffer.set_flags(BufferFlags::DELTA_UNIT);
    }

    buffer.set_duration(picture_duration(unit.sequence, pic).0);
}

// H.262 §§6.3.10 and 7.12. Return whole nanoseconds and the remainder
// in units of 1 / frame_rate_numerator ns. Only the decoder knows the
// presentation order in which to accumulate the fractional parts.
pub(super) fn picture_duration(seq: Sequence, pic: mpeg2::video::Picture) -> (ClockTime, u64) {
    let periods = if pic.picture_structure != 3 {
        1
    } else if !pic.repeat_first_field {
        2
    } else if !seq.progressive_sequence {
        3
    } else if pic.top_field_first {
        6
    } else {
        4
    };
    let (n, d) = seq.frame_rate;
    let scaled = 500_000_000 * periods * u64::from(d);
    (
        ClockTime::from_nseconds(scaled / u64::from(n)),
        scaled % u64::from(n),
    )
}
