//! Count packet IDs in a byte stream, including short inputs at end of file.

use mpeg_ts::resync::{PacketStride, ResyncConfig, TsResync};
use mpeg2::ts::Packet;
use std::collections::BTreeMap;
use std::io::{self, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = io::stdin().lock();
    let mut sync = TsResync::new(ResyncConfig::standard());
    let mut counts = BTreeMap::<u16, u64>::new();
    let mut buf = [0; 16 * 1024];
    let mut packets = Vec::new();

    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            sync.finish();
            packets = sync.take_tail_packets();
        } else {
            sync.feed_into(&buf[..n], &mut packets);
        }
        for loss in sync.take_losses() {
            // The first M2TS timestamp precedes the initial sync byte.
            if loss.offset == 0
                && loss.dropped_bytes == 4
                && sync.stride() == Some(PacketStride::M2ts192)
            {
                continue;
            }
            eprintln!(
                "Skipped {} bytes at offset {}",
                loss.dropped_bytes, loss.offset
            );
        }
        for bytes in packets.drain(..) {
            let packet = Packet::parse(&bytes)?;
            *counts.entry(packet.pid()).or_default() += 1;
        }
        if n == 0 {
            break;
        }
    }

    if counts.is_empty() {
        return Err("no complete TS packets found".into());
    }
    for (pid, count) in counts {
        println!("{pid:#06x} {count}");
    }
    Ok(())
}
