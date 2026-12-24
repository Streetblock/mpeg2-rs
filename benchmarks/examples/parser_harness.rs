//! Run with the plugin on GST_PLUGIN_PATH_1_0. Time only push and EOS.
#![forbid(unsafe_code)]
use gst::prelude::*;
use gst_check::Harness;
use std::time::Instant;

const NAMES: [&str; 3] = ["identity", "mpegvideoparse", "rsmpeg2videoparse"];
const ROUNDS: usize = 15;

fn run(es: &[u8], block: usize, name: &str, check: bool, expect: usize) -> (f64, Vec<usize>) {
    let mut h = Harness::new(name);
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    h.set_drop_buffers(!check);
    // Construct fresh, unshared, writable buffers, using the default allocator.
    let input: Vec<gst::Buffer> = es
        .chunks(block)
        .map(|src| {
            let mut b = gst::Buffer::with_size(src.len()).unwrap();
            b.get_mut()
                .unwrap()
                .map_writable()
                .unwrap()
                .as_mut_slice()
                .copy_from_slice(src);
            b
        })
        .collect();
    let start = Instant::now();
    for buffer in input {
        h.push(buffer).unwrap();
    }
    assert!(h.push_event(gst::event::Eos::new()));
    let elapsed = start.elapsed().as_secs_f64();
    let mut sizes = Vec::new();
    if check {
        let mut pos = 0;
        while let Some(b) = h.try_pull() {
            let map = b.map_readable().unwrap();
            assert!(map.as_slice() == &es[pos..pos + b.size()]);
            sizes.push(b.size());
            pos += b.size();
        }
        assert_eq!(pos, es.len());
        assert_eq!(h.buffers_received() as usize, sizes.len());
    } else {
        assert_eq!(h.buffers_received() as usize, expect);
        assert_eq!(h.buffers_in_queue(), 0);
    }
    (elapsed, sizes)
}

// Separate from timing. Feed adjacent views of the same live allocation.
// Check whether each picture still addresses its original bytes.
fn check_sharing(es: &[u8], name: &str, block: usize, sizes: &[usize]) {
    let mut h = Harness::new(name);
    h.set_src_caps_str("video/mpeg,mpegversion=2,systemstream=false,parsed=false");
    let parent = gst::Buffer::from_mut_slice(es.to_vec());
    let source = parent.map_readable().unwrap();
    for start in (0..es.len()).step_by(block) {
        let part = parent
            .copy_region(
                gst::BufferCopyFlags::MEMORY,
                start..es.len().min(start + block),
            )
            .unwrap();
        h.push(part).unwrap();
    }
    assert!(h.push_event(gst::event::Eos::new()));
    let mut pos = 0;
    let mut shared = 0;
    for &size in sizes {
        let b = h.try_pull().unwrap();
        assert_eq!(b.size(), size);
        let single = b.n_memory() == 1;
        let map = b.map_readable().unwrap();
        assert!(map.as_slice() == &es[pos..pos + size]);
        if single && map.as_slice().as_ptr() == source[pos..].as_ptr() {
            shared += 1;
        }
        pos += size;
    }
    assert!(h.try_pull().is_none());
    assert_eq!(pos, es.len());
    println!(
        "{name} block={block} directly shared {shared}/{}",
        sizes.len()
    );
}

fn main() {
    gst::init().unwrap();
    for name in NAMES {
        let plugin = gst::ElementFactory::find(name).unwrap().plugin().unwrap();
        println!("{name}: {}", plugin.filename().unwrap().display());
    }
    let block = 16384;
    for path in std::env::args().skip(1) {
        let es = std::fs::read(&path).unwrap();
        let sizes = NAMES.map(|name| run(&es, block, name, true, 0).1);
        assert_eq!(sizes[0].len(), es.len().div_ceil(block));
        assert_eq!(sizes[1], sizes[2]);
        for name in &NAMES[1..] {
            for block in [16384, 65536] {
                check_sharing(&es, name, block, &sizes[1]);
            }
        }
        println!(
            "input={path} bytes={} block={block} buffers={} frames={}",
            es.len(),
            sizes[0].len(),
            sizes[1].len()
        );
        let mut seconds = NAMES.map(|_| Vec::with_capacity(ROUNDS));
        for i in 0..ROUNDS {
            for j in 0..3 {
                let idx = (i + j) % 3;
                seconds[idx].push(run(&es, block, NAMES[idx], false, sizes[idx].len()).0);
            }
        }
        for (i, times) in seconds.iter_mut().enumerate() {
            times.sort_unstable_by(f64::total_cmp);
            let median = times[ROUNDS / 2];
            println!(
                "{} {:.3}ms {:.0}MiB/s  Q1..3 {:.3}..{:.3}ms",
                NAMES[i],
                median * 1e3,
                es.len() as f64 / 1048576. / median,
                times[3] * 1e3,
                times[11] * 1e3
            );
        }
    }
}
