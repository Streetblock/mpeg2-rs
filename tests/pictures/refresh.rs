//! Two macroblocks per picture, 32 × 16, 25 Hz, progressive 4:2:0.
//! H.262 §§6.1.1.6, 6.2.5 and Tables B.3, B.12–B.14. Each P-picture
//! refreshes one macroblock or predicts both using zero motion.

pub fn sequence() -> Vec<u8> {
    vec![
        0, 0, 1, 0xb3, 2, 0, 16, 0x13, 9, 0xc4, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x8a, 0, 1, 0, 0,
    ]
}

// I-picture, temporal reference 0. All six DC differences are zero in
// each macroblock, so every sample in the initial reference is 128.
pub fn key() -> Vec<u8> {
    let mut unit = sequence();
    unit.extend([
        0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8, 0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80, 0, 0, 1, 1,
        0x43, 0x94, 0xa5, 0x22, 0x2e, 0x52, 0x94, 0x88, 0x80,
    ]);
    unit
}

fn predicted(tr: u16, slice: &[u8]) -> Vec<u8> {
    assert!(tr < 1024);
    let mut unit = vec![
        0,
        0,
        1,
        0,
        (tr >> 2) as u8,
        (tr as u8) << 6 | 0x17,
        0xff,
        0xfb,
        0x80,
        0,
        0,
        1,
        0xb5,
        0x81,
        0x1f,
        0xf3,
        0x41,
        0x80,
        0,
        0,
        1,
        1,
    ];
    unit.extend_from_slice(slice);
    unit
}

// Intra on the left (Y 129, Cb 130, Cr 125), copy on the right.
pub fn left(tr: u16) -> Vec<u8> {
    predicted(tr, &[0x42, 0x33, 0x4a, 0x52, 0xaa, 0x29, 0xc0])
}

// Copy on the left, intra on the right (Y 130, Cb 126, Cr 131).
pub fn right(tr: u16) -> Vec<u8> {
    predicted(tr, &[0x42, 0x78, 0xda, 0x94, 0xa5, 0x35, 0xc0])
}

pub fn copy(tr: u16) -> Vec<u8> {
    predicted(tr, &[0x42, 0x79, 0xc0])
}
