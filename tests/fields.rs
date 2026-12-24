use mpeg_ts::ts::{TsHeader, TsPacket};
use mpeg2::ts::{AdaptationFieldControl, FieldError, Packet};
use mpeg2ts_reader::packet::Packet as ReaderPacket;

fn frame(control: u8, body: &[u8]) -> [u8; 188] {
    let mut bytes = [0xff; 188];
    bytes[..4].copy_from_slice(&[0x47, 0x41, 0x23, control]);
    bytes[4..4 + body.len()].copy_from_slice(body);
    bytes
}

#[test]
fn compares_every_header_flag_counter_and_layout() {
    for flags in 0..8 {
        for last in 0..=u8::MAX {
            let mut bytes = frame(last, &[]);
            bytes[1] = (flags << 5) | 0x01;
            let packet = Packet::parse(&bytes).unwrap();
            let header = TsHeader::parse(&bytes[..4]).unwrap();
            let reader = ReaderPacket::try_new(&bytes).unwrap();
            assert_eq!(packet.transport_error_indicator(), header.tei);
            assert_eq!(
                packet.transport_error_indicator(),
                reader.transport_error_indicator()
            );
            assert_eq!(packet.payload_unit_start_indicator(), header.pusi);
            assert_eq!(
                packet.payload_unit_start_indicator(),
                reader.payload_unit_start_indicator()
            );
            assert_eq!(packet.transport_priority(), reader.transport_priority());
            assert_eq!(
                packet.transport_scrambling_control(),
                header.scrambling.to_bits()
            );
            assert_eq!(
                packet.transport_scrambling_control() != 0,
                reader.transport_scrambling_control().is_scrambled()
            );
            assert_eq!(
                packet.continuity_counter(),
                header.continuity_counter.value()
            );
            assert_eq!(
                packet.continuity_counter(),
                reader.continuity_counter().count()
            );
            let layout = match header.adaptation_field_control.to_bits() {
                0 => AdaptationFieldControl::Reserved,
                1 => AdaptationFieldControl::PayloadOnly,
                2 => AdaptationFieldControl::AdaptationOnly,
                3 => AdaptationFieldControl::AdaptationAndPayload,
                _ => unreachable!(),
            };
            assert_eq!(packet.adaptation_field_control(), layout);
        }
    }
}

fn assert_error(bytes: &[u8], error: FieldError) {
    // Invalid body syntax must never turn a valid frame into a framing error.
    let packet = Packet::parse(bytes).unwrap();
    assert_eq!(packet.adaptation_field(), Err(error));
    assert_eq!(packet.payload(), Err(error));
}

#[test]
fn checks_every_outer_length_before_slicing_the_packet() {
    for length in 0..=u8::MAX {
        assert_error(&frame(0, &[length]), FieldError::ReservedControl);
        for control in [0x10, 0x20, 0x30] {
            let bytes = frame(control, &[length, 0]);
            let packet = Packet::parse(&bytes).unwrap();
            let start = match control {
                0x10 => 4,
                0x20 if length == 183 => 188,
                0x30 if length <= 182 => 5 + usize::from(length),
                _ => {
                    assert_error(&bytes, FieldError::InvalidAdaptationLength(length));
                    continue;
                }
            };
            let field = packet.adaptation_field().unwrap();
            if control == 0x10 {
                assert!(field.is_none());
            } else {
                let field = field.unwrap();
                assert_eq!(field.as_bytes(), &bytes[5..start]);
                assert_eq!(field.as_bytes().as_ptr(), bytes[5..].as_ptr());
                assert!(!field.discontinuity_indicator());
                assert!(field.pcr().is_none());
            }
            let payload = packet.payload().unwrap();
            assert_eq!(payload, (start < 188).then_some(&bytes[start..]));
            assert_eq!(payload, TsPacket::parse(&bytes).unwrap().payload);
            assert_eq!(payload, ReaderPacket::try_new(&bytes).unwrap().payload());
        }
    }
}

fn clock_bytes(base: u64, extension: u16) -> [u8; 6] {
    let word = (base << 15) | (0x3f << 9) | u64::from(extension);
    word.to_be_bytes()[2..].try_into().unwrap()
}

#[test]
fn compares_clock_extremes_and_rejects_all_invalid_extensions() {
    for base in [0, 1, 90_000, (1 << 32) + 1, (1 << 33) - 1] {
        for ext in 0..=511 {
            for flag in [0x10, 0x08] {
                let mut bytes = frame(0x30, &[7, flag]);
                bytes[6..12].copy_from_slice(&clock_bytes(base, ext));
                let reference = TsPacket::parse(&bytes)
                    .unwrap()
                    .adaptation_field()
                    .unwrap()
                    .unwrap();
                let reader = ReaderPacket::try_new(&bytes)
                    .unwrap()
                    .adaptation_field()
                    .unwrap();
                let other = if flag == 0x10 {
                    reference.pcr
                } else {
                    reference.opcr
                }
                .unwrap();
                if ext >= 300 {
                    assert!(other.to_clock27().is_err());
                    assert_error(&bytes, FieldError::InvalidClockExtension(ext));
                    continue;
                }
                let field = Packet::parse(&bytes)
                    .unwrap()
                    .adaptation_field()
                    .unwrap()
                    .unwrap();
                let (actual, read) = if flag == 0x10 {
                    assert_eq!(field.opcr(), None);
                    (field.pcr().unwrap(), reader.pcr().unwrap())
                } else {
                    assert_eq!(field.pcr(), None);
                    (field.opcr().unwrap(), reader.opcr().unwrap())
                };
                assert_eq!((actual.base(), actual.extension()), (base, ext));
                assert_eq!(
                    (actual.base(), actual.extension()),
                    (read.base(), read.extension())
                );
                assert_eq!(actual.ticks_27mhz(), other.as_27mhz());
                assert_eq!(actual.ticks_27mhz(), base * 300 + u64::from(ext));
            }
        }
    }
}

#[test]
fn all_optional_fields_stay_in_the_borrowed_packet_for_every_stride() {
    let mut ts = frame(0x30, &[21, 0xff]);
    ts[6..12].copy_from_slice(&clock_bytes(123, 257));
    ts[12..18].copy_from_slice(&clock_bytes(456, 0));
    // Splice countdown, private data, extension without options, one stuffing byte.
    ts[18..26].copy_from_slice(&[0xfd, 3, 10, 20, 30, 1, 0x1f, 0xff]);
    ts[26] = 0x47;
    let reference = TsPacket::parse(&ts)
        .unwrap()
        .adaptation_field()
        .unwrap()
        .unwrap();
    for (prefix, suffix) in [(0, 0), (4, 0), (0, 16)] {
        let mut bytes = [0u8; 204];
        bytes[prefix..prefix + 188].copy_from_slice(&ts);
        let packet = Packet::parse(&bytes[..prefix + 188 + suffix]).unwrap();
        let field = packet.adaptation_field().unwrap().unwrap();
        assert!(field.discontinuity_indicator());
        assert!(field.random_access_indicator());
        assert!(field.elementary_stream_priority_indicator());
        assert_eq!(
            field.pcr().unwrap().ticks_27mhz(),
            reference.pcr.unwrap().as_27mhz()
        );
        assert_eq!(
            field.opcr().unwrap().ticks_27mhz(),
            reference.opcr.unwrap().as_27mhz()
        );
        assert_eq!(field.splice_countdown(), Some(-3));
        assert_eq!(field.splice_countdown(), reference.splice_countdown);
        assert_eq!(field.private_data(), reference.transport_private_data);
        assert_eq!(
            field.private_data().unwrap().as_ptr(),
            bytes[prefix + 20..].as_ptr()
        );
        assert_eq!(field.extension().unwrap().as_bytes(), &ts[24..25]);
        assert_eq!(
            field.extension().unwrap().as_bytes().as_ptr(),
            bytes[prefix + 24..].as_ptr()
        );
        let payload = packet.payload().unwrap().unwrap();
        assert_eq!(payload, &ts[26..]);
        assert_eq!(payload.as_ptr(), bytes[prefix + 26..].as_ptr());
    }
}

#[test]
fn extension_values_and_splice_markers_follow_the_declared_layout() {
    for opts in 0..8 {
        let mut ext = vec![0x1f | (opts << 5)];
        if opts & 4 != 0 {
            ext.extend([0x92, 0x34]);
        }
        if opts & 2 != 0 {
            ext.extend([0xe5, 0x43, 0x21]);
        }
        let splice = 7 + ext.len();
        if opts & 1 != 0 {
            ext.extend([0x5b, 0x24, 0x69, 0x46, 0x8b]);
        }
        let mut bytes = frame(0x30, &[2 + ext.len() as u8, 1, ext.len() as u8]);
        bytes[7..7 + ext.len()].copy_from_slice(&ext);
        let actual = Packet::parse(&bytes)
            .unwrap()
            .adaptation_field()
            .unwrap()
            .unwrap()
            .extension()
            .unwrap();
        let reference = TsPacket::parse(&bytes)
            .unwrap()
            .adaptation_field()
            .unwrap()
            .unwrap()
            .extension
            .unwrap();
        assert_eq!(
            actual.ltw_offset(),
            reference.ltw.map(|l| l.ltw_offset.get())
        );
        assert_eq!(
            actual.piecewise_rate(),
            reference.piecewise_rate.map(|r| r.get())
        );
        assert_eq!(
            actual.seamless_splice(),
            reference
                .seamless_splice
                .map(|s| (s.splice_type, s.dts_next_au))
        );
        assert_eq!(actual.descriptors(), None);
        if opts & 1 != 0 {
            assert_eq!(
                actual.seamless_splice(),
                Some((5, (5 << 30) | (0x1234 << 15) | 0x2345))
            );
            for i in [0, 2, 4] {
                let mut damaged = bytes;
                damaged[splice + i] &= !1;
                assert_error(&damaged, FieldError::InvalidSpliceMarker);
            }
        }
    }

    // Invalid LTW flag, then one opaque descriptor. The following payload
    // must not be interpreted as another descriptor.
    let bytes = frame(0x30, &[8, 1, 6, 0x8f, 0, 3, 0x22, 1, 0x42, 0x47]);
    let ext = Packet::parse(&bytes)
        .unwrap()
        .adaptation_field()
        .unwrap()
        .unwrap()
        .extension()
        .unwrap();
    assert_eq!(ext.ltw_offset(), None);
    assert_eq!(ext.descriptors(), Some(&bytes[10..13]));
}

#[test]
fn flags_are_independent_even_with_an_empty_field_or_empty_private_data() {
    let bytes = frame(0x30, &[0, 0xff]);
    let packet = Packet::parse(&bytes).unwrap();
    let empty = packet.adaptation_field().unwrap().unwrap();
    assert!(empty.as_bytes().is_empty());
    assert!(!empty.discontinuity_indicator());
    assert!(empty.private_data().is_none());
    assert_eq!(packet.payload().unwrap().unwrap()[0], 0xff);

    for flags in 0..8 {
        let bytes = frame(0x30, &[2, (flags << 5) | 2, 0]);
        let field = Packet::parse(&bytes)
            .unwrap()
            .adaptation_field()
            .unwrap()
            .unwrap();
        assert_eq!(field.discontinuity_indicator(), flags & 4 != 0);
        assert_eq!(field.random_access_indicator(), flags & 2 != 0);
        assert_eq!(field.elementary_stream_priority_indicator(), flags & 1 != 0);
        assert_eq!(field.private_data(), Some([].as_slice()));
        assert!(field.extension().is_none());
    }
}

#[test]
fn signalled_fields_may_not_consume_payload_or_stuffing_outside_their_length() {
    use FieldError::*;
    for (body, error) in [
        (&[6, 0x10][..], TruncatedPcr),
        (&[6, 0x08], TruncatedOpcr),
        (&[12, 0x18, 0, 0, 0, 0, 0x7e, 0], TruncatedOpcr),
        (&[1, 4], TruncatedSpliceCountdown),
        (&[1, 2], TruncatedPrivateData),
        (&[3, 2, 2, 0xab], TruncatedPrivateData),
        (&[1, 1], TruncatedExtension),
        (&[2, 1, 0], TruncatedExtension),
        (&[3, 1, 2, 0x1f], TruncatedExtension),
        (&[4, 1, 2, 0x9f], TruncatedExtension),
        (&[5, 1, 3, 0x5f], TruncatedExtension),
        (&[12, 5, 0, 5, 0x3f], TruncatedExtension),
        (&[5, 3, 2, 0xab, 0xcd, 1], TruncatedExtension),
    ] {
        assert_error(&frame(0x30, body), error);
    }
}

#[test]
fn each_optional_field_combination_fits_exactly_or_fails_before_the_payload() {
    // Use independent byte patterns for each component so that a skipped
    // component cannot accidentally point at an identical one.
    for flags in 1..=0x1f {
        let mut data = vec![flags];
        if flags & 0x10 != 0 {
            data.extend(clock_bytes(77, 42));
        }
        if flags & 0x08 != 0 {
            data.extend(clock_bytes(1234, 17));
        }
        if flags & 0x04 != 0 {
            data.push(0x80);
        }
        if flags & 0x02 != 0 {
            data.extend([2, 0x47, 0x00]);
        }
        if flags & 0x01 != 0 {
            // Flags, LTW and piecewise rate. Seamless splice adds five bytes.
            if flags & 0x04 != 0 {
                data.extend([11, 0xff, 0x80, 0, 0xc0, 0, 1, 1, 0, 1, 0, 1]);
            } else {
                data.extend([6, 0xdf, 0x80, 0, 0xc0, 0, 1]);
            }
        }
        let mut bytes = frame(0x30, &[data.len() as u8]);
        bytes[5..5 + data.len()].copy_from_slice(&data);
        let packet = Packet::parse(&bytes).unwrap();
        let field = packet.adaptation_field().unwrap().unwrap();
        assert_eq!(
            field.pcr().map(|p| p.base()),
            (flags & 0x10 != 0).then_some(77)
        );
        assert_eq!(
            field.opcr().map(|p| p.base()),
            (flags & 0x08 != 0).then_some(1234)
        );
        assert_eq!(field.splice_countdown(), (flags & 4 != 0).then_some(-128));
        assert_eq!(
            field.private_data(),
            (flags & 2 != 0).then_some(&[0x47, 0x00][..])
        );
        assert_eq!(field.extension().is_some(), flags & 1 != 0);
        assert_eq!(
            packet.payload().unwrap().unwrap().as_ptr(),
            bytes[5 + data.len()..].as_ptr()
        );

        for shorter in 1..data.len() {
            bytes[4] = shorter as u8;
            let packet = Packet::parse(&bytes).unwrap();
            assert!(
                packet.adaptation_field().is_err(),
                "flags {flags}, length {shorter}"
            );
            assert!(packet.payload().is_err());
        }
    }
}
