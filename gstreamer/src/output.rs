use crate::element::{LOG, TsDemux};
use crate::timeline::Timeline;
use gst::{ClockTime, event, prelude::*, subclass::prelude::*};
use mpeg2::ts::demux::{Event, Stream};

// A zero-length video PES may run until the next start or EOF. Limit both
// that single accumulation and the aggregate across interleaved streams.
const MAX_PES: usize = 4 * 1024 * 1024;
const MAX_PENDING: usize = 16 * 1024 * 1024;

// H.222.0 Table 2-34. Keep fixed caps and advertised templates in sync.
// 0x04 also carries MPEG layer audio, which GStreamer calls mpegversion=1.
const TYPES: &[(u8, &str, &str)] = &[
    (
        0x01,
        "video",
        "video/mpeg, mpegversion=(int)1, systemstream=(boolean)false",
    ),
    (
        0x02,
        "video",
        "video/mpeg, mpegversion=(int)2, systemstream=(boolean)false",
    ),
    (
        0x10,
        "video",
        "video/mpeg, mpegversion=(int)4, systemstream=(boolean)false",
    ),
    (
        0x1b,
        "video",
        "video/x-h264, stream-format=(string)byte-stream",
    ),
    (
        0x24,
        "video",
        "video/x-h265, stream-format=(string)byte-stream",
    ),
    (0x03, "audio", "audio/mpeg, mpegversion=(int)1"),
    (0x04, "audio", "audio/mpeg, mpegversion=(int)1"),
    (
        0x0f,
        "audio",
        "audio/mpeg, mpegversion=(int)4, stream-format=(string)adts",
    ),
    (
        0x11,
        "audio",
        "audio/mpeg, mpegversion=(int)4, stream-format=(string)loas",
    ),
];

pub(crate) fn templates() -> Vec<gst::PadTemplate> {
    use gst::{PadDirection::*, PadPresence::*};
    let sink = "video/mpegts, systemstream=(boolean)true".parse().unwrap();
    let mut pads = vec![gst::PadTemplate::new("sink", Sink, Always, &sink).unwrap()];
    for kind in ["video", "audio"] {
        let mut caps = gst::Caps::new_empty();
        for &(_, media, spec) in TYPES {
            if media == kind {
                caps.merge(spec.parse().unwrap());
            }
        }
        pads.push(gst::PadTemplate::new(&format!("{kind}_%04x"), Src, Sometimes, &caps).unwrap());
    }
    pads
}

struct Pes {
    discont: bool,
    pts: Option<ClockTime>,
    dts: Option<ClockTime>,
    bytes: Vec<u8>,
}

struct Track {
    pad: gst::Pad,
    pid: u16,
    stream_type: u8,
    pending: Option<Pes>,
    discont: bool,
    needs_segment: bool,
    ended: bool,
}

impl Track {
    fn create(
        element: &TsDemux,
        group: gst::GroupId,
        program: u16,
        stream: &Stream,
        kind: &str,
        spec: &str,
    ) -> Result<Self, gst::FlowError> {
        let obj = element.obj();
        let template = obj.pad_template(&format!("{kind}_%04x")).unwrap();
        let pid = stream.pid;
        let pad = gst::Pad::builder_from_template(&template)
            .name(format!("{kind}_{pid:04x}"))
            .event_function(TsDemux::src_event)
            .query_function(TsDemux::src_query)
            .build();
        pad.use_fixed_caps();
        pad.set_active(true).map_err(|_| gst::FlowError::Error)?;
        let id = pad.create_stream_id(&*obj, Some(&format!("{program}/{pid:04x}")));
        // Publish sticky caps before pad-added so delayed links can distinguish
        // tracks, including when audio precedes video in the PMT.
        pad.store_sticky_event(&event::StreamStart::builder(&id).group_id(group).build())?;
        pad.store_sticky_event(&event::Caps::new(&spec.parse().unwrap()))?;
        obj.add_pad(&pad).map_err(|_| gst::FlowError::Error)?;
        Ok(Self {
            pad,
            pid,
            stream_type: stream.stream_type,
            pending: None,
            discont: true,
            needs_segment: true,
            ended: false,
        })
    }

    fn remove(self, element: &TsDemux) {
        // A pad-removed signal retires this branch. Sending EOS here could
        // end the whole pipeline before the replacement pad is published.
        let _ = self.pad.set_active(false);
        let _ = element.obj().remove_pad(&self.pad);
    }

    fn take(&mut self, total: &mut usize) -> Option<Pes> {
        let pes = self.pending.take()?;
        *total -= pes.bytes.len();
        Some(pes)
    }

    fn push(&mut self, pes: Pes, segment: &gst::Event) -> Result<(), gst::FlowError> {
        if self.needs_segment {
            self.pad.push_event(segment.clone());
            self.needs_segment = false;
        }
        let mut buffer = gst::Buffer::from_mut_slice(pes.bytes);
        let writable = buffer.get_mut().unwrap();
        writable.set_pts(pes.pts);
        writable.set_dts(pes.dts);
        if pes.discont {
            writable.set_flags(gst::BufferFlags::DISCONT);
        }
        self.pad.push(buffer)?;
        Ok(())
    }
}

pub(crate) struct Outputs {
    pub(crate) group: gst::GroupId,
    pub(crate) seek_target: Option<ClockTime>,
    program: Option<u16>,
    pcr_pid: Option<u16>,
    timeline: Timeline,
    seqnum: gst::Seqnum,
    segment: Option<gst::Event>,
    tracks: Vec<Track>,
    pending: usize,
    sent: bool,
}

impl Default for Outputs {
    fn default() -> Self {
        Self {
            group: gst::GroupId::next(),
            seek_target: None,
            program: None,
            pcr_pid: None,
            timeline: Timeline::default(),
            seqnum: gst::Seqnum::next(),
            segment: None,
            tracks: Vec::new(),
            pending: 0,
            sent: false,
        }
    }
}

fn segment_event(start: ClockTime, seqnum: gst::Seqnum) -> gst::Event {
    let mut segment = gst::FormattedSegment::<ClockTime>::new();
    segment.set_start(start);
    segment.set_time(start);
    segment.set_position(start);
    event::Segment::builder(&segment).seqnum(seqnum).build()
}

impl Outputs {
    pub(crate) fn has_data(&self) -> bool {
        self.sent
    }

    pub(crate) fn segment(&mut self, seqnum: gst::Seqnum) {
        self.seqnum = seqnum;
        self.segment = None;
        for track in &mut self.tracks {
            track.needs_segment = true;
            track.ended = false;
        }
    }

    pub(crate) fn reset(&mut self) {
        self.timeline = Timeline::default();
        self.sent = false;
        self.pending = 0;
        self.segment(self.seqnum);
        for track in &mut self.tracks {
            track.pending = None;
            track.discont = true;
        }
    }

    pub(crate) fn remove_all(&mut self, element: &TsDemux) {
        for track in self.tracks.drain(..) {
            track.remove(element);
        }
        self.pending = 0;
    }

    fn update(
        &mut self,
        element: &TsDemux,
        program: u16,
        streams: &[Stream],
    ) -> Result<(), gst::FlowError> {
        let mut changed = false;
        for mut track in self.tracks.extract_if(.., |t| {
            !streams
                .iter()
                .any(|s| s.pid == t.pid && s.stream_type == t.stream_type)
        }) {
            track.take(&mut self.pending);
            track.remove(element);
            changed = true;
        }
        for stream in streams {
            if self.tracks.iter().any(|t| t.pid == stream.pid) {
                continue;
            }
            if let Some(&(_, kind, spec)) = TYPES.iter().find(|t| t.0 == stream.stream_type) {
                let track = Track::create(element, self.group, program, stream, kind, spec)?;
                self.tracks.push(track);
                changed = true;
            }
        }
        if changed {
            element.obj().no_more_pads();
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn handle(
        &mut self,
        element: &TsDemux,
        event: Event<'_>,
    ) -> Result<(), gst::FlowError> {
        if element.flushing() {
            return Err(gst::FlowError::Flushing);
        }
        // Most events append one TS payload. Keep pad and clock management
        // out of that path, including when the same PES spans many buffers.
        let Event::Data { pid, bytes } = event else {
            return self.handle_control(element, event);
        };
        if let Some(track) = self.tracks.iter_mut().find(|t| t.pid == pid)
            && let Some(pes) = &mut track.pending
        {
            if bytes.len() > MAX_PES - pes.bytes.len() || bytes.len() > MAX_PENDING - self.pending {
                track.take(&mut self.pending);
                track.discont = true;
                gst::warning!(LOG, imp = element, "Dropping oversized PES on PID {pid}");
            } else {
                pes.bytes.extend_from_slice(bytes);
                self.pending += bytes.len();
            }
        }
        Ok(())
    }

    fn handle_control(
        &mut self,
        element: &TsDemux,
        event: Event<'_>,
    ) -> Result<(), gst::FlowError> {
        match event {
            Event::Skipped { offset, len } => {
                gst::warning!(LOG, imp = element, "Lost {len} bytes at offset {offset}");
            }
            Event::Selection(selection) => {
                let program = selection.map(|p| p.number);
                if self.program != program {
                    self.remove_all(element);
                    self.reset();
                    self.program = program;
                }
            }
            Event::Pmt {
                program,
                pcr_pid,
                streams,
                ..
            } => {
                self.pcr_pid = pcr_pid;
                self.update(element, program, streams)?;
            }
            Event::Pcr { ticks_27mhz, .. } => {
                self.timeline.pcr(ticks_27mhz);
            }
            Event::PesStart {
                pid,
                pts,
                dts,
                header,
            } => {
                let multiple = self.tracks.len() > 1;
                if let Some(track) = self.tracks.iter_mut().find(|t| t.pid == pid && !t.ended) {
                    let (pts, dts) = self.timeline.resolve(pts, dts, multiple);
                    track.pending = Some(Pes {
                        discont: std::mem::take(&mut track.discont),
                        pts,
                        dts,
                        // The core validates the 16-bit length. Unbounded
                        // packets grow incrementally under both limits below.
                        bytes: Vec::with_capacity(usize::from(header.payload_len.unwrap_or(0))),
                    });
                }
            }
            Event::PesEnd { pid } => {
                let multiple = self.tracks.len() > 1;
                if let Some(track) = self.tracks.iter_mut().find(|t| t.pid == pid)
                    && let Some(pes) = track.take(&mut self.pending)
                    && !pes.bytes.is_empty()
                {
                    let segment = self.segment.get_or_insert_with(|| {
                        let initial = if multiple {
                            ClockTime::ZERO
                        } else {
                            pes.dts.unwrap_or(ClockTime::ZERO)
                        };
                        let start = self.seek_target.unwrap_or(initial);
                        segment_event(start, self.seqnum)
                    });
                    match track.push(pes, segment) {
                        Ok(()) => self.sent = true,
                        Err(error @ (gst::FlowError::Eos | gst::FlowError::NotLinked)) => {
                            // A short branch must not truncate another track.
                            if error == gst::FlowError::Eos {
                                track.ended = true;
                                self.sent = true;
                            }
                            let mut linked = self.tracks.iter().filter(|t| t.pad.is_linked());
                            if !linked.any(|t| !t.ended) {
                                return Err(
                                    if self.tracks.iter().any(|t| t.ended && t.pad.is_linked()) {
                                        gst::FlowError::Eos
                                    } else {
                                        gst::FlowError::NotLinked
                                    },
                                );
                            }
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            Event::PesAborted { pid } => {
                if let Some(track) = self.tracks.iter_mut().find(|t| t.pid == pid) {
                    track.take(&mut self.pending);
                    track.discont = true;
                }
            }
            Event::Discontinuity { pid } => {
                let shared = Some(pid) == self.pcr_pid
                    || (self.pcr_pid.is_none() && self.tracks.iter().any(|t| t.pid == pid));
                if shared {
                    self.timeline.discontinuity(self.pcr_pid.is_some());
                }
                for track in &mut self.tracks {
                    if shared || track.pid == pid {
                        track.discont = true;
                    }
                }
            }
            Event::Issue { pid, reason } => {
                gst::warning!(LOG, imp = element, "PID {pid}: {reason:?}");
                if let Some(track) = self.tracks.iter_mut().find(|t| t.pid == pid) {
                    track.discont = true;
                }
            }
            _ => (),
        }
        Ok(())
    }
}
