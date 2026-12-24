//! Compare the baseline and candidate libraries in one process on one clean H.262 TS.
//! Arguments: INPUT.ts REFERENCE.m2v [ROUNDS]. A block contains 87 transport packets.
#![forbid(unsafe_code)]

use std::{hint::black_box, time::Instant};

const CHUNK: usize = 87 * 188;
type Stamp = (u16, Option<u64>, Option<u64>, Option<i64>, Option<i64>);
type Consumer<'a> = dyn FnMut(Stamp, &[u8]) + 'a;
type Scan = fn(&[u8], &mut Consumer<'_>);

// Keep the per-PES work identical for both crate versions and all input methods.
macro_rules! scanner {
    ($name:ident, $lib:ident, |$input:ident, $demux:ident, $handle:ident| $body:block $(, $extra:pat_param)?) => {
        fn $name<const SYNC: bool>($input: &[u8], emit: &mut Consumer<'_>) {
            use $lib::ts::{Packet, Synchronizer, demux::{Demuxer, Event}};
            let mut $demux = Demuxer::new();
            let mut payload = Vec::new();
            let mut stamp = None;
            let mut $handle = |event: Event<'_>| match event {
                Event::Pmt { streams, .. } => {
                    assert_eq!(streams.len(), 1);
                    assert_eq!(streams[0].stream_type, 2);
                }
                Event::PesStart { pid, header, pts, dts } => {
                    assert!(stamp.is_none());
                    stamp = Some((pid, header.pts, header.dts, pts, dts));
                    payload.clear();
                }
                Event::Data { bytes, .. } => payload.extend_from_slice(bytes),
                Event::PesEnd { .. } => emit(stamp.take().unwrap(), &payload),
                Event::Issue { .. } | Event::PesAborted { .. } $(| $extra)? => panic!("{event:?}"),
                _ => (),
            };
            $body
            assert!(stamp.is_none());
        }
    };
}

macro_rules! single {
    ($name:ident, $lib:ident) => {
        scanner!($name, $lib, |input, demux, handle| {
            if SYNC {
                use $lib::ts::SyncEvent;
                let mut sync = Synchronizer::new();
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
                    for packet in block.as_chunks::<188>().0 {
                        demux.push(Packet::parse(packet).unwrap(), &mut handle);
                    }
                }
            }
            demux.finish(handle);
        });
    };
}

single!(m3, mpeg2_m3);
single!(m31, mpeg2_m31);
scanner!(
    batch,
    mpeg2_m31,
    |input, demux, handle| {
        if SYNC {
            let mut sync = Synchronizer::new();
            for block in input.chunks(CHUNK) {
                demux.feed(&mut sync, block, &mut handle);
            }
            demux.finish_stream(&mut sync, handle);
        } else {
            for block in input.chunks(CHUNK) {
                let packets = block
                    .as_chunks::<188>()
                    .0
                    .iter()
                    .map(|p| Packet::parse(p).unwrap());
                demux.push_packets(packets, &mut handle);
            }
            demux.finish(handle);
        }
    },
    Event::Skipped { .. }
);

fn main() {
    let mut args = std::env::args_os().skip(1);
    let input = std::fs::read(args.next().expect("INPUT.ts")).unwrap();
    let reference = std::fs::read(args.next().expect("REFERENCE.m2v")).unwrap();
    let rounds: usize = args
        .next()
        .map(|n| n.to_str().unwrap().parse().unwrap())
        .unwrap_or(15);
    assert!(
        args.next().is_none() && rounds > 0 && rounds % 2 == 1,
        "odd round count required"
    );
    assert!(!input.is_empty() && input.len().is_multiple_of(188));
    let methods: [(&str, Scan); 6] = [
        ("M3 push", m3::<false>),
        ("M3.1 push", m31::<false>),
        ("M3.1 push_packets", batch::<false>),
        ("M3 sync+push", m3::<true>),
        ("M3.1 sync+push", m31::<true>),
        ("M3.1 feed", batch::<true>),
    ];

    let mut pes = Vec::new();
    m3::<false>(&input, &mut |stamp, bytes| pes.push((stamp, bytes.len())));
    assert!(!pes.is_empty() && !reference.is_empty());
    for (name, scan) in methods {
        let (mut n, mut pos) = (0, 0);
        scan(&input, &mut |stamp, bytes| {
            assert_eq!(pes.get(n), Some(&(stamp, bytes.len())), "{name} at PES {n}");
            assert!(reference[pos..].starts_with(bytes), "{name} at PES {n}");
            n += 1;
            pos += bytes.len();
        });
        assert_eq!((n, pos), (pes.len(), reference.len()), "{name}");
    }
    let passes = (64 * 1024 * 1024_usize).div_ceil(input.len());
    println!(
        "{} TS bytes, {} PES, {} ES bytes, {rounds} rotating rounds x {passes} passes",
        input.len(),
        pes.len(),
        reference.len()
    );
    let mut times = vec![vec![]; methods.len()];
    for round in 0..rounds {
        for step in 0..methods.len() {
            let i = (step + round) % methods.len();
            let mut size = 0;
            let start = Instant::now();
            for _ in 0..passes {
                methods[i].1(black_box(&input), &mut |stamp, bytes| {
                    black_box((stamp, bytes));
                    size += bytes.len();
                });
            }
            times[i].push(start.elapsed().as_secs_f64() / passes as f64);
            assert_eq!(size, reference.len() * passes);
        }
    }
    for ((name, _), mut samples) in methods.into_iter().zip(times) {
        samples.sort_unstable_by(f64::total_cmp);
        let rate = |i: usize| input.len() as f64 / (1048576.0 * samples[i]);
        println!(
            "{name:18} {:6.0} MiB/s (quartiles {:.0}..{:.0}) {:6.2} ns/packet",
            rate(rounds / 2),
            rate(rounds * 3 / 4),
            rate(rounds / 4),
            samples[rounds / 2] * 1e9 * 188.0 / input.len() as f64
        );
    }
}
