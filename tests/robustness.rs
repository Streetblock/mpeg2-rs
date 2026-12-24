//! Reproducible mutation tests. Run a longer campaign with
//! MPEG2_FUZZ_CASES=100000 cargo test --release --locked --test robustness.

use mpeg2::ts::{FrameFormat, Packet, SyncEvent, Synchronizer};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize
    }
}

fn probe(packet: Packet<'_>) {
    match (packet.adaptation_field(), packet.payload()) {
        (Ok(field), Ok(payload)) => {
            if let Some(ext) = field.and_then(|field| field.extension()) {
                let _ = (
                    ext.ltw_offset(),
                    ext.piecewise_rate(),
                    ext.seamless_splice(),
                    ext.descriptors(),
                );
            }
            let field_len = field.map_or(0, |f| 1 + f.as_bytes().len());
            assert_eq!(4 + field_len + payload.map_or(0, <[u8]>::len), 188);
            if let Some(payload) = payload {
                assert_eq!(payload, &packet.as_bytes()[4 + field_len..]);
            }
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        _ => panic!("inconsistent field and payload checks"),
    }
}

// Frame positions and formats determine both the skipped spans and the exact
// bytes emitted. Also verify the borrow against the original contiguous input.
fn scan(
    input: &[u8],
    mut sync: Synchronizer,
    mut chunk_size: impl FnMut() -> usize,
) -> Vec<(u64, Option<FrameFormat>, u64)> {
    let mut next = 0;
    let mut events = Vec::new();
    let mut handle = |event: SyncEvent<'_>| {
        let (offset, format, size) = match event {
            SyncEvent::Skipped { offset, len } => (offset, None, len),
            SyncEvent::Packet {
                offset,
                format,
                packet,
            } => {
                let start = offset as usize + format.sync_offset();
                assert_eq!(packet.as_bytes(), &input[start..start + 188]);
                probe(packet);
                (offset, Some(format), format.frame_len() as u64)
            }
        };
        assert_eq!(offset, next);
        assert!(size > 0);
        next += size;
        events.push((offset, format, size));
    };
    let mut rest = input;
    while !rest.is_empty() {
        let n = chunk_size().min(rest.len());
        sync.feed(&rest[..n], &mut handle);
        sync.feed(&[], &mut handle);
        assert!(sync.buffered_len() < 616);
        rest = &rest[n..];
    }
    sync.finish(handle);
    assert_eq!(next, input.len() as u64);
    events
}

#[test]
fn mutations_preserve_byte_accounting_and_chunk_independence() {
    let count = std::env::var("MPEG2_FUZZ_CASES")
        .map(|s| s.parse::<u64>().expect("positive fuzz case count"))
        .unwrap_or(256);
    assert!(count > 0);
    for seed in 1..=count {
        let mut rng = Rng(seed);
        let format = [FrameFormat::Ts188, FrameFormat::M2ts192, FrameFormat::Ts204][rng.next() % 3];
        let mut data = vec![0; rng.next() % 21];
        let stride = format.frame_len();
        for _ in 0..rng.next() % 15 {
            let mut frame = [0; 204];
            for byte in &mut frame {
                *byte = rng.next() as u8;
            }
            let start = format.sync_offset();
            let ts = &mut frame[start..start + 188];
            ts[0] = 0x47;
            ts[3] |= 0x10;
            probe(Packet::parse(ts).unwrap());
            data.extend_from_slice(&frame[..stride]);
        }

        for _ in 0..rng.next() % 8 {
            if data.is_empty() {
                break;
            }
            let i = rng.next() % data.len();
            match rng.next() % 5 {
                0 => data.truncate(i),
                1 => {
                    data.remove(i);
                }
                2 => data.insert(i, 0x47),
                3 => data[i] = rng.next() as u8,
                _ => data[i..].iter_mut().take(32).for_each(|b| *b = 0x47),
            }
        }
        let sync = || {
            if seed % 2 == 0 {
                Synchronizer::new()
            } else {
                Synchronizer::with_format(format)
            }
        };
        let expected = scan(&data, sync(), || usize::MAX);
        let actual = scan(&data, sync(), || 1 + rng.next() % 800);
        assert_eq!(actual, expected, "seed {seed}, {format:?}");
    }
}
