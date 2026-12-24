//! Frame MPEG-2 elementary video with the storage and scheduling of GstBaseParse.
use gst::{BufferFlags, ClockTime, Fraction, glib};
use gst_base::{BaseParseFrame, BaseParseFrameFlags, prelude::*, subclass::prelude::*};
use mpeg2::video::{AccessUnit, Color, Parser, Sequence, Step};
use std::sync::{LazyLock, Mutex};

#[derive(Default)]
struct State {
    parser: Parser,
    negotiated: Option<Sequence>,
}

#[derive(Default)]
pub struct VideoParse(Mutex<State>);

#[glib::object_subclass]
impl ObjectSubclass for VideoParse {
    const NAME: &'static str = "RsMpeg2VideoParse";
    type Type = crate::VideoParse;
    type ParentType = gst_base::BaseParse;
}

impl ObjectImpl for VideoParse {}
impl GstObjectImpl for VideoParse {}

fn video_caps() -> gst::caps::Builder<gst::caps::NoFeature> {
    gst::Caps::builder("video/mpeg")
        .field("mpegversion", 2i32)
        .field("systemstream", false)
}

impl ElementImpl for VideoParse {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static METADATA: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new(
                "Rust MPEG-2 video parser",
                "Codec/Parser/Video",
                "Frame MPEG-2 elementary video and report sequence changes",
                "mpeg2-rs contributors",
            )
        });
        Some(&METADATA)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        use gst::{PadDirection::*, PadPresence::Always};
        static PADS: LazyLock<[gst::PadTemplate; 2]> = LazyLock::new(|| {
            let sink = video_caps().build();
            let src = video_caps().field("parsed", true).build();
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
        *self.0.lock().unwrap() = State::default();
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
            *self.0.lock().unwrap() = State::default();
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
            let mut state = self.0.lock().unwrap();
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
            self.0.lock().unwrap().negotiated = Some(sequence);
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

fn output_caps(seq: Sequence, rate: Fraction) -> gst::Caps {
    let mut caps = video_caps()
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
    if let Some(par) = seq.pixel_aspect_ratio() {
        caps = caps.field("pixel-aspect-ratio", fraction(par));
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
        caps = caps.field("colorimetry", colorimetry(c));
    }
    caps.build()
}

// Convert H.262 Tables 6-7..6-9 to GstVideoColorimetry's limited-range
// range:matrix:transfer:primaries string. Unspecified components stay unknown.
fn colorimetry(c: Color) -> String {
    match (c.primaries, c.transfer, c.matrix) {
        (1, 1, 1) => return "bt709".into(),
        (6, 6, 6) => return "bt601".into(),
        _ => {}
    }
    let primaries = match c.primaries {
        1 => 1,
        4..=9 => c.primaries - 2,
        _ => 0,
    };
    let transfer = match c.transfer {
        1 => 5,
        4 => 4,
        5 => 8,
        6 => 16,
        7 => 6,
        8 => 1,
        14 => 13,
        15 => 11,
        _ => 0,
    };
    let matrix = match c.matrix {
        1 => 3,
        4 => 2,
        5 | 6 => 4,
        7 => 5,
        9 => 6,
        _ => 0,
    };
    format!("2:{matrix}:{transfer}:{primaries}")
}

fn set_picture_metadata(buffer: &mut gst::BufferRef, unit: AccessUnit) {
    // GstVideoBufferFlags are media-specific bits above GST_BUFFER_FLAG_LAST.
    // These are also defined for encoded data in the GStreamer video-frame API.
    const INTERLACED: u32 = gst::ffi::GST_BUFFER_FLAG_LAST;
    const TFF: u32 = INTERLACED << 1;
    const RFF: u32 = INTERLACED << 2;
    const ONEFIELD: u32 = INTERLACED << 3;
    let pic = unit.picture;
    let field = pic.picture_structure != 3;
    let mut flags = 0;
    if !pic.progressive_frame {
        flags |= INTERLACED;
    }
    if pic.picture_structure == 1 || (!field && pic.top_field_first) {
        flags |= TFF;
    }
    if pic.repeat_first_field {
        flags |= RFF;
    }
    if field {
        flags |= ONEFIELD;
    }
    buffer.unset_flags(
        BufferFlags::DELTA_UNIT | BufferFlags::from_bits_retain(INTERLACED | TFF | RFF | ONEFIELD),
    );
    buffer.set_flags(BufferFlags::MARKER | BufferFlags::from_bits_retain(flags));
    if pic.coding_type != 1 {
        buffer.set_flags(BufferFlags::DELTA_UNIT);
    }

    // H.262 §6.3.10, in display periods of half a frame.
    let periods = if field {
        1
    } else if !pic.repeat_first_field {
        2
    } else if !unit.sequence.progressive_sequence {
        3
    } else if pic.top_field_first {
        6
    } else {
        4
    };
    let (n, d) = unit.sequence.frame_rate;
    buffer.set_duration(ClockTime::from_nseconds(
        500_000_000 * periods * u64::from(d) / u64::from(n),
    ));
}
