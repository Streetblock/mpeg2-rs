//! Independent hand-built sequences and intra pictures for decoder tests.
extern crate alloc;
use self::alloc::{vec, vec::Vec};

pub const GROUP: &[u8] = &[0, 0, 1, 0xb8, 0, 8, 0, 0x40];
pub const INTRA: &[u8] = &[0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8];
pub const CODING: &[u8] = &[0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80];
// Four luma blocks (+1 then unchanged), Cb +2 and Cr -3.
pub const DC: &str = "00110 10010 10010 10010 101010 100010";
pub const FLAT: &str = "10010 10010 10010 10010 0010 0010";

pub fn pack(fields: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (i, b) in fields
        .iter()
        .flat_map(|f| f.bytes())
        .filter(|&b| b != b' ')
        .enumerate()
    {
        assert!(matches!(b, b'0' | b'1'));
        if i % 8 == 0 {
            bytes.push(0);
        }
        bytes[i / 8] |= (b - b'0') << (7 - i % 8);
    }
    bytes
}

pub fn sequence(width: u16, height: u16) -> Vec<u8> {
    vec![
        0,
        0,
        1,
        0xb3,
        (width >> 4) as u8,
        ((width << 4) | (height >> 8)) as u8,
        height as u8,
        0x13,
        9,
        0xc4,
        0x23,
        0x80,
        0,
        0,
        1,
        0xb5,
        0x14,
        0x8a,
        0,
        1,
        0,
        0,
    ]
}

pub fn picture(row: u8, payload: &[&str]) -> Vec<u8> {
    [INTRA, CODING, &[0, 0, 1, row], &pack(payload)].concat()
}

pub fn sample() -> Vec<u8> {
    [
        sequence(16, 16).as_slice(),
        GROUP,
        &picture(1, &["00010 0 1 1", DC]),
    ]
    .concat()
}
