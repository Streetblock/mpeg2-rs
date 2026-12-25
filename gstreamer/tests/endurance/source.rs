//! Continuous 720 × 576 I/P/B video and an independent 24 ms PES clock.
//! Build one GOP, then vary only transport headers and track markers.
use super::{audio, pictures, transport::*};

const START: u64 = (1 << 33) - 90_000; // Cross the PCR/PTS wrap after one second.

fn pictures() -> [Vec<u8>; 3] {
    use pictures::{CODING, DC, FLAT, GROUP, INTRA, pack, sequence};
    let mut i = [sequence(720, 576).as_slice(), GROUP, INTRA, CODING].concat();
    let mut p = vec![
        0, 0, 1, 0, 0, 0x97, 0xff, 0xfb, 0x80, 0, 0, 1, 0xb5, 0x81, 0x1f, 0xf3, 0x41, 0x80,
    ];
    let mut b = vec![
        0, 0, 1, 0, 0, 0x5f, 0xff, 0xfb, 0xb8, 0, 0, 1, 0xb5, 0x81, 0x11, 0x13, 0x41, 0x80,
    ];
    // H.262 Tables B.2–B.4. The first luma block in each row is
    // 129 (I), 132 (P, implicit zero vector and +3), 131 (B, mean).
    // All remaining macroblocks retain the intra values.
    let mut intra = vec!["00010 0 1 1", DC];
    let mut predicted = vec!["01000 0 1 01 1010 10 10"];
    for _ in 1..45 {
        intra.extend(["1 1", FLAT]);
    }
    predicted.extend(["1 001 1 1"; 44]);
    let mut bidirectional = vec!["01000 0"];
    bidirectional.extend(["1 10 1 1 1 1"; 45]);
    for (unit, fields) in [
        (&mut i, intra),
        (&mut p, predicted),
        (&mut b, bidirectional),
    ] {
        let slice = pack(&fields);
        for row in 1..=36 {
            unit.extend([0, 0, 1, row]);
            unit.extend(&slice);
        }
    }
    [i, p, b]
}

pub struct Stream {
    pictures: [Vec<u8>; 3],
    video_cc: u8,
    audio_cc: u8,
    audio: Option<Vec<u8>>,
    cycle: u64,
}

impl Stream {
    pub fn new(audio: Option<Vec<u8>>) -> Self {
        Self {
            pictures: pictures(),
            video_cc: 0,
            audio_cc: 0,
            audio,
            cycle: 0,
        }
    }

    pub fn next(&mut self) -> gst::Buffer {
        let index = self.cycle;
        self.cycle += 1;
        let base = START + index * 10_800;
        let mut bytes = Vec::with_capacity(16 * 1024);
        bytes.extend(packet(0, index as u8 & 15, PAT));
        bytes.extend(packet(0x20, index as u8 & 15, PMT));
        for (coded, display) in [0, 2, 1].into_iter().enumerate() {
            let pcr = base + coded as u64 * 3600;
            let unit = &self.pictures[coded];
            let mut pes = vec![0, 0, 1, 0xe0];
            pes.extend(u16::try_from(unit.len() + 13).unwrap().to_be_bytes());
            pes.extend([0x80, 0xc0, 10]);
            pes.extend(timestamp(0x30, base + 10_800 + display * 3600));
            pes.extend(timestamp(0x10, pcr + 7200));
            pes.extend(unit);
            // Adaptation field with PCR on the first packet of each PES.
            for (j, payload) in pes.chunks(176).enumerate() {
                let mut ts = packet(0x41, self.video_cc, payload);
                self.video_cc = (self.video_cc + 1) & 15;
                if j == 0 {
                    ts[5] = 0x10;
                    ts[6..12].copy_from_slice(&((pcr << 15) | 0x7e00).to_be_bytes()[2..]);
                } else {
                    ts[1] = 0;
                }
                bytes.extend(ts);
            }
            // Five 24 ms PES packets span exactly three video frames.
            for n in [0..2, 2..4, 4..5][coded].clone() {
                let marker = index * 5 + n;
                let pts = base + 10_800 + 1080 + n * 2160;
                if let Some(clip) = &self.audio {
                    let offset = marker as usize % (clip.len() / audio::FRAME) * audio::FRAME;
                    let mut pes = [0; 14 + audio::FRAME];
                    pes[..9].copy_from_slice(&[0, 0, 1, 0xc0, 0, 0, 0x80, 0x80, 5]);
                    pes[4..6].copy_from_slice(&((audio::FRAME + 8) as u16).to_be_bytes());
                    pes[9..14].copy_from_slice(&timestamp(0x20, pts));
                    pes[14..].copy_from_slice(&clip[offset..offset + audio::FRAME]);
                    for (part, payload) in pes.chunks(183).enumerate() {
                        let mut ts = packet(0x42, self.audio_cc, payload);
                        self.audio_cc = (self.audio_cc + 1) & 15;
                        if part > 0 {
                            ts[1] = 0;
                        }
                        bytes.extend(ts);
                    }
                } else {
                    bytes.extend(pes_at(0x42, marker as u8 & 15, pts, &marker.to_be_bytes()));
                }
            }
        }
        gst::Buffer::from_mut_slice(bytes)
    }
}
