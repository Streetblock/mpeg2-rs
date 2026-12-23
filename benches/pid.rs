//! PID-only comparison on aligned 188-byte packets, excluding allocation and I/O.

use mpeg_ts::ts::TsHeader;
use mpeg2::ts::Packet;
use mpeg2ts_reader::packet::Packet as ReaderPacket;
use std::hint::black_box;
use std::time::Instant;

const SIZE: usize = 188;
const ROUNDS: usize = 15;

fn scan(data: &[u8], pid: impl Fn(&[u8]) -> u16) -> u64 {
    data.as_chunks::<SIZE>()
        .0
        .iter()
        .map(|p| u64::from(pid(p)))
        .sum()
}

fn main() {
    let data = match std::env::var_os("MPEG2_TS_SAMPLE") {
        Some(path) => std::fs::read(path).expect("read MPEG2_TS_SAMPLE"),
        None => {
            let mut data = vec![0xff; SIZE * 65536];
            for (i, packet) in data.as_chunks_mut::<SIZE>().0.iter_mut().enumerate() {
                let [hi, lo] = ((i % 8192) as u16).to_be_bytes();
                packet[..4].copy_from_slice(&[0x47, hi, lo, 0x10]);
            }
            data
        }
    };
    assert!(!data.is_empty() && data.len().is_multiple_of(SIZE));
    let packets = data.len() / SIZE;
    let passes = 1_000_000_usize.div_ceil(packets);

    type Method = (&'static str, fn(&[u8]) -> u64);
    let methods: [Method; 4] = [
        ("direct", |d| {
            scan(d, |p| {
                assert_eq!(p[0], 0x47);
                u16::from_be_bytes([p[1], p[2]]) & 0x1fff
            })
        }),
        ("mpeg2ts-reader", |d| {
            scan(d, |p| ReaderPacket::try_new(p).unwrap().pid().into())
        }),
        ("mpeg-ts header", |d| {
            scan(d, |p| {
                // TsHeader::parse leaves the sync check to its caller.
                assert_eq!(p[0], 0x47);
                TsHeader::parse(&p[..4]).unwrap().pid.value()
            })
        }),
        ("mpeg2", |d| scan(d, |p| Packet::parse(p).unwrap().pid())),
    ];
    let expected = methods[0].1(&data);
    let mut samples = [const { Vec::new() }; 4];
    for (_, method) in methods {
        assert_eq!(method(&data), expected);
    }
    for round in 0..ROUNDS {
        for step in 0..methods.len() {
            let i = (step + round) % methods.len();
            let start = Instant::now();
            for _ in 0..passes {
                black_box(methods[i].1(black_box(&data)));
            }
            samples[i].push(start.elapsed().as_secs_f64() * 1e9 / (packets * passes) as f64);
        }
    }
    println!("{packets} packets, {passes} passes per round, {ROUNDS} rounds, PID sum {expected}");
    for ((name, _), mut times) in methods.into_iter().zip(samples) {
        times.sort_unstable_by(f64::total_cmp);
        println!("{name:15} median {:6.2} ns/packet", times[ROUNDS / 2]);
    }
}
