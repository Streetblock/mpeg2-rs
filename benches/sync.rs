//! In-memory synchronization and checked payload access on synthetic frames.
use mpeg2::ts::{FrameFormat, SyncEvent, Synchronizer};
use std::hint::black_box;
use std::time::Instant;

const FRAMES: usize = 32768;

fn scan(data: &[u8], chunk: usize) -> usize {
    let mut sync = Synchronizer::new();
    let mut total = 0;
    let mut count = |event: SyncEvent<'_>| match event {
        SyncEvent::Packet { packet, .. } => {
            total += packet.payload().unwrap().unwrap().len();
        }
        SyncEvent::Skipped { .. } => panic!("unexpected gap"),
    };
    for block in data.chunks(chunk) {
        sync.feed(block, &mut count);
    }
    sync.finish(count);
    total
}

fn main() {
    println!("Synchronizer size {} bytes", size_of::<Synchronizer>());
    for format in [FrameFormat::Ts188, FrameFormat::M2ts192, FrameFormat::Ts204] {
        let mut data = vec![0xff; format.frame_len() * FRAMES];
        for (i, frame) in data.chunks_exact_mut(format.frame_len()).enumerate() {
            let ts = &mut frame[format.sync_offset()..];
            let cc = (i & 15) as u8;
            ts[..4].copy_from_slice(&[0x47, 0x01, 0x23, 0x10 | cc]);
            if cc == 0 {
                // Add a seven-byte adaptation field with PCR every 16 packets.
                ts[3..12].copy_from_slice(&[0x30, 7, 0x10, 0, 0, 0, 0, 0x7e, 0]);
            }
        }
        for chunk in [1316, 16384] {
            let expected = 184 * FRAMES - 8 * (FRAMES / 16);
            assert_eq!(scan(&data, chunk), expected);
            let mut times = [0.0; 15];
            for time in &mut times {
                let start = Instant::now();
                for _ in 0..8 {
                    assert_eq!(scan(black_box(&data), chunk), expected);
                }
                *time = start.elapsed().as_secs_f64() / 8.0;
            }
            times.sort_unstable_by(f64::total_cmp);
            let nanos = times[7] * 1e9 / FRAMES as f64;
            let mib = data.len() as f64 / (1024.0 * 1024.0) / times[7];
            println!("{format:?} {chunk:5} bytes   {nanos:.2} ns/packet   {mib:.0} MiB/s");
        }
    }
}
