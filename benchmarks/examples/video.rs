//! Native single-thread comparison. Input, AU splitting and verification are
//! outside the timing window. All decoders receive the same access units.
//! The mpeg2 mode includes reordering and draining for I/P/B pictures.
#![forbid(unsafe_code)]
use std::{
    fs::File,
    hint::black_box,
    io::{BufReader, Read},
    ops::Range,
    time::Instant,
};

const W: usize = 352;
const H: usize = 288;
const FRAME: usize = W * H * 3 / 2;

#[derive(Default, Debug, PartialEq, Eq)]
struct Counts {
    frames: usize,
    slice_errors: usize,
    concealed: usize,
    skipped: usize,
}

fn decode(
    mode: &str,
    es: &[u8],
    units: &[Range<usize>],
    buffers: &[gst::Buffer],
    mut emit: impl FnMut(&[u8], &[u8], &[u8]),
) -> Counts {
    let mut counts = Counts::default();
    match mode {
        "mpeg2" => {
            let mut decoder = mpeg2::video::DisplayDecoder::new();
            let mut output = |frame: mpeg2::video::Frame<'_>| {
                // Both dimensions are macroblock-aligned. Check each plane
                // before comparing its backing buffer directly as I420.
                for (plane, width, height) in [
                    (frame.y, W, H),
                    (frame.cb, W / 2, H / 2),
                    (frame.cr, W / 2, H / 2),
                ] {
                    assert_eq!(
                        (plane.width(), plane.height(), plane.stride()),
                        (width, height, width)
                    );
                    assert_eq!(plane.data().len(), width * height);
                }
                emit(frame.y.data(), frame.cb.data(), frame.cr.data());
                counts.frames += 1;
            };
            for (i, range) in units.iter().enumerate() {
                if let Some(((), frame)) = decoder
                    .push(&es[range.clone()], ())
                    .unwrap_or_else(|e| panic!("AU {i}: {e}"))
                {
                    output(frame);
                }
            }
            if let Some(((), frame)) = decoder.drain() {
                output(frame);
            }
        }
        "filmcraft" => {
            let mut decoder = filmcraft_mpeg2v::Decoder::new();
            decoder.set_threads(false);
            let mut frame = |pic: filmcraft_mpeg2v::Picture| {
                assert_eq!((pic.width, pic.height), (W as u32, H as u32));
                assert_eq!(pic.chroma, filmcraft_mpeg2v::ChromaFormat::Yuv420);
                emit(&pic.y, &pic.cb, &pic.cr);
                counts.frames += 1;
            };
            for (i, range) in units.iter().enumerate() {
                for pic in decoder
                    .decode(&es[range.clone()], i as i64)
                    .unwrap_or_else(|e| panic!("AU {i}: {e:?}"))
                {
                    frame(pic);
                }
            }
            for pic in decoder.flush() {
                frame(pic);
            }
            counts.slice_errors = decoder.errors();
            if counts.slice_errors > 0 {
                eprintln!("last_error={:?}", decoder.last_error());
            }
        }
        "oxideav" => {
            let mut decoder = oxideav_mpeg12video::SequenceDecoder::new().with_threads(1);
            for i in 0..=units.len() {
                if let Some(range) = units.get(i) {
                    decoder.push(&es[range.clone()]);
                    decoder.end_access_unit();
                } else {
                    decoder.finish();
                }
                while let Some(pic) = decoder
                    .next_frame()
                    .unwrap_or_else(|e| panic!("AU {i}: {e:?}"))
                {
                    let f = pic.frame;
                    assert_eq!((f.width, f.height), (W, H));
                    assert_eq!(f.chroma_format, oxideav_mpeg12video::ChromaFormat::Yuv420);
                    // This test frame size is a whole number of macroblocks in both axes.
                    emit(f.y.samples(), f.cb.samples(), f.cr.samples());
                    counts.frames += 1;
                }
            }
            counts.concealed = decoder.concealed();
            counts.skipped = decoder.skipped();
        }
        "avdec" => {
            let decoder = gst::ElementFactory::make("avdec_mpeg2video")
                .property("max-threads", 1i32)
                .build()
                .unwrap();
            let mut harness = gst_check::Harness::with_element(&decoder, Some("sink"), Some("src"));
            harness.set_sink_caps_str("video/x-raw,format=I420");
            harness.set_src_caps_str("video/mpeg,mpegversion=2,parsed=true,systemstream=false,width=352,height=288,framerate=25/1");
            for i in 0..=buffers.len() {
                if let Some(buf) = buffers.get(i) {
                    harness.push(buf.clone()).unwrap();
                } else {
                    assert!(harness.push_event(gst::event::Eos::new()));
                }
                while let Some(buf) = harness.try_pull() {
                    let map = buf.map_readable().unwrap();
                    assert_eq!(map.size(), FRAME, "expected tightly packed I420");
                    let (luma, chroma) = map.split_at(W * H);
                    let (cb, cr) = chroma.split_at(W * H / 4);
                    emit(luma, cb, cr);
                    counts.frames += 1;
                }
            }
        }
        _ => panic!("expected mpeg2, filmcraft, oxideav or avdec"),
    }
    counts
}

// A separate pass keeps clock reads and per-picture statistics outside
// the throughput measurement. Input is already split into access units.
fn picture_times(es: &[u8], units: &[Range<usize>]) {
    let mut times = [Vec::new(), Vec::new(), Vec::new()];
    let mut decoder = mpeg2::video::Decoder::new();
    let mut elapsed = std::time::Duration::ZERO;
    for range in units {
        let input = &es[range.clone()];
        let start = Instant::now();
        let result = black_box(decoder.push(input).unwrap());
        elapsed += start.elapsed();
        if let Some(frame) = result {
            // Sum both calls if the two fields arrived separately.
            times[usize::from(frame.picture.coding_type - 1)].push(elapsed);
            elapsed = std::time::Duration::ZERO;
        }
    }
    assert!(elapsed.is_zero(), "missing second field");
    for (name, mut samples) in ["I", "P", "B"].into_iter().zip(times) {
        if samples.is_empty() {
            continue;
        }
        samples.sort_unstable();
        let n = samples.len();
        println!(
            "{name} frames={n} median_us={} p95_us={}",
            samples[(n - 1) / 2].as_micros(),
            samples[(n * 95).div_ceil(100) - 1].as_micros(),
        );
    }
}

fn psnr(samples: usize, squared_error: u64) -> f64 {
    10.0 * (255.0 * 255.0 * samples as f64 / squared_error as f64).log10()
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, input, reference, iterations] = &args[..] else {
        panic!("video MODE INPUT.m2v REF.yuv ITERS");
    };
    let iterations: usize = iterations.parse().unwrap();
    assert!(iterations > 0);
    let es = std::fs::read(input).unwrap();
    let units = filmcraft_mpeg2v::access_units(&es);
    assert!(!units.is_empty());
    gst::init().unwrap();
    let buffers = if mode == "avdec" {
        units
            .iter()
            .map(|range| gst::Buffer::from_mut_slice(es[range.clone()].to_vec()))
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mut reader = BufReader::new(File::open(reference).unwrap());
    let size = reader.get_ref().metadata().unwrap().len() as usize;
    assert_eq!(size % FRAME, 0);
    let mut expected = vec![0; FRAME];
    let mut sse = 0u64;
    let mut max_delta = 0u8;
    let mut worst_frame = 0u64;
    let mut changed = 0usize;
    let mut changed_frames = 0usize;
    let counts = decode(mode, &es, &units, &buffers, |y, cb, cr| {
        reader
            .read_exact(&mut expected)
            .expect("decoded too many frames");
        assert_eq!((y.len(), cb.len(), cr.len()), (W * H, W * H / 4, W * H / 4));
        let mut frame_sse = 0u64;
        for (&a, &b) in y.iter().chain(cb).chain(cr).zip(&expected) {
            let d = a.abs_diff(b);
            max_delta = max_delta.max(d);
            changed += usize::from(d != 0);
            frame_sse += u64::from(d).pow(2);
        }
        changed_frames += usize::from(frame_sse > 0);
        worst_frame = worst_frame.max(frame_sse);
        sse += frame_sse;
    });
    println!(
        "{mode}: au={} reference_frames={} {counts:?}",
        units.len(),
        size / FRAME
    );
    assert_eq!(counts.frames, size / FRAME);
    println!(
        "changed_frames={changed_frames} changed_samples={changed}/{size} changed_pct={:.6} max_delta={max_delta} psnr_db={:.3} min_frame_psnr_db={:.3}",
        100.0 * changed as f64 / size as f64,
        psnr(size, sse),
        psnr(FRAME, worst_frame)
    );

    let mut seconds = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        let observed = decode(mode, black_box(&es), &units, &buffers, |y, cb, cr| {
            black_box((y, cb, cr));
        });
        seconds.push(start.elapsed().as_secs_f64());
        assert_eq!(observed, counts);
    }
    seconds.sort_unstable_by(f64::total_cmp);
    let median = (seconds[(iterations - 1) / 2] + seconds[iterations / 2]) * 0.5;
    println!(
        "iterations={iterations} median_s={median:.6} median_fps={:.2} seconds={seconds:?}",
        counts.frames as f64 / median
    );
    if mode == "mpeg2" {
        picture_times(&es, &units);
    }
}
