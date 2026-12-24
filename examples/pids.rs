//! Count packet IDs in a byte stream, including short inputs at end of file.

use mpeg2::ts::{SyncEvent, Synchronizer};
use std::collections::BTreeMap;
use std::io::{self, Read};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = io::stdin().lock();
    let mut sync = Synchronizer::new();
    let mut counts = BTreeMap::<u16, u64>::new();
    let mut buf = [0; 16 * 1024];
    let mut handle = |event: SyncEvent<'_>| match event {
        SyncEvent::Packet { packet, .. } => *counts.entry(packet.pid()).or_default() += 1,
        SyncEvent::Skipped { offset, len } => {
            eprintln!("Skipped {len} bytes at offset {offset}");
        }
    };

    loop {
        match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => sync.feed(&buf[..n], &mut handle),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        }
    }
    sync.finish(handle);

    if counts.is_empty() {
        return Err("no complete TS packets found".into());
    }
    for (pid, count) in counts {
        println!("{pid:#06x} {count}");
    }
    Ok(())
}
