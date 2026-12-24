//! mpeg2ts-reader adapter for a clean, single-program H.262 recording.
//! Each PES header in this fixture fits in its first transport packet.

use mpeg2ts_reader::{
    StreamType,
    demultiplex::{
        Demultiplex, DemuxContext, FilterChangeset, FilterRequest, NullPacketFilter,
        PatPacketFilter, PmtPacketFilter,
    },
    pes::{ElementaryStreamConsumer, PesContents, PesHeader, PesPacketFilter, PtsDts},
    psi::pat::PAT_PID,
};

mpeg2ts_reader::packet_filter_switch! {
    Filter<Context> {
        Pat: PatPacketFilter<Context>,
        Pmt: PmtPacketFilter<Context>,
        Video: PesPacketFilter<Context, Video>,
        Ignore: NullPacketFilter<Context>,
    }
}

#[derive(Default)]
struct Pes {
    pts: Option<u64>,
    dts: Option<u64>,
    data: Vec<u8>,
}

#[derive(Default)]
pub struct Context {
    changes: FilterChangeset<Filter>,
    video_started: bool,
    current: Pes,
    ready: Vec<Pes>,
    count: usize,
}

impl DemuxContext for Context {
    type F = Filter;

    fn filter_changeset(&mut self) -> &mut FilterChangeset<Filter> {
        &mut self.changes
    }

    fn construct(&mut self, request: FilterRequest<'_, '_>) -> Filter {
        match request {
            FilterRequest::ByPid(PAT_PID) => Filter::Pat(PatPacketFilter::default()),
            FilterRequest::Pmt {
                pid,
                program_number,
            } => Filter::Pmt(PmtPacketFilter::new(pid, program_number)),
            FilterRequest::ByStream {
                stream_type: StreamType::H262,
                ..
            } => Filter::Video(PesPacketFilter::new(Video)),
            _ => Filter::Ignore(NullPacketFilter::default()),
        }
    }
}

pub struct Video;

impl ElementaryStreamConsumer<Context> for Video {
    fn start_stream(&mut self, ctx: &mut Context) {
        assert!(!ctx.video_started, "expected exactly one H.262 stream");
        ctx.video_started = true;
    }

    fn begin_packet(&mut self, ctx: &mut Context, header: PesHeader<'_>) {
        let PesContents::Parsed(Some(body)) = header.contents() else {
            panic!("expected a complete H.262 PES header");
        };
        (ctx.current.pts, ctx.current.dts) = match body.pts_dts().unwrap() {
            PtsDts::None => (None, None),
            PtsDts::PtsOnly(pts) => (Some(pts.unwrap().value()), None),
            PtsDts::Both { pts, dts } => (Some(pts.unwrap().value()), Some(dts.unwrap().value())),
            PtsDts::Invalid => panic!("invalid PES timestamp flags"),
        };
        ctx.current.data.clear();
        ctx.current.data.extend_from_slice(body.payload());
    }

    fn continue_packet(&mut self, ctx: &mut Context, data: &[u8]) {
        ctx.current.data.extend_from_slice(data);
    }

    fn end_packet(&mut self, ctx: &mut Context) {
        // The PMT filter requires a 'static context. Swap reusable buffers
        // so the caller can borrow each complete PES after push returns.
        if ctx.count == ctx.ready.len() {
            ctx.ready.push(Pes::default());
        }
        std::mem::swap(&mut ctx.current, &mut ctx.ready[ctx.count]);
        ctx.count += 1;
    }

    fn continuity_error(&mut self, _: &mut Context) {
        panic!("unexpected continuity error in benchmark recording");
    }
}

pub(super) fn scan(input: &[u8], emit: &mut impl FnMut(Option<u64>, Option<u64>, &[u8])) {
    let mut ctx = Context::default();
    let mut demux = Demultiplex::new(&mut ctx);
    for block in input.chunks(87 * 188) {
        demux.push(&mut ctx, block);
        for pes in &ctx.ready[..ctx.count] {
            emit(pes.pts, pes.dts, &pes.data);
        }
        ctx.count = 0;
    }
    // The reader signals end_packet on the next PES start and has no drain.
    if ctx.video_started {
        emit(ctx.current.pts, ctx.current.dts, &ctx.current.data);
    }
}
