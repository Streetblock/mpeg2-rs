use crate::output::{self, Outputs};
use gst::{glib, prelude::*, subclass::prelude::*};
use mpeg2::ts::{SyncEvent, Synchronizer, demux::Demuxer};
use std::sync::{
    LazyLock, Mutex,
    atomic::{AtomicBool, AtomicI32, Ordering},
};

pub(crate) static LOG: LazyLock<gst::DebugCategory> = LazyLock::new(|| {
    gst::DebugCategory::new(
        "rsmpeg2tsdemux",
        gst::DebugColorFlags::empty(),
        Some("Rust TS demuxer"),
    )
});

#[derive(Default)]
struct Session {
    sync: Synchronizer,
    demux: Demuxer,
    outputs: Outputs,
}

impl Session {
    fn reset(&mut self) {
        self.sync.reset();
        self.demux.reset();
        self.outputs.reset();
    }

    // One callback path for normal input and draining the last TS and PES.
    fn process(&mut self, element: &TsDemux, input: Option<&[u8]>) -> Result<(), gst::FlowError> {
        let Self {
            sync,
            demux,
            outputs,
        } = self;
        let mut result = Ok(());
        let mut emit = |event: mpeg2::ts::demux::Event<'_>| {
            if result.is_ok() {
                result = outputs.handle(element, event);
            }
        };
        let request = element.program.load(Ordering::Relaxed);
        demux.select_program(u16::try_from(request).ok(), &mut emit);
        let packet = |event: SyncEvent<'_>| match event {
            SyncEvent::Packet { packet, .. } => demux.push(packet, &mut emit),
            SyncEvent::Skipped { offset, len } => {
                gst::warning!(LOG, imp = element, "Lost {len} bytes at offset {offset}");
            }
        };
        if let Some(bytes) = input {
            sync.feed(bytes, packet);
        } else {
            sync.finish(packet);
            demux.finish(emit);
        }
        result
    }
}

pub struct TsDemux {
    sink: gst::Pad,
    program: AtomicI32,
    flushing: AtomicBool,
    seek: Mutex<Option<(gst::Seqnum, gst::ClockTime)>>,
    // Move only a pointer when handing the session to the streaming thread.
    session: Mutex<Option<Box<Session>>>,
}

#[glib::object_subclass]
impl ObjectSubclass for TsDemux {
    const NAME: &'static str = "RsMpeg2TsDemux";
    type Type = crate::TsDemux;
    type ParentType = gst::Element;

    fn with_class(klass: &Self::Class) -> Self {
        let sink = gst::Pad::builder_from_template(&klass.pad_template("sink").unwrap())
            .chain_function(|_, parent, buffer| {
                Self::catch_panic_pad_function(
                    parent,
                    || Err(gst::FlowError::Error),
                    |imp| imp.chain(buffer),
                )
            })
            .event_function(|_, parent, event| {
                Self::catch_panic_pad_function(parent, || false, |imp| imp.event(event))
            })
            .build();
        Self {
            sink,
            program: AtomicI32::new(-1),
            flushing: AtomicBool::new(false),
            seek: Mutex::new(None),
            session: Mutex::new(Some(Box::default())),
        }
    }
}

impl ObjectImpl for TsDemux {
    fn constructed(&self) {
        self.parent_constructed();
        self.obj().add_pad(&self.sink).unwrap();
    }

    fn properties() -> &'static [glib::ParamSpec] {
        static PROPERTIES: LazyLock<[glib::ParamSpec; 1]> = LazyLock::new(|| {
            [glib::ParamSpecInt::builder("program-number")
                .blurb("PAT program to follow (1–65535, -1 selects the first program)")
                .minimum(-1)
                .maximum(65535)
                .default_value(-1)
                .mutable_playing()
                .build()]
        });
        &*PROPERTIES
    }

    fn set_property(&self, _: usize, value: &glib::Value, _: &glib::ParamSpec) {
        self.program.store(value.get().unwrap(), Ordering::Relaxed);
    }

    fn property(&self, _: usize, _: &glib::ParamSpec) -> glib::Value {
        self.program.load(Ordering::Relaxed).to_value()
    }
}

impl GstObjectImpl for TsDemux {}

impl ElementImpl for TsDemux {
    fn metadata() -> Option<&'static gst::subclass::ElementMetadata> {
        static META: LazyLock<gst::subclass::ElementMetadata> = LazyLock::new(|| {
            gst::subclass::ElementMetadata::new(
                "Rust MPEG-2 transport stream demuxer",
                "Codec/Demuxer",
                "Extracts timed audio and video from one MPEG-TS program",
                "mpeg2-rs contributors",
            )
        });
        Some(&META)
    }

    fn pad_templates() -> &'static [gst::PadTemplate] {
        static TEMPLATES: LazyLock<Vec<gst::PadTemplate>> = LazyLock::new(output::templates);
        &TEMPLATES
    }

    fn change_state(
        &self,
        change: gst::StateChange,
    ) -> Result<gst::StateChangeSuccess, gst::StateChangeError> {
        let result = self.parent_change_state(change)?;
        if change == gst::StateChange::PausedToReady {
            // The parent has stopped streaming and deactivated the pads.
            self.restart(None);
            self.flushing.store(false, Ordering::Release);
        }
        Ok(result)
    }
}

impl TsDemux {
    // GStreamer serializes chain and serialized events on the sink stream
    // lock. Never hold our mutex across pad signals, queries or downstream I/O.
    fn with_session<T>(&self, f: impl FnOnce(&mut Session) -> T) -> Option<T> {
        let mut session = self.session.lock().unwrap().take()?;
        let result = f(&mut session);
        *self.session.lock().unwrap() = Some(session);
        Some(result)
    }

    fn restart(&self, group: Option<gst::GroupId>) {
        *self.seek.lock().unwrap() = None;
        self.with_session(|s| {
            s.outputs.remove_all(self);
            *s = Session::default();
            s.outputs.group = group.unwrap_or_else(gst::GroupId::next);
        });
    }

    pub(crate) fn flushing(&self) -> bool {
        self.flushing.load(Ordering::Acquire)
    }

    fn chain(&self, buffer: gst::Buffer) -> Result<gst::FlowSuccess, gst::FlowError> {
        if self.flushing() {
            return Err(gst::FlowError::Flushing);
        }
        let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
        self.with_session(|s| {
            if buffer.flags().contains(gst::BufferFlags::DISCONT) {
                s.reset();
            }
            s.process(self, Some(map.as_slice()))?;
            Ok(gst::FlowSuccess::Ok)
        })
        .unwrap_or(Err(gst::FlowError::Flushing))
    }

    fn forward(&self, event: gst::Event) {
        for pad in self.obj().src_pads() {
            pad.push_event(event.clone());
        }
    }

    fn can_rewind(&self) -> bool {
        let mut query = gst::query::Seeking::new(gst::Format::Bytes);
        self.sink.peer_query(&mut query)
            && matches!(
                query.result(),
                (
                    true,
                    gst::GenericFormattedValue::Bytes(Some(gst::format::Bytes::ZERO)),
                    _
                )
            )
    }

    pub(crate) fn src_query(
        pad: &gst::Pad,
        parent: Option<&gst::Object>,
        query: &mut gst::QueryRef,
    ) -> bool {
        if let gst::QueryViewMut::Seeking(q) = query.view_mut() {
            let fmt = q.format();
            let seekable = fmt == gst::Format::Time
                && parent.is_some()
                && Self::catch_panic_pad_function(parent, || false, Self::can_rewind);
            q.set(
                seekable,
                gst::GenericFormattedValue::new(fmt, 0),
                gst::GenericFormattedValue::new(fmt, -1),
            );
            return true;
        }
        gst::Pad::query_default(pad, parent, query)
    }

    pub(crate) fn src_event(
        pad: &gst::Pad,
        parent: Option<&gst::Object>,
        event: gst::Event,
    ) -> bool {
        if let gst::EventView::Seek(seek) = event.view() {
            return parent.is_some()
                && Self::catch_panic_pad_function(parent, || false, |imp| imp.seek(seek));
        }
        gst::Pad::event_default(pad, parent, event)
    }

    fn seek(&self, event: &gst::event::Seek) -> bool {
        use gst::{GenericFormattedValue::Time, SeekFlags, SeekType, format::Bytes};
        let (1.0, flags, SeekType::Set, Time(Some(target)), stop_type, stop) = event.get() else {
            return false;
        };
        if !(stop_type == SeekType::None || (stop_type == SeekType::Set && stop == Time(None)))
            || !flags.contains(SeekFlags::FLUSH)
            || !(SeekFlags::FLUSH | SeekFlags::ACCURATE).contains(flags)
            || !self.can_rewind()
        {
            return false;
        }
        let seqnum = event.seqnum();
        {
            let mut last = self.seek.lock().unwrap();
            // Multiple branches may send the same seek to different pads.
            if last.is_some_and(|(previous, _)| previous == seqnum) {
                return true;
            }
            *last = Some((seqnum, target));
        }
        // Without an index, byte zero is the only known recovery point.
        // Replay the decoder's preroll and clip by the downstream TIME segment.
        let rewind = gst::event::Seek::builder(
            1.0,
            SeekFlags::FLUSH,
            SeekType::Set,
            Bytes::ZERO,
            SeekType::None,
            Bytes::NONE,
        )
        .seqnum(seqnum)
        .build();
        if self.sink.push_event(rewind) {
            return true;
        }
        self.seek.lock().unwrap().take_if(|(seq, _)| *seq == seqnum);
        false
    }

    fn event(&self, event: gst::Event) -> bool {
        use gst::EventView;
        match event.view() {
            EventView::StreamStart(start) => self.restart(start.group_id()),
            // Each output has its own fixed elementary caps and TIME segment.
            EventView::Caps(_) => (),
            EventView::Segment(_) => {
                let target = self
                    .seek
                    .lock()
                    .unwrap()
                    .filter(|(seq, _)| *seq == event.seqnum())
                    .map(|(_, time)| time);
                self.with_session(|s| {
                    s.outputs.seek_target = target;
                    s.outputs.segment(event.seqnum());
                });
            }
            EventView::FlushStart(_) => {
                // Out-of-band: interrupt a blocked push even while the chain
                // owns the session. FlushStop is serialized on the sink pad.
                self.flushing.store(true, Ordering::Release);
                self.forward(event);
            }
            EventView::FlushStop(_) => {
                self.with_session(Session::reset);
                self.forward(event);
                self.flushing.store(false, Ordering::Release);
            }
            EventView::Eos(_) => {
                let drained = self.with_session(|s| {
                    s.process(self, None)?;
                    Ok(s.outputs.has_data())
                });
                match drained {
                    Some(Ok(true) | Err(gst::FlowError::Eos)) => (),
                    Some(Err(gst::FlowError::Flushing)) => return false,
                    Some(Ok(false)) => {
                        gst::element_error!(
                            self.obj(),
                            gst::StreamError::Demux,
                            ("No complete supported audio or video PES in the selected program")
                        );
                    }
                    _ => {
                        gst::element_error!(
                            self.obj(),
                            gst::StreamError::Demux,
                            ("Failed to drain the transport stream")
                        );
                    }
                }
                self.forward(event);
            }
            _ => return gst::Pad::event_default(&self.sink, Some(&*self.obj()), event),
        }
        true
    }
}
