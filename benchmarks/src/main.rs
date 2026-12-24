//! Compare complete video PES delivery on a clean, single-program TS.
//! The optional second argument is the elementary stream from tsdemux.
#![forbid(unsafe_code)]

mod broadcast;
mod pes_reader;
mod reader;

use mpeg2::ts::{
    Packet, SyncEvent, Synchronizer,
    demux::{Demuxer, Event},
};
use std::{hint::black_box, time::Instant};

const ROUNDS: usize = 15;
const CHUNK: usize = 87 * 188;
type Stamp = Option<u64>;
type Consumer<'a> = dyn FnMut(Stamp, Stamp, &[u8]) + 'a;
type Scan = fn(&[u8], &mut Consumer<'_>);

fn ours<const SYNC: bool, const OWNED: bool, const BATCH: bool>(
    input: &[u8],
    emit: &mut Consumer<'_>,
) {
    let mut demux = Demuxer::new();
    let mut payload = Vec::new();
    let mut stamp = (None, None);
    let mut handle = |event: Event<'_>| match event {
        Event::Pmt { streams, .. } => {
            assert_eq!(streams.len(), 1);
            assert_eq!(streams[0].stream_type, 2);
        }
        Event::PesStart { header, .. } => {
            stamp = (header.pts, header.dts);
            payload.clear();
            if OWNED {
                payload = Vec::with_capacity(usize::from(header.payload_len.unwrap_or(0)));
            }
        }
        Event::Data { bytes, .. } => payload.extend_from_slice(bytes),
        Event::PesEnd { .. } => emit(stamp.0, stamp.1, &payload),
        Event::Issue { .. } | Event::PesAborted { .. } | Event::Skipped { .. } => {
            panic!("{event:?}")
        }
        _ => (),
    };
    if SYNC {
        let mut sync = Synchronizer::new();
        if BATCH {
            for block in input.chunks(CHUNK) {
                demux.feed(&mut sync, block, &mut handle);
            }
            demux.finish_stream(&mut sync, handle);
            return;
        }
        let mut process = |event: SyncEvent<'_>| match event {
            SyncEvent::Packet { packet, .. } => demux.push(packet, &mut handle),
            SyncEvent::Skipped { .. } => panic!("{event:?}"),
        };
        for block in input.chunks(CHUNK) {
            sync.feed(block, &mut process);
        }
        sync.finish(process);
    } else {
        for block in input.chunks(CHUNK) {
            let packets = block
                .as_chunks::<188>()
                .0
                .iter()
                .map(|p| Packet::parse(p).unwrap());
            if BATCH {
                demux.push_packets(packets, &mut handle);
            } else {
                for packet in packets {
                    demux.push(packet, &mut handle);
                }
            }
        }
    }
    demux.finish(handle);
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let input = std::fs::read(
        args.next()
            .expect("provide a single-program MPEG-2 video TS"),
    )
    .unwrap();
    assert!(!input.is_empty() && input.len().is_multiple_of(188));
    let methods: [(&str, Scan); 8] = [
        ("mpeg2 aligned, reuse", ours::<false, false, false>),
        ("mpeg2 aligned, batch", ours::<false, false, true>),
        ("mpeg2 sync, reuse", ours::<true, false, false>),
        ("mpeg2 sync, batch", ours::<true, false, true>),
        ("mpeg2 sync, owned", ours::<true, true, false>),
        ("mpeg2ts-reader", |d, mut emit| reader::scan(d, &mut emit)),
        ("mpeg2ts", |d, mut emit| pes_reader::scan(d, &mut emit)),
        ("transmux", |d, mut emit| broadcast::scan(d, &mut emit)),
    ];
    // Compare every byte and PES boundary before timing. A demuxer can
    // materialize DTS = PTS when the wire only carries PTS. Count such
    // differences explicitly and still require identical playback times.
    let mut payload = Vec::new();
    let mut stamps = Vec::new();
    methods[0].1(&input, &mut |p, d, b| {
        payload.extend_from_slice(b);
        stamps.push((p, d, b.len()));
    });
    assert!(!stamps.is_empty() && !payload.is_empty());
    if let Some(path) = args.next() {
        assert!(
            std::fs::read(path).unwrap() == payload,
            "tsdemux output differs"
        );
    }
    println!(
        "{} TS bytes, {} PES, {} video bytes",
        input.len(),
        stamps.len(),
        payload.len()
    );
    for (name, scan) in methods {
        let (mut n, mut pos, mut implicit) = (0, 0, 0);
        scan(&input, &mut |p, d, b| {
            let (pts, dts, size) = stamps[n];
            assert_eq!(
                (pts, dts.or(pts), size),
                (p, d.or(p), b.len()),
                "{name} at PES {n}"
            );
            implicit += usize::from(dts != d);
            assert!(payload[pos..].starts_with(b), "{name} at PES {n}");
            n += 1;
            pos += b.len();
        });
        assert_eq!((n, pos), (stamps.len(), payload.len()), "{name}");
        if implicit != 0 {
            println!("{name}: {implicit} differences in implicit vs explicit DTS = PTS");
        }
    }
    let mut times = vec![vec![]; methods.len()];
    let passes = (64 * 1024 * 1024_usize).div_ceil(input.len());
    for round in 0..ROUNDS {
        for step in 0..methods.len() {
            let i = (step + round) % methods.len();
            let start = Instant::now();
            let mut size = 0;
            for _ in 0..passes {
                methods[i].1(black_box(&input), &mut |p, d, b| {
                    black_box((p, d, b));
                    size += b.len();
                });
            }
            times[i].push(start.elapsed().as_secs_f64() / passes as f64);
            assert_eq!(size, payload.len() * passes);
        }
    }
    println!("{ROUNDS} rotating rounds, {passes} passes each, throughput by input size");
    for ((name, _), mut samples) in methods.into_iter().zip(times) {
        samples.sort_unstable_by(f64::total_cmp);
        let rate = |i: usize| input.len() as f64 / (1048576.0 * samples[i]);
        println!(
            "{name:22} {:6.0} MiB/s (quartiles {:.0}..{:.0}) {:6.2} ns/packet",
            rate(ROUNDS / 2),
            rate(ROUNDS * 3 / 4),
            rate(ROUNDS / 4),
            samples[ROUNDS / 2] * 1e9 * 188.0 / input.len() as f64
        );
    }
}
