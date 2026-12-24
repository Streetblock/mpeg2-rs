//! Single-video-program benchmark using mpeg2ts 0.6.1.
use mpeg2ts::{
    pes::{PesPacketReader, ReadPesPacket},
    ts::TsPacketReader,
};

pub(super) fn scan(input: &[u8], emit: &mut impl FnMut(Option<u64>, Option<u64>, &[u8])) {
    let mut packets = PesPacketReader::new(TsPacketReader::new(input));
    while let Some(pes) = packets
        .read_pes_packet()
        .expect("valid MPEG-2 transport stream")
    {
        if pes.header.stream_id.is_video() {
            emit(
                pes.header.pts.map(|value| value.as_u64()),
                pes.header.dts.map(|value| value.as_u64()),
                &pes.data,
            );
        }
    }
}
