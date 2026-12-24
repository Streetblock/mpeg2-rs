//! rust-broadcast's complete TS demuxer. For the single-track test stream
//! each MPEG-2 video sample corresponds to one complete PES payload.
use broadcast_core::Profile;
use transmux::{DemuxEvent, StreamingTsDemux, TsDemuxLimits};

pub(super) fn scan(input: &[u8], emit: &mut impl FnMut(Option<u64>, Option<u64>, &[u8])) {
    let limits = TsDemuxLimits::for_profile(Profile::Device)
        .with_max_pes_unit_bytes((4 * 1024 * 1024).try_into().unwrap())
        .with_max_pes_total_bytes(16 * 1024 * 1024);
    let mut demux = StreamingTsDemux::new(limits);
    let mut drain = |demux: &mut StreamingTsDemux| {
        while let Some(event) = demux.poll_event() {
            if let DemuxEvent::Sample { sample, .. } = event {
                let wire = sample.provenance.unwrap_or_default();
                emit(wire.wire_pts, wire.wire_dts, &sample.data);
            }
        }
    };
    for chunk in input.chunks(87 * 188) {
        demux.feed(chunk).unwrap();
        drain(&mut demux);
    }
    demux.finish().unwrap();
    drain(&mut demux);
}
