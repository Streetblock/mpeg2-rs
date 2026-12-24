//! Timed region includes table acquisition, continuity, PES and callback
//! delivery. A consumer reads lengths, not the contents of every payload.
use mpeg2::ts::{
    Packet,
    demux::{Demuxer, Event},
};
use mpeg2ts_reader::mpegts_crc::sum32;
use std::{hint::black_box, time::Instant};

const PACKETS: usize = 32768;

fn table(pid: u8, section: &[u8]) -> [u8; 188] {
    let mut packet = [0xff; 188];
    packet[..5].copy_from_slice(&[0x47, 0x40, pid, 0x10, 0]);
    let end = 5 + section.len();
    packet[5..end].copy_from_slice(section);
    packet[end..end + 4].copy_from_slice(&sum32(section).to_be_bytes());
    packet
}

fn scan(input: &[[u8; 188]]) -> usize {
    let mut total = 0;
    let mut demux = Demuxer::new();
    let mut count = |event: Event<'_>| match event {
        Event::Data { bytes, .. } => total += bytes.len(),
        Event::Issue { .. } | Event::PesAborted { .. } => panic!("{event:?}"),
        _ => {}
    };
    for frame in input {
        demux.push(Packet::parse(frame).unwrap(), &mut count);
    }
    demux.finish(count);
    total
}

fn main() {
    let mut data = Vec::with_capacity(PACKETS + 2);
    data.push(table(0, &[0, 0xb0, 13, 0, 1, 0xc1, 0, 0, 0, 1, 0xe0, 32]));
    data.push(table(
        32,
        &[
            2, 0xb0, 18, 0, 1, 0xc1, 0, 0, 0xe0, 65, 0xf0, 0, 2, 0xe0, 65, 0xf0, 0,
        ],
    ));
    for i in 0..PACKETS {
        let mut frame = [0x55; 188];
        let cc = (i % 16) as u8;
        frame[..4].copy_from_slice(&[0x47, 0, 65, 0x10 | cc]);
        if cc == 0 {
            frame[1] = 0x40;
            frame[4..18].copy_from_slice(&[0, 0, 1, 0xe0, 0, 0, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1]);
        }
        data.push(frame);
    }
    let expected = 184 * PACKETS - 14 * (PACKETS / 16);
    assert_eq!(scan(&data), expected);
    let mut times = [0.0; 15];
    for time in &mut times {
        let start = Instant::now();
        for _ in 0..8 {
            assert_eq!(scan(black_box(&data)), expected);
        }
        *time = start.elapsed().as_secs_f64() / 8.0;
    }
    times.sort_unstable_by(f64::total_cmp);
    let ns = times[7] * 1e9 / data.len() as f64;
    println!(
        "{} TS packets, {expected} payload bytes, {ns:.2} ns/packet",
        data.len()
    );
}
