//! Hand-authored MPEG-1 pictures, shared by core, plugin and reference tests.
extern crate alloc;
use self::alloc::{vec, vec::Vec};

pub struct Probe {
    pub name: &'static str,
    pub constrained: bool,
    // Picture header and one slice, in coded order.
    pub pictures: &'static [&'static [u8]],
    // Coded input index, picture type and constant Y, Cb, Cr in display order.
    pub expected: &'static [(usize, u8, [u8; 3])],
}

pub const IPB: Probe = Probe {
    name: "MPEG-1 constrained I/P/B",
    constrained: true,
    pictures: &[
        // I0: first Y DC differential +1, Cb +2, Cr -3.
        &[
            0, 0, 1, 0, 0, 8, 0xe1, 0, 0, 0, 1, 1, 0x43, 0x34, 0xa5, 0x2a, 0xa2,
        ],
        // P2: one intra macroblock with zero differentials.
        &[
            0, 0, 1, 0, 0, 0x90, 0xe1, 0, 0x80, 0, 0, 1, 1, 0x42, 0x39, 0x4a, 0x52, 0x22,
        ],
        // B1: bidirectional prediction, zero motion, round each mean up.
        &[0, 0, 1, 0, 0, 0x58, 0xe1, 0, 0x88, 0, 0, 1, 1, 0x43, 0x78],
        // P3: copy P2 with zero motion. B1 never becomes a reference.
        &[0, 0, 1, 0, 0, 0xd0, 0xe1, 0, 0x80, 0, 0, 1, 1, 0x42, 0x70],
    ],
    expected: &[
        (0, 1, [129, 130, 125]),
        (2, 3, [129, 129, 127]),
        (1, 2, [128; 3]),
        (3, 2, [128; 3]),
    ],
};

pub const D_ONLY: Probe = Probe {
    name: "MPEG-1 D-only",
    constrained: false,
    // H.262 Annex D.9.6. Type 4 has six DC codes, no end-of-block codes
    // and a one-bit end_of_macroblock marker. The second picture resets DC.
    pictures: &[
        &[
            0, 0, 1, 0, 0, 0x20, 0xe1, 0, 0, 0, 1, 1, 0x43, 0x32, 0x4a, 0x88,
        ],
        &[
            0, 0, 1, 0, 0, 0x60, 0xe1, 0, 0, 0, 1, 1, 0x43, 0x92, 0x40, 0x80,
        ],
    ],
    expected: &[(0, 4, [129, 130, 125]), (1, 4, [128; 3])],
};

pub const HEADER: usize = 20;
pub const SPACING: usize = 24;
pub const END: &[u8] = &[0, 0, 1, 0xb7];

pub fn stream(probe: &Probe) -> Vec<u8> {
    // ISO/IEC 11172-2 §2.4.3. Square 16×16, 25 Hz, 4800 bit/s,
    // VBV size 1, no quantisation matrices. One closed GOP from time 0.
    let mut bytes = vec![
        0,
        0,
        1,
        0xb3,
        1,
        0,
        0x10,
        0x13,
        0,
        3,
        0x20,
        0x08 | (u8::from(probe.constrained) << 2),
        0,
        0,
        1,
        0xb8,
        0,
        8,
        0,
        0x40,
    ];
    // Zero stuffing gives each picture the same 24-byte interval. The
    // 7200-tick vbv_delay in each picture header spans two frame periods.
    for &picture in probe.pictures {
        let end = bytes.len() + SPACING;
        bytes.extend_from_slice(picture);
        bytes.resize(end, 0);
    }
    bytes.extend_from_slice(END);
    bytes
}
