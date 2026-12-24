//! In-memory H.262 picture framing and header parsing without video decoding.
use mpeg2::video::{Parser, Step};
use std::{hint::black_box, time::Instant};

fn synthetic() -> Vec<u8> {
    // H.262 §6.2. One 720×576p25 sequence, I-picture and coding extension.
    // The 36 slice bodies are opaque data, one per macroblock row.
    let mut unit = vec![
        0, 0, 1, 0xb3, 0x2d, 2, 0x40, 0x23, 9, 0xc4, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1,
        0, 0, 0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8, 0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80,
    ];
    for row in 1..=36 {
        unit.extend([0, 0, 1, row, 0x2b]);
        unit.extend([0x55; 427]);
    }
    unit.repeat(512)
}

fn scan(data: &[u8], chunk: usize) -> (usize, usize) {
    let mut parser = Parser::new();
    let (mut offset, mut end, mut pictures) = (0, 0, 0);
    while end < data.len() {
        end = (end + chunk).min(data.len());
        while offset < end {
            match parser.parse(&data[offset..end], end == data.len()) {
                Step::Picture(unit) => {
                    offset += black_box(unit).size;
                    pictures += 1;
                }
                Step::NeedMore => break,
                Step::Skip { reason, .. } => panic!("rejected data at {offset}: {reason:?}"),
            }
        }
    }
    (pictures, offset)
}

fn main() {
    let data = match std::env::var_os("MPEG2_VIDEO_SAMPLE") {
        Some(path) => std::fs::read(path).expect("read MPEG2_VIDEO_SAMPLE"),
        None => synthetic(),
    };
    let pictures = data.windows(4).filter(|w| *w == [0, 0, 1, 0]).count();
    assert!(
        pictures > 0,
        "expected a clean MPEG-2 video elementary stream"
    );
    let expected = (pictures, data.len());
    println!(
        "{pictures} pictures, {} bytes, Parser size {} bytes",
        data.len(),
        size_of::<Parser>()
    );
    let passes = (8 * 1024 * 1024_usize).div_ceil(data.len());
    for chunk in [1316, 16384] {
        assert_eq!(scan(&data, chunk), expected);
        let mut times = [0.0; 15];
        for time in &mut times {
            let start = Instant::now();
            for _ in 0..passes {
                assert_eq!(scan(black_box(&data), chunk), expected);
            }
            *time = start.elapsed().as_secs_f64() / passes as f64;
        }
        times.sort_unstable_by(f64::total_cmp);
        let mib = data.len() as f64 / (1024.0 * 1024.0) / times[7];
        println!("{chunk:5} bytes   {mib:.0} MiB/s");
    }
}
