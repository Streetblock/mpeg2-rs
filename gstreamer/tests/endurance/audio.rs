//! Optional local MP2 input. Keep the fixture and all PCM out of the repo.
use gst::{Buffer, ClockTime, prelude::*};
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};

// 128 kbit/s MPEG-1 Layer II at 48 kHz, no padding, mono.
pub const FRAME: usize = 384;
const SAMPLES: usize = 1152;
pub const DECODER: &str = "mpegaudioparse ! avdec_mp2float max-errors=0 tolerance=0 plc=false ! capsfilter caps=audio/x-raw,format=F32LE,channels=1,rate=48000";

pub fn read(path: &Path) -> Vec<u8> {
    let mut clip = Vec::new();
    const MAX: usize = 500 * FRAME;
    std::fs::File::open(path)
        .unwrap()
        .take(MAX as u64 + 1)
        .read_to_end(&mut clip)
        .unwrap();
    assert!(
        valid(&clip),
        "expected 5–500 complete 128 kbit/s mono MP2 frames at 48 kHz"
    );
    clip
}

fn valid(clip: &[u8]) -> bool {
    (5 * FRAME..=500 * FRAME).contains(&clip.len())
        && clip.len().is_multiple_of(FRAME)
        && clip.as_chunks::<FRAME>().0.iter().all(|p| {
            // Sync, MPEG-1, Layer II, bitrate index 8, rate index 1,
            // no padding. Protection and the private bit can vary.
            p[0] == 0xff && p[1] & 0xfe == 0xfc && p[2] & 0xfe == 0x84 && p[3] & 0xc0 == 0xc0
        })
}

pub struct Reference {
    frames: Vec<Vec<u8>>,
    period: usize,
}

// Check the compressed payload before a parser or audio decoder can
// interpolate a missing PTS or resynchronize past a damaged frame.
pub fn check_pes(pipeline: &gst::Pipeline, clip: &[u8]) -> impl FnOnce(u64) + use<> {
    let frames = clip.to_vec();
    let report = Arc::new(Mutex::new((0_u64, None)));
    let progress = report.clone();
    let pad = pipeline
        .by_name("audio_queue")
        .unwrap()
        .static_pad("sink")
        .unwrap();
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        let mut state = progress.lock().unwrap();
        let n = state.0;
        let offset = n as usize % (frames.len() / FRAME) * FRAME;
        let valid = info.buffer().is_some_and(|buf| {
            buf.pts() == Some(ClockTime::from_mseconds(132 + n * 24))
                && buf
                    .map_readable()
                    .is_ok_and(|map| map.as_slice() == &frames[offset..offset + FRAME])
        });
        if !valid {
            state.1.get_or_insert(n);
        }
        state.0 += 1;
        gst::PadProbeReturn::Ok
    })
    .unwrap();
    move |expected| {
        let (seen, error) = *report.lock().unwrap();
        assert_eq!(error, None, "first incorrect MP2 PES or timestamp");
        assert_eq!(seen, expected, "MP2 PES count");
    }
}

impl Reference {
    // Decode without transport or the Rust demuxer. The synthesis filter
    // starts with an empty history. Save the first pass and one steady
    // pass, and verify that the third is identical to the second.
    pub fn new(clip: &[u8]) -> Self {
        let period = clip.len() / FRAME;
        let mut h = gst_check::Harness::new_parse(DECODER);
        h.set_src_caps_str("audio/mpeg,mpegversion=1,layer=2,rate=48000,channels=1");
        for (i, coded) in clip
            .as_chunks::<FRAME>()
            .0
            .iter()
            .cycle()
            .take(period * 3)
            .enumerate()
        {
            let mut input = Buffer::from_mut_slice(coded.to_vec());
            input
                .get_mut()
                .unwrap()
                .set_pts(ClockTime::from_mseconds(24 * i as u64));
            h.push(input).unwrap();
        }
        assert!(h.push_event(gst::event::Eos::new()));
        let mut frames = Vec::new();
        while let Some(buf) = h.try_pull() {
            let pcm = buf.map_readable().unwrap();
            assert_eq!(pcm.len(), SAMPLES * 4);
            frames.push(pcm.as_slice().to_vec());
        }
        assert_eq!(frames.len(), 3 * period);
        assert!(
            frames[period..2 * period] == frames[2 * period..],
            "unstable PCM reference"
        );
        frames.truncate(2 * period);
        assert!(
            frames[period..].windows(2).any(|p| p[0] != p[1]),
            "need varying PCM"
        );
        assert!(
            frames
                .iter()
                .flat_map(|f| f.as_chunks::<4>().0)
                .all(|b| f32::from_le_bytes(*b).is_finite())
        );
        Self { frames, period }
    }

    pub fn matches(&self, n: u64, bytes: &[u8]) -> bool {
        let index = n as usize;
        let offset = if index < self.period {
            index
        } else {
            self.period + index % self.period
        };
        bytes == self.frames[offset]
    }
}

#[test]
fn clip_limits_and_headers_apply_to_every_frame() {
    // Header validation only. The optional GStreamer path also decodes
    // every block before starting the timed pipeline.
    let mut frame = [0; FRAME];
    frame[..4].copy_from_slice(&[0xff, 0xfd, 0x84, 0xc0]);
    let clip = frame.repeat(5);
    assert!(valid(&clip));
    assert!(valid(&frame.repeat(500)));
    assert!(!valid(&frame.repeat(501)));
    assert!(!valid(&frame.repeat(4)));
    assert!(!valid(&clip[..clip.len() - 1]));
    for (field, bit) in [(0, 1), (1, 2), (1, 8), (2, 16), (2, 4), (2, 2), (3, 64)] {
        let mut corrupted = clip.clone();
        corrupted[4 * FRAME + field] ^= bit;
        assert!(!valid(&corrupted));
    }
}

#[test]
fn pcm_comparison_accounts_for_decoder_startup_only_once() {
    let reference = Reference {
        period: 2,
        frames: vec![vec![1], vec![2], vec![3], vec![4]],
    };
    for (n, expected) in [1, 2, 3, 4, 3, 4].into_iter().enumerate() {
        assert!(reference.matches(n as u64, &[expected]));
        assert!(!reference.matches(n as u64, &[expected ^ 1]));
    }
}
