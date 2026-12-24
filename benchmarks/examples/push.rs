//! Compare the two real GStreamer elements with prebuilt TS input buffers.
//! Keep the input source, output callback and number of buffer pushes equal.
#![forbid(unsafe_code)]
use gst::prelude::*;
use gst_check::Harness;
use std::{
    hint::black_box,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default, PartialEq)]
struct Output {
    data: Vec<u8>,
    stamps: Vec<(usize, Option<gst::ClockTime>, Option<gst::ClockTime>)>,
}

fn run(
    name: &str,
    input: &[gst::Buffer],
    capture: Option<Arc<Mutex<Output>>>,
) -> (Duration, usize) {
    let count = Arc::new(AtomicUsize::new(0));
    let bytes = count.clone();
    let sink = gst::Pad::builder(gst::PadDirection::Sink)
        .chain_function(move |_, _, buffer| {
            bytes.fetch_add(buffer.size(), Ordering::Relaxed);
            if let Some(output) = &capture {
                let mut out = output.lock().unwrap();
                out.stamps.push((buffer.size(), buffer.pts(), buffer.dts()));
                out.data.extend_from_slice(&buffer.map_readable().unwrap());
            }
            black_box(buffer);
            Ok(gst::FlowSuccess::Ok)
        })
        .build();
    sink.set_active(true).unwrap();
    let demux = gst::ElementFactory::make(name).build().unwrap();
    let peer = sink.clone();
    demux.connect_pad_added(move |_, pad| {
        if pad.name().starts_with("video_") {
            let _ = pad.link(&peer);
        }
    });
    let mut harness = Harness::with_element(&demux, Some("sink"), None);
    harness.set_src_caps_str("video/mpegts, systemstream=(boolean)true, packetsize=(int)188");
    // GstHarness normally sends a TIME segment. Reproduce filesrc's BYTES
    // segment so tsdemux establishes its clock from the initial PCR.
    let segment = gst::FormattedSegment::<gst::format::Bytes>::new();
    assert!(harness.push_event(gst::event::Segment::new(&segment)));
    let start = Instant::now();
    for buffer in input {
        harness.push(buffer.clone()).unwrap();
    }
    assert!(harness.push_event(gst::event::Eos::new()));
    let elapsed = start.elapsed();
    let size = count.load(Ordering::Relaxed);
    assert!(size > 0);
    (elapsed, size)
}

fn main() {
    gst::init().unwrap();
    let data = std::fs::read(std::env::args_os().nth(1).expect("path to MPEG-2 video TS")).unwrap();
    let names = ["tsdemux", "rsmpeg2tsdemux"];
    for name in names {
        let path = gst::ElementFactory::find(name)
            .unwrap()
            .plugin()
            .unwrap()
            .filename()
            .unwrap();
        println!("{name}: {}", path.display());
    }
    for block in [1316, 87 * 188, 16384, 65536] {
        let input: Vec<_> = data
            .chunks(block)
            .map(|p| gst::Buffer::from_mut_slice(p.to_vec()))
            .collect();
        let [a, b] = names.map(|name| {
            let output = Arc::new(Mutex::new(Output::default()));
            run(name, &input, Some(output.clone()));
            Arc::into_inner(output).unwrap().into_inner().unwrap()
        });
        assert!(a.data == b.data, "different output bytes");
        assert_eq!(a.stamps.len(), b.stamps.len());
        for (index, (left, right)) in a.stamps.iter().zip(&b.stamps).enumerate() {
            assert_eq!(left, right, "different size, PTS or DTS at PES {index}");
        }
        let expected = a.data.len();
        println!(
            "{} buffers of up to {block} bytes, {} PES, {expected} output bytes",
            input.len(),
            a.stamps.len()
        );
        drop((a, b));
        let mut rates = [vec![], vec![]];
        for round in 0..20 {
            for j in 0..2 {
                let i = (j + round) % 2;
                let (elapsed, size) = run(names[i], &input, None);
                assert_eq!(size, expected);
                rates[i].push(data.len() as f64 / (1048576.0 * elapsed.as_secs_f64()));
            }
        }
        for (name, mut samples) in names.into_iter().zip(rates) {
            samples.sort_unstable_by(f64::total_cmp);
            println!(
                "{name:16} {:.0} MiB/s (quartiles {:.0}..{:.0})",
                (samples[9] + samples[10]) / 2.,
                samples[4],
                samples[15]
            );
        }
    }
}
