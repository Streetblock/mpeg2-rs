//! Run two passes over the same pre-split MPEG-1/2 pictures for decoder_compare.py.
#![forbid(unsafe_code)]
use mpeg2::video::{DisplayDecoder, Parser, Step};
use std::hint::black_box;

fn main() {
    let path = std::env::args_os().nth(1).expect("elementary stream");
    let limit: usize = std::env::args_os()
        .nth(2)
        .expect("picture count")
        .into_string()
        .unwrap()
        .parse()
        .unwrap();
    let data = std::fs::read(path).unwrap();
    let mut parser = Parser::new();
    let mut rest = &data[..];
    let mut units = Vec::new();
    while !rest.is_empty() && (limit == 0 || units.len() < limit) {
        let Step::Picture(unit) = parser.parse(rest, true) else {
            panic!(
                "expected a clean elementary stream at byte {}",
                data.len() - rest.len()
            );
        };
        let (picture, tail) = rest.split_at(unit.size);
        units.push(picture);
        rest = tail;
    }
    assert!(!units.is_empty() && (limit == 0 || units.len() == limit));
    for _ in 0..2 {
        let mut decoder = DisplayDecoder::new();
        let mut frames = 0;
        for &unit in &units {
            if let Some(((), frame)) = decoder.push(black_box(unit), ()).unwrap() {
                black_box((frame.y.data(), frame.cb.data(), frame.cr.data()));
                frames += 1;
            }
        }
        if let Some(((), frame)) = decoder.drain() {
            black_box((frame.y.data(), frame.cb.data(), frame.cr.data()));
            frames += 1;
        }
        assert_eq!(frames, units.len());
    }
    println!("{}", units.len() * 2);
}
