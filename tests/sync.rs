use mpeg_ts::resync::{ResyncConfig, TsResync};
use mpeg2::ts::{FrameFormat, SyncEvent, Synchronizer};

const FORMATS: [FrameFormat; 3] = [FrameFormat::Ts188, FrameFormat::M2ts192, FrameFormat::Ts204];
type Record = (u64, FrameFormat, u16, [u8; 188]);

fn stream(format: FrameFormat) -> Vec<u8> {
    let size = format.frame_len();
    let mut bytes = vec![0; 12 * size];
    for (i, frame) in bytes.chunks_exact_mut(size).enumerate() {
        let ts = &mut frame[format.sync_offset()..][..188];
        ts[..4].copy_from_slice(&[0x47, 0x41, i as u8, 0x10]);
        // A plausible header in the payload, at a different phase each time.
        ts[32 + i..36 + i].copy_from_slice(&[0x47, 0x41, 0xee, 0x10]);
    }
    bytes
}

fn reference(format: FrameFormat, bytes: &[u8]) -> Vec<Record> {
    let mut sync = TsResync::new(ResyncConfig::standard());
    let mut packets = sync.feed(bytes);
    sync.finish();
    packets.extend(sync.take_tail_packets());
    assert_eq!(packets.len(), 12);
    packets
        .into_iter()
        .enumerate()
        .map(|(i, packet)| {
            (
                (i * format.frame_len()) as u64,
                format,
                0x100 + i as u16,
                packet,
            )
        })
        .collect()
}

fn observe<'a>(mut sync: Synchronizer, chunks: impl IntoIterator<Item = &'a [u8]>) -> Vec<Record> {
    let mut records = Vec::new();
    let mut next = 0;
    let mut input_len = 0;
    // Gaps may be reported in pieces. Every byte must be accounted for once.
    let mut record = |event: SyncEvent<'_>| match event {
        SyncEvent::Packet {
            offset,
            format,
            packet,
        } => {
            assert_eq!(offset, next);
            records.push((
                offset,
                format,
                packet.pid(),
                packet.as_bytes().try_into().unwrap(),
            ));
            next += format.frame_len() as u64;
        }
        SyncEvent::Skipped { offset, len } => {
            assert_eq!(offset, next);
            assert!(len > 0);
            next += len;
        }
    };
    for chunk in chunks {
        input_len += chunk.len() as u64;
        sync.feed(chunk, &mut record);
    }
    sync.finish(record);
    assert_eq!(next, input_len);
    records
}

#[test]
fn matches_reference_at_every_split() {
    for format in FORMATS {
        let bytes = stream(format);
        let expected = reference(format, &bytes);
        for split in 0..=bytes.len() {
            let (left, right) = bytes.split_at(split);
            for sync in [Synchronizer::new(), Synchronizer::with_format(format)] {
                assert_eq!(
                    observe(sync, [left, right]),
                    expected,
                    "{format:?}, split {split}"
                );
            }
        }
    }
}

#[test]
fn locked_run_waits_for_the_next_sync_byte_and_recovers_if_it_is_damaged() {
    for format in FORMATS {
        let size = format.frame_len();
        let boundary = 6 * size + format.sync_offset();
        for damaged in [false, true] {
            let mut input = stream(format);
            if damaged {
                input[boundary] = 0;
            }
            let mut sync = Synchronizer::new();
            let mut index = 0;
            let mut collect = |event: SyncEvent<'_>| {
                let (offset, pid) = match event {
                    SyncEvent::Packet { offset, packet, .. } => (offset, Some(packet.pid())),
                    SyncEvent::Skipped { offset, len } => {
                        assert_eq!(len, size as u64);
                        (offset, None)
                    }
                };
                assert_eq!(offset, (index * size) as u64);
                assert_eq!(
                    pid,
                    (!(damaged && index == 6)).then_some(0x100 + index as u16)
                );
                index += 1;
            };
            sync.feed(&input[..6 * size], &mut collect);
            assert_eq!(sync.buffered_len(), size);
            sync.feed(&input[6 * size..boundary], &mut collect);
            assert_eq!(sync.buffered_len(), size + format.sync_offset());
            sync.feed(&input[boundary..=boundary], &mut collect);
            let held = if damaged { size } else { 0 };
            assert_eq!(sync.buffered_len(), held + format.sync_offset() + 1);
            assert_eq!(sync.format(), Some(format));
            sync.feed(&input[boundary + 1..], &mut collect);
            sync.finish(collect);
            assert_eq!(index, 12);
        }
    }
}

#[test]
fn ignores_false_sync_bytes_in_leading_junk_and_m2ts_prefixes() {
    let format = FrameFormat::M2ts192;
    let mut bytes = stream(format);
    let mut expected = reference(format, &bytes);
    for frame in bytes.chunks_exact_mut(format.frame_len()) {
        frame[0] = 0x47; // The prefix looks like a header with reserved adaptation control.
    }
    let junk = [0x47, 0x01, 0x02, 0x10, 0x55];
    for record in &mut expected {
        record.0 += junk.len() as u64;
    }
    let input = [junk.as_slice(), &bytes].concat();
    assert_eq!(observe(Synchronizer::new(), input.chunks(1)), expected);
}

#[test]
fn recovers_after_a_lost_sync_byte_and_an_extra_byte_before_a_frame() {
    for format in FORMATS {
        let size = format.frame_len();
        let mut bytes = stream(format);
        let mut expected = reference(format, &bytes);
        bytes.remove(4 * size + format.sync_offset());
        bytes.insert(8 * size - 1, 0xaa);
        expected.remove(4);
        // Frames 5–7 shifted by one byte. Frame 8 is back at its original offset.
        for record in &mut expected[4..7] {
            record.0 -= 1;
        }
        // Leave an incomplete final frame after regaining sync.
        bytes.pop();
        expected.pop();
        for chunk in [1, 187, 1316, bytes.len()] {
            assert_eq!(
                observe(Synchronizer::new(), bytes.chunks(chunk)),
                expected,
                "{format:?}, chunk {chunk}"
            );
        }
    }
}

#[test]
fn all_changes_of_framing_preserve_whole_frames() {
    for from in FORMATS {
        for to in FORMATS {
            let mut input = stream(from);
            let mut expected = reference(from, &input);
            let next = stream(to);
            let mut records = reference(to, &next);
            for record in &mut records {
                record.0 += input.len() as u64;
            }
            input.extend(next);
            expected.extend(records);
            for chunk in [1, 200, input.len()] {
                let actual = observe(Synchronizer::new(), input.chunks(chunk));
                assert_eq!(actual[11].0, expected[11].0, "{from:?} to {to:?}");
                assert_eq!(actual, expected);
            }
        }
    }
}

#[test]
fn reacquires_two_good_frames_before_a_truncated_tail() {
    for format in FORMATS {
        let mut input = stream(format);
        let mut expected = reference(format, &input);
        expected.remove(9);
        input[9 * format.frame_len() + format.sync_offset()] = 0;
        input.extend([0; 36]);
        for chunk in [1, 93, input.len()] {
            let actual = observe(Synchronizer::new(), input.chunks(chunk));
            assert_eq!(actual.len(), 11);
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn recovers_the_last_frame_after_a_missing_payload_byte() {
    for format in FORMATS {
        let size = format.frame_len();
        let mut bytes = stream(format);
        let mut expected = reference(format, &bytes);
        bytes.remove(10 * size + 27);
        expected.remove(10);
        expected.last_mut().unwrap().0 -= 1;
        for chunk in [1, 188, 615, bytes.len()] {
            let actual = observe(Synchronizer::new(), bytes.chunks(chunk));
            assert_eq!(actual.last().unwrap().0, (11 * size - 1) as u64);
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn finish_drains_short_inputs_and_reset_discards_old_bytes() {
    for format in FORMATS {
        let size = format.frame_len();
        let bytes = stream(format);
        for frames in 0..=2 {
            let input = &bytes[..frames * size];
            for mut sync in [Synchronizer::new(), Synchronizer::with_format(format)] {
                sync.feed(&bytes[..100], |_| panic!("unexpected short frame"));
                sync.reset();
                let expected = reference(format, &bytes);
                assert_eq!(observe(sync, input.chunks(1)), &expected[..frames]);
            }
        }
        // A known frame followed by a truncated header is recoverable even
        // when there isn't enough input for automatic format detection.
        let mut sync = Synchronizer::with_format(format);
        for _ in 0..2 {
            sync.feed(&bytes[..size + 1], |_| panic!("premature lock"));
            let mut events = Vec::new();
            sync.finish(|event| match event {
                SyncEvent::Packet {
                    offset, format: f, ..
                } => {
                    assert_eq!(f, format);
                    events.push((offset, size as u64));
                }
                SyncEvent::Skipped { offset, len } => events.push((offset, len)),
            });
            assert_eq!(events, [(0, size as u64), (size as u64, 1)]);
            assert_eq!(sync.format(), None);
            assert_eq!(sync.buffered_len(), 0);
            sync.finish(|_| panic!("duplicate event"));
        }
    }
}

#[test]
fn repeated_sync_bytes_without_valid_control_are_one_gap() {
    let mut sync = Synchronizer::new();
    for _ in 0..20 {
        sync.feed(&[0x47; 4096], |_| panic!("reserved layout"));
        assert!(sync.buffered_len() < 616);
    }
    let mut gaps = vec![];
    sync.finish(|event| match event {
        SyncEvent::Packet { .. } => panic!("false positive"),
        SyncEvent::Skipped { offset, len } => gaps.push((offset, len)),
    });
    assert_eq!(gaps, [(0, 20 * 4096)]);
}
