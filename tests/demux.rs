//! End-to-end TS fixtures. No production table, PES or CRC writer is used.

#![cfg(feature = "alloc")]

use mpeg2::ts::{
    Packet, Synchronizer,
    demux::{Demuxer, Event, Issue},
    pes::PesError,
};
use std::collections::BTreeMap;

// Each short payload is padded on the adaptation side so the demuxer can
// never mistake stuffing for a byte of the supplied elementary stream.
fn ts(pid: u8, cc: u8, start: bool, payload: &[u8]) -> [u8; 188] {
    assert!(payload.len() <= 182);
    let mut packet = [0xff; 188];
    let control = if payload.is_empty() { 0x20 } else { 0x30 };
    packet[..6].copy_from_slice(&[
        0x47,
        u8::from(start) << 6,
        pid,
        control | cc,
        183 - payload.len() as u8,
        0,
    ]);
    packet[188 - payload.len()..].copy_from_slice(payload);
    packet
}

// The common case inside a video PES has no adaptation field.
fn video_continuation(cc: u8, byte: u8) -> [u8; 188] {
    let mut packet = [byte; 188];
    packet[..4].copy_from_slice(&[0x47, 0, 101, 0x10 | cc]);
    packet
}

// pointer_field, one current section and its CRC-32/MPEG-2 (H.222.0, Annex A).
fn section(table: u8, id: u8, version: u8, entries: &[u8]) -> Vec<u8> {
    let mut bytes = vec![
        0,
        table,
        0xb0,
        9 + entries.len() as u8,
        0,
        id,
        0xc1 | (version << 1),
        0,
        0,
    ];
    bytes.extend(entries);
    let mut crc = u32::MAX;
    for &byte in &bytes[1..] {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            let polynomial = if crc >> 31 == 1 { 0x04c11db7 } else { 0 };
            crc = (crc << 1) ^ polynomial;
        }
    }
    bytes.extend(crc.to_be_bytes());
    bytes
}

fn pat(version: u8, first_pmt: u8) -> Vec<u8> {
    section(0, 1, version, &[0, 1, 0xe0, first_pmt, 0, 2, 0xe0, 33])
}

fn pmt(program: u8, version: u8, video: u8, audio: u8) -> Vec<u8> {
    section(
        2,
        program,
        version,
        &[
            0xe0, video, 0xf0, 0, 2, 0xe0, video, 0xf0, 0, 3, 0xe0, audio, 0xf0, 6, 0x0a, 4, b'e',
            b'n', b'g', 0,
        ],
    )
}

fn pes(id: u8, data: &[u8]) -> Vec<u8> {
    // At 90 kHz, PTS is 1 s for both tracks, DTS is 960 ms for video.
    let header: &[u8] = match id {
        0xe0 => &[0x80, 0xc0, 10, 0x31, 0, 5, 0xbf, 0x21, 0x11, 0, 5, 0xa3, 1],
        0xc0 => &[0x80, 0x80, 5, 0x21, 0, 5, 0xbf, 0x21],
        _ => unreachable!(),
    };
    let length = u16::try_from(header.len() + data.len()).unwrap();
    let mut bytes = vec![0, 0, 1, id];
    bytes.extend(length.to_be_bytes());
    bytes.extend(header);
    bytes.extend(data);
    bytes
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Output {
    tracks: BTreeMap<u16, Vec<u8>>,
    starts: Vec<(u16, Option<i64>, Option<i64>)>,
    ends: Vec<u16>,
    issues: Vec<u16>,
    duplicates: Vec<u16>,
    aborted: Vec<u16>,
    reasons: Vec<Issue>,
    jumps: Vec<u16>,
    clocks: Vec<i64>,
    skipped: Vec<(u64, u64)>,
}

impl Output {
    fn record(&mut self, event: Event<'_>) {
        match event {
            Event::Skipped { offset, len } => self.skipped.push((offset, len)),
            Event::PesStart { pid, pts, dts, .. } => self.starts.push((pid, pts, dts)),
            Event::Data { pid, bytes } => self.tracks.entry(pid).or_default().extend(bytes),
            Event::PesEnd { pid } => self.ends.push(pid),
            Event::Issue { pid, reason } => {
                self.issues.push(pid);
                self.reasons.push(reason);
            }
            Event::Pcr { ticks_27mhz, .. } => self.clocks.push(ticks_27mhz),
            Event::Discontinuity { pid } => self.jumps.push(pid),
            Event::Duplicate { pid } => self.duplicates.push(pid),
            Event::PesAborted { pid } => self.aborted.push(pid),
            _ => {}
        }
    }

    fn send(&mut self, demux: &mut Demuxer, packet: [u8; 188]) {
        demux.push(Packet::parse(&packet).unwrap(), |e| self.record(e));
    }
}

fn first_program() -> (Demuxer, Output) {
    let mut d = Demuxer::new();
    let mut out = Output::default();
    out.send(&mut d, ts(0, 0, true, &pat(0, 32)));
    assert_eq!(d.programs().len(), 2);
    assert_eq!(d.selected_program(), Some(1));
    let map = pmt(1, 0, 101, 102);
    out.send(&mut d, ts(32, 0, true, &map[..13]));
    assert!(d.streams().is_empty());
    out.send(&mut d, ts(32, 1, false, &map[13..]));
    assert_eq!(d.streams().len(), 2);
    let audio = d.streams().iter().find(|s| s.pid == 102).unwrap();
    assert_eq!(audio.stream_type, 3);
    assert_eq!(audio.descriptors, [10, 4, b'e', b'n', b'g', 0]);
    assert!(out.issues.is_empty());
    (d, out)
}

#[test]
fn selects_each_program_and_emits_only_its_audio_and_video() {
    let (mut d, mut out) = first_program();
    out.send(&mut d, ts(201, 0, true, &pes(0xe0, b"too early")));
    let video = pes(0xe0, &[0, 0, 1, 0, 0x47, 0xff]);
    let first = ts(101, 15, true, &video[..21]);
    out.send(&mut d, first);
    out.send(&mut d, first); // Exact retransmission.
    out.send(&mut d, ts(101, 15, false, &[])); // No CC increment.
    out.send(&mut d, ts(102, 3, true, &pes(0xc0, b"one")));
    out.send(&mut d, ts(101, 0, false, &video[21..])); // Wrap.
    d.select_program(Some(2), |e| out.record(e));
    assert_eq!(d.selected_program(), Some(2));
    assert!(d.streams().is_empty());
    out.send(&mut d, ts(33, 0, true, &pmt(2, 0, 201, 202)));
    out.send(&mut d, ts(101, 1, true, &pes(0xe0, b"too late")));
    out.send(&mut d, ts(201, 1, true, &pes(0xe0, b"video")));
    out.send(&mut d, ts(202, 0, true, &pes(0xc0, b"two")));
    d.finish(|e| out.record(e));

    assert!(out.issues.is_empty());
    assert_eq!(out.duplicates, [101]);
    assert_eq!(out.tracks[&101], [0, 0, 1, 0, 0x47, 0xff]);
    assert_eq!(out.tracks[&102], b"one");
    assert_eq!(out.tracks[&201], b"video");
    assert_eq!(out.tracks[&202], b"two");
    assert_eq!(out.ends, [102, 101, 201, 202]);
    assert_eq!(
        out.starts,
        [
            (101, Some(90_000), Some(86_400)),
            (102, Some(90_000), None),
            (201, Some(90_000), Some(86_400)),
            (202, Some(90_000), None),
        ]
    );
}

#[test]
fn bounded_continuations_end_immediately_at_or_inside_a_full_packet() {
    let mut body = vec![b'B'; 1 + 184 + 184];
    body[0] = b'A';
    body[185..].fill(b'C');
    for len in [body.len(), body.len() - 1] {
        let (mut d, mut out) = first_program();
        let video = pes(0xe0, &body[..len]);
        let header_len = video.len() - len;
        // Split the PTS field, then complete the header with one data byte.
        out.send(&mut d, ts(101, 13, true, &video[..11]));
        out.send(&mut d, ts(101, 14, false, &video[11..=header_len]));
        let middle = video_continuation(15, b'B');
        out.send(&mut d, middle);
        out.send(&mut d, middle);
        assert_eq!(out.starts, [(101, Some(90_000), Some(86_400))]);
        assert_eq!(out.duplicates, [101]);
        assert_eq!(out.tracks[&101], &body[..185]);
        assert!(out.ends.is_empty());

        out.send(&mut d, video_continuation(0, b'C'));
        assert_eq!(out.ends, [101]);
        out.send(&mut d, video_continuation(1, b'D'));
        d.finish(|e| out.record(e));
        assert_eq!(out.tracks[&101], &body[..len]);
        assert_eq!(out.ends, [101]);
        assert!(out.aborted.is_empty());
        assert!(out.reasons.is_empty());
    }
}

#[test]
fn changed_continuation_with_repeated_counter_aborts_until_next_start() {
    let (mut d, mut out) = first_program();
    let mut video = pes(0xe0, b"start");
    video[4..6].fill(0);
    out.send(&mut d, ts(101, 0, true, &video));
    let mut middle = video_continuation(1, b'B');
    out.send(&mut d, middle);
    middle[187] ^= 1;
    out.send(&mut d, middle);
    out.send(&mut d, video_continuation(2, b'C'));
    assert!(out.duplicates.is_empty());
    assert_eq!(out.aborted, [101]);
    assert_eq!(
        out.reasons,
        [Issue::Continuity {
            expected: 2,
            received: 1
        }]
    );
    assert!(out.ends.is_empty());
    out.send(&mut d, ts(101, 3, true, &pes(0xe0, b"new")));
    assert_eq!(
        out.tracks[&101],
        [b"start".as_slice(), &[b'B'; 184], b"new"].concat()
    );
    assert_eq!(out.ends, [101]);
}

#[test]
fn corrupt_or_scrambled_continuations_never_reach_the_consumer() {
    let mut video = pes(0xe0, b"start");
    video[4..6].fill(0);
    for (flag_byte, flag, issue) in [
        (1, 0x80, Issue::TransportError),
        (3, 0x80, Issue::Scrambled(2)),
    ] {
        let (mut d, mut out) = first_program();
        let mut bad = video_continuation(3, 3);
        bad[flag_byte] |= flag;
        let frames = [
            ts(101, 0, true, &video),
            video_continuation(1, 1),
            video_continuation(2, 2),
            bad,
            video_continuation(4, 4),
            ts(101, 5, true, &pes(0xe0, b"next")),
        ];
        d.push_packets(frames.iter().map(|p| Packet::parse(p).unwrap()), |e| {
            out.record(e)
        });
        d.finish(|e| out.record(e));
        assert_eq!(out.reasons, [issue]);
        assert_eq!(out.aborted, [101]);
        assert_eq!(out.ends, [101]);
        assert_eq!(
            out.tracks[&101],
            [b"start".as_slice(), &[1; 184], &[2; 184], b"next"].concat()
        );
    }
}

#[test]
fn blocks_match_single_packets_across_runs_losses_and_pmt_changes() {
    let mut video = pes(0xe0, b"start");
    video[4..6].fill(0);
    let audio = pes(0xc0, b"audio");
    let reordered = section(
        2,
        1,
        1,
        &[
            0xe0, 101, 0xf0, 0, 3, 0xe0, 102, 0xf0, 0, 2, 0xe0, 101, 0xf0, 0,
        ],
    );
    let frames = [
        ts(101, 14, true, &video),
        video_continuation(15, 1),
        video_continuation(0, 2),
        video_continuation(0, 2), // retransmission after wrap
        ts(102, 0, true, &audio[..15]),
        video_continuation(1, 3),
        video_continuation(2, 4),
        ts(32, 2, true, &reordered),
        video_continuation(2, 4), // saved packet follows the track
        ts(102, 1, false, &audio[15..]),
        video_continuation(3, 5),
        video_continuation(4, 6),
        video_continuation(4, 7), // different data at the same CC
        ts(101, 5, true, &video),
        video_continuation(6, 8),
        video_continuation(7, 9),
        video_continuation(9, 10), // missing CC 8
        ts(101, 10, true, &video),
        video_continuation(11, 11),
        video_continuation(12, 12),
        ts(32, 3, true, &pmt(1, 2, 103, 102)),
        video_continuation(13, 13), // removed PID
        ts(103, 0, true, &video),   // drained only at EOF
    ];
    let (mut d, mut expected) = first_program();
    for frame in &frames {
        expected.send(&mut d, *frame);
    }
    d.finish(|e| expected.record(e));
    assert_eq!(expected.duplicates, [101, 101]);
    assert_eq!(expected.issues, [101, 101]);
    assert_eq!(expected.aborted, [101, 101, 101]);
    assert_eq!(expected.ends, [102, 103]);
    assert_eq!(expected.tracks[&101].len(), 3 * b"start".len() + 10 * 184);
    assert_eq!(expected.tracks[&102], b"audio");
    assert_eq!(expected.tracks[&103], b"start");

    let packets = frames.each_ref().map(|frame| Packet::parse(frame).unwrap());
    for split in 0..=packets.len() {
        let (mut d, mut out) = first_program();
        for block in [&packets[..split], &packets[split..]] {
            d.push_packets(block.iter().copied(), |e| out.record(e));
        }
        d.finish(|e| out.record(e));
        assert_eq!(out, expected, "packet split {split}");
    }

    // Lose framing between a packet and its retransmission, then truncate EOF.
    let mut input = frames[..3].as_flattened().to_vec();
    input.push(0xaa);
    input.extend_from_slice(frames[3..].as_flattened());
    expected.skipped = vec![(3 * 188, 1), (input.len() as u64, 2)];
    input.extend([0x47, 0]);
    for size in [1, 187, 188, 377, 1316, input.len()] {
        let (mut d, mut out) = first_program();
        let mut sync = Synchronizer::new();
        for chunk in input.chunks(size) {
            d.feed(&mut sync, chunk, |e| out.record(e));
        }
        d.finish_stream(&mut sync, |e| out.record(e));
        assert_eq!(out, expected, "byte chunk {size}");
        d.finish_stream(&mut sync, |_| panic!("duplicate EOF"));
    }
}

#[test]
fn packet_loss_discards_only_the_damaged_pes_until_its_next_start() {
    let (mut d, mut out) = first_program();
    let audio = pes(0xc0, b"uninterrupted");
    let video = pes(0xe0, b"damaged");
    out.send(&mut d, ts(102, 2, true, &audio[..17]));
    out.send(&mut d, ts(101, 5, true, &video[..8]));
    // Video CC 6 was lost in the middle of the PES header.
    out.send(&mut d, ts(101, 7, false, &video[12..]));
    out.send(&mut d, ts(102, 3, false, &audio[17..]));
    out.send(&mut d, ts(101, 8, true, &pes(0xe0, b"recovered")));
    d.finish(|e| out.record(e));
    assert!(!out.issues.is_empty());
    assert!(out.issues.iter().all(|&pid| pid == 101));
    assert_eq!(out.aborted, [101]);
    assert_eq!(out.tracks[&102], b"uninterrupted");
    assert_eq!(out.tracks[&101], b"recovered");
    assert_eq!(out.ends, [102, 101]);
}

#[test]
fn repeated_tables_preserve_an_unbounded_pes_until_eof() {
    let mut d = Demuxer::new();
    let mut out = Output::default();
    d.select_program(Some(2), |e| out.record(e));
    out.send(&mut d, ts(0, 0, true, &pat(0, 32)));
    assert_eq!(d.selected_program(), Some(2));
    out.send(&mut d, ts(33, 0, true, &pmt(2, 0, 201, 202)));
    let mut video = pes(0xe0, b"one continuous PES");
    video[4..6].fill(0);
    out.send(&mut d, ts(201, 0, true, &video[..22]));
    out.send(&mut d, ts(0, 1, true, &pat(0, 32)));
    out.send(&mut d, ts(33, 1, true, &pmt(2, 0, 201, 202)));
    out.send(&mut d, ts(201, 1, false, &video[22..]));
    assert!(out.ends.is_empty());
    assert_eq!(out.tracks[&201], b"one continuous PES");
    d.finish(|e| out.record(e));
    assert_eq!(out.ends, [201]);
    assert!(out.aborted.is_empty());
    assert!(out.issues.is_empty());
}

#[test]
fn updates_routing_only_after_valid_tables_and_retires_old_pids() {
    let (mut d, mut out) = first_program();
    let map = pmt(1, 1, 103, 102);
    let mut bad = map.clone();
    *bad.last_mut().unwrap() ^= 1;
    out.send(&mut d, ts(32, 2, true, &bad));
    assert_eq!(out.issues, [32]);
    out.send(&mut d, ts(101, 0, true, &pes(0xe0, b"before")));
    out.send(&mut d, ts(32, 3, true, &map));
    out.send(&mut d, ts(101, 1, true, &pes(0xe0, b"removed")));
    out.send(&mut d, ts(103, 0, true, &pes(0xe0, b"after")));

    // PAT remaps program 1 to an entirely different PMT PID.
    out.send(&mut d, ts(0, 1, true, &pat(1, 34)));
    assert!(d.streams().is_empty());
    out.send(&mut d, ts(32, 4, true, &pmt(1, 2, 105, 106)));
    out.send(&mut d, ts(103, 1, true, &pes(0xe0, b"stale")));
    out.send(&mut d, ts(105, 0, true, &pes(0xe0, b"wrong PMT")));
    out.send(&mut d, ts(34, 0, true, &pmt(1, 0, 107, 108)));
    out.send(&mut d, ts(107, 0, true, &pes(0xe0, b"remapped")));
    d.finish(|e| out.record(e));
    assert_eq!(out.ends, [101, 103, 107]);
    assert_eq!(out.tracks.len(), 3);
    assert_eq!(out.tracks[&101], b"before");
    assert_eq!(out.tracks[&103], b"after");
    assert_eq!(out.tracks[&107], b"remapped");
}

fn stamp(prefix: u8, value: u64) -> [u8; 5] {
    [
        (prefix << 4) | ((value >> 29) as u8 & 14) | 1,
        (value >> 22) as u8,
        ((value >> 14) as u8 & 0xfe) | 1,
        (value >> 7) as u8,
        (value << 1) as u8 | 1,
    ]
}

fn with_pcr(mut frame: [u8; 188], base: u64, ext: u16) -> [u8; 188] {
    assert!(frame[4] >= 7);
    frame[5] |= 0x10;
    frame[6..12].copy_from_slice(&((base << 15) | 0x7e00 | u64::from(ext)).to_be_bytes()[2..]);
    frame
}

#[test]
fn separates_clock_rollover_from_signalled_jumps_and_reordered_pts() {
    const WRAP: u64 = 1 << 33;
    let (mut d, mut out) = first_program();
    out.send(&mut d, with_pcr(ts(101, 0, false, &[]), WRAP - 9, 299));
    let mut picture = pes(0xe0, b"before");
    picture[9..14].copy_from_slice(&stamp(3, 5));
    picture[14..19].copy_from_slice(&stamp(1, WRAP - 2));
    out.send(&mut d, ts(101, 1, true, &picture));
    out.send(&mut d, with_pcr(ts(101, 1, false, &[]), 0, 1));
    picture[9..14].copy_from_slice(&stamp(3, 3));
    picture[14..19].copy_from_slice(&stamp(1, 2));
    out.send(&mut d, ts(101, 2, true, &picture[..10]));
    // An indicator can precede the actual new PCR on this PID.
    let mut continuation = ts(101, 3, false, &picture[10..]);
    continuation[5] |= 0x80;
    out.send(&mut d, continuation);
    let mut jump = with_pcr(ts(101, 12, false, &[]), 77, 12);
    jump[5] |= 0x80;
    out.send(&mut d, jump);
    out.send(&mut d, ts(101, 13, true, &pes(0xe0, b"after")));
    let period = WRAP as i64;
    assert_eq!(
        out.clocks,
        [(period - 9) * 300 + 299, period * 300 + 1, 77 * 300 + 12]
    );
    assert_eq!(
        out.starts,
        [
            (101, Some(period + 5), Some(period - 2)),
            (101, Some(period + 3), Some(period + 2)),
            (101, Some(90_000), Some(86_400)),
        ]
    );
    assert_eq!(out.jumps, [101, 101]);
    assert!(out.aborted.is_empty());
    assert!(out.reasons.is_empty());
}

#[test]
fn a_sparse_track_uses_the_current_program_clock() {
    let (mut d, mut out) = first_program();
    out.send(&mut d, ts(102, 0, true, &pes(0xc0, b"a")));
    for hour in 0..=14 {
        out.send(
            &mut d,
            with_pcr(ts(101, 0, false, &[]), 324_000_000 * hour, 0),
        );
    }
    let mut audio = pes(0xc0, b"b");
    audio[9..14].copy_from_slice(&stamp(2, 4_536_000_000));
    out.send(&mut d, ts(102, 1, true, &audio));
    assert_eq!(out.starts[1], (102, Some(4_536_000_000), None));
}

#[test]
fn retransmission_may_change_pcr_but_not_payload() {
    let (mut d, mut out) = first_program();
    let first = ts(101, 3, true, &pes(0xe0, b"one"));
    out.send(&mut d, with_pcr(first, 22, 0));
    out.send(&mut d, with_pcr(first, 23, 0));
    out.send(&mut d, ts(101, 3, true, &pes(0xe0, b"changed")));
    assert_eq!(out.duplicates, [101]);
    assert_eq!(out.clocks, [22 * 300, 23 * 300]);
    assert_eq!(
        out.reasons,
        [Issue::Continuity {
            expected: 4,
            received: 3
        }]
    );
    let second = ts(101, 4, true, &pes(0xe0, b"two"));
    for _ in 0..3 {
        out.send(&mut d, second);
    }
    assert_eq!(out.reasons.last(), Some(&Issue::ExcessDuplicate));
    assert_eq!(out.tracks[&101], b"onechangedtwo");
}

#[test]
fn rejects_bad_and_scrambled_payload_and_recovers_on_a_new_start() {
    let (mut d, mut out) = first_program();
    let video = pes(0xe0, b"damaged");
    out.send(&mut d, ts(101, 1, true, &video[..5]));
    let mut corrupt = ts(101, 2, false, &video[5..]);
    corrupt[1] |= 0x80;
    out.send(&mut d, corrupt);
    let mut encrypted = ts(101, 3, true, &video);
    encrypted[3] |= 0x80;
    out.send(&mut d, encrypted);
    let mut audio = pes(0xc0, b"not video");
    audio[4..6].fill(0);
    out.send(&mut d, ts(102, 0, true, &audio));
    out.send(&mut d, ts(101, 4, true, &pes(0xe0, b"ok")));
    assert_eq!(
        out.reasons,
        [
            Issue::TransportError,
            Issue::Scrambled(2),
            Issue::Pes(PesError::InvalidLength)
        ]
    );
    assert_eq!(out.tracks[&101], b"ok");
    assert!(!out.tracks.contains_key(&102));
}

#[test]
fn metadata_change_preserves_audio_but_replacing_video_aborts_the_old_pid() {
    let (mut d, mut out) = first_program();
    let audio = pes(0xc0, b"still here");
    out.send(&mut d, ts(102, 0, true, &audio[..8]));
    out.send(&mut d, ts(101, 0, true, &pes(0xe0, b"bye")[..12]));
    let map = section(
        2,
        1,
        1,
        &[
            0xe0, 103, 0xf0, 0, 3, 0xe0, 102, 0xf0, 6, 0x0a, 4, b'd', b'e', b'u', 0, 2, 0xe0, 103,
            0xf0, 0,
        ],
    );
    out.send(&mut d, ts(32, 2, true, &map));
    out.send(&mut d, ts(102, 1, false, &audio[8..]));
    assert_eq!(out.aborted, [101]);
    assert_eq!(out.tracks[&102], b"still here");
    assert_eq!(out.ends, [102]);
    assert!(out.issues.is_empty());
}

#[test]
fn mutations_keep_track_and_packet_lifetimes_consistent() {
    use std::collections::BTreeSet;
    let cases = std::env::var("MPEG2_FUZZ_CASES")
        .map(|n| n.parse::<u32>().unwrap())
        .unwrap_or(128);
    let mut data = pes(0xe0, b"split video payload");
    data[4..6].fill(0);
    let seed_packets = [
        ts(0, 0, true, &pat(0, 32)),
        ts(32, 0, true, &pmt(1, 0, 101, 102)),
        ts(101, 0, true, &data[..7]),
        ts(102, 0, true, &pes(0xc0, b"frame")),
        ts(101, 1, false, &data[7..]),
        video_continuation(2, 0x11),
        video_continuation(3, 0x22),
        video_continuation(4, 0x33),
        ts(32, 1, true, &pmt(1, 1, 103, 102)),
        ts(103, 0, true, &data),
        ts(0, 1, true, &pat(1, 34)),
        ts(34, 0, true, &pmt(1, 0, 104, 105)),
        ts(104, 0, true, &data),
    ];
    for seed in 1..=cases {
        let mut state = seed;
        let mut random = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state as usize
        };
        let mut input = seed_packets;
        for _ in 0..=random() % 9 {
            let frame = &mut input[random() % seed_packets.len()];
            // Target TS headers and the short table / PES payloads near the end.
            let i = match random() % 3 {
                0 => 1 + random() % 11,
                1 => 1 + random() % 187,
                _ => 187 - random() % 38,
            };
            frame[i] ^= (random() >> 16) as u8;
        }
        let mut demux = Demuxer::new();
        let mut active = BTreeSet::new();
        let mut routes = BTreeSet::new();
        let mut emit = |event: Event<'_>| match event {
            Event::Pmt { streams, .. } => {
                routes = streams.iter().map(|stream| stream.pid).collect();
                assert!(active.is_subset(&routes), "seed {seed}");
            }
            Event::Selection(_) => {
                assert!(active.is_empty(), "seed {seed}");
                routes.clear();
            }
            Event::PesStart { pid, .. } => {
                assert!(routes.contains(&pid) && active.insert(pid), "seed {seed}");
            }
            Event::Data { pid, bytes } => {
                assert!(active.contains(&pid) && !bytes.is_empty(), "seed {seed}");
            }
            Event::PesEnd { pid } => assert!(active.remove(&pid), "seed {seed}"),
            Event::PesAborted { pid } => {
                active.remove(&pid);
            }
            _ => {}
        };
        for block in input.chunks(1 + seed as usize % input.len()) {
            demux.push_packets(block.iter().map(|f| Packet::parse(f).unwrap()), &mut emit);
        }
        demux.finish(emit);
        assert!(active.is_empty(), "seed {seed}");
    }
}

#[test]
fn dedicated_pcr_and_private_sections_never_enter_the_pes_parser() {
    let (mut d, mut out) = first_program();
    let map = section(2, 1, 1, &[0xe0, 110, 0xf0, 0, 5, 0xe0, 111, 0xf0, 0]);
    out.send(&mut d, ts(32, 2, true, &map));
    assert_eq!(d.pcr_pid(), Some(110));
    out.send(&mut d, with_pcr(ts(110, 0, false, &[]), 4, 17));
    let input = ts(111, 0, true, &[0, 0xaa, 0xbb]);
    let mut sections = 0;
    d.push(Packet::parse(&input).unwrap(), |event| match event {
        Event::SectionPayload {
            pid: 111,
            start: true,
            bytes: [0, 0xaa, 0xbb],
        } => sections += 1,
        other => panic!("unexpected event {other:?}"),
    });
    assert_eq!(sections, 1);
    assert_eq!(out.clocks, [1217]);
    assert!(out.reasons.is_empty());
}

#[test]
fn finish_reports_incomplete_pes_and_sections_then_keeps_only_the_requested_program() {
    let (mut d, mut out) = first_program();
    d.select_program(Some(1), |event| out.record(event));
    out.send(&mut d, ts(101, 0, true, &pes(0xe0, b"unfinished")[..20]));
    out.send(&mut d, ts(32, 2, true, &pmt(1, 1, 107, 108)[..8]));
    d.finish(|event| out.record(event));
    assert_eq!(out.aborted, [101]);
    assert_eq!(
        out.reasons,
        [
            Issue::Psi(mpeg2::ts::demux::PsiError::Incomplete),
            Issue::Pes(PesError::Truncated)
        ]
    );
    assert!(d.programs().is_empty() && d.streams().is_empty());
    assert_eq!(d.selected_program(), None);
    d.finish(|_| panic!("duplicate EOF"));
    // The automatic choice would be program 2, but the explicit request persists.
    let reordered = section(0, 3, 0, &[0, 2, 0xe0, 33, 0, 1, 0xe0, 32]);
    out.send(&mut d, ts(0, 0, true, &reordered));
    assert_eq!(d.selected_program(), Some(1));
    d.select_program(Some(7), |event| out.record(event));
    assert_eq!(d.selected_program(), None);
    d.select_program(None, |event| out.record(event));
    assert_eq!(d.selected_program(), Some(2));
}
