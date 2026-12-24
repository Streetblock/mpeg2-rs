use mpeg2::ts::{FrameError, Packet};
use mpeg2ts_reader::packet::Packet as ReaderPacket;

fn packet(pid: u16) -> [u8; 188] {
    let mut bytes = [0xff; 188];
    let [hi, lo] = pid.to_be_bytes();
    bytes[..4].copy_from_slice(&[0x47, 0x40 | hi, lo, 0x10]);
    bytes
}

#[test]
fn borrows_the_packet_and_masks_header_flags() {
    for pid in [0, 1, 0x123, 0x1ffe, 0x1fff] {
        let expected = packet(pid);
        for (prefix, suffix) in [(0, 0), (4, 0), (0, 16)] {
            let mut frame = vec![0x47; prefix + 188 + suffix];
            frame[prefix..prefix + 188].copy_from_slice(&expected);
            let parsed = Packet::parse(&frame).unwrap();
            assert_eq!(parsed.pid(), pid);
            assert_eq!(parsed.as_bytes(), expected);
            assert_eq!(parsed.as_bytes().as_ptr(), frame[prefix..].as_ptr());
        }
    }
}

#[test]
fn agrees_with_both_references_for_all_pid_and_flag_combinations() {
    let mut bytes = packet(0);
    for fields in 0..=u16::MAX {
        bytes[1..3].copy_from_slice(&fields.to_be_bytes());
        let header = mpeg_ts::ts::TsHeader::parse(&bytes[..4]).unwrap();
        let reader = ReaderPacket::try_new(&bytes).unwrap();
        let actual = Packet::parse(&bytes).unwrap().pid();
        assert_eq!(actual, header.pid.value());
        assert_eq!(actual, u16::from(reader.pid()));
    }
}

#[test]
fn rejects_partial_and_concatenated_frames() {
    for len in (0..=205)
        .filter(|n| ![188, 192, 204].contains(n))
        .chain([376, 408])
    {
        assert_eq!(
            Packet::parse(&vec![0x47; len]).unwrap_err(),
            FrameError::Size(len)
        );
    }
}

#[test]
fn checks_sync_at_the_layout_specific_offset() {
    for (size, offset) in [(188, 0), (192, 4), (204, 0)] {
        let mut frame = vec![0x47; size];
        frame[offset] = 0x12;
        assert_eq!(
            Packet::parse(&frame).unwrap_err(),
            FrameError::SyncByte(0x12)
        );
    }
}
