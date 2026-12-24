// H.222.0 §2.4.4. Pointer, section and CRC. Programs 1 and 2 use PMT PIDs
// 0x20 and 0x21.
pub const PAT: &[u8] = &[
    0, 0, 0xb0, 0x11, 0, 1, 0xc1, 0, 0, 0, 1, 0xe0, 0x20, 0, 2, 0xe0, 0x21, 0x1d, 0xd4, 0x9c, 0x26,
];
pub const PMT: &[u8] = &[
    0, 2, 0xb0, 0x17, 0, 1, 0xc1, 0, 0, 0xe0, 0x41, 0xf0, 0, 2, 0xe0, 0x41, 0xf0, 0, 3, 0xe0, 0x42,
    0xf0, 0, 0x34, 0xda, 0x3d, 0x87,
];

pub fn packet(pid: u8, counter: u8, payload: &[u8]) -> [u8; 188] {
    assert!(payload.len() <= 183 && counter < 16);
    let mut ts = [0xff; 188];
    ts[..6].copy_from_slice(&[
        0x47,
        0x40,
        pid,
        0x30 | counter,
        183 - payload.len() as u8,
        0,
    ]);
    ts[188 - payload.len()..].copy_from_slice(payload);
    ts
}

pub fn timestamp(prefix: u8, pts: u64) -> [u8; 5] {
    [
        prefix | ((pts >> 29) as u8 & 14) | 1,
        (pts >> 22) as u8,
        (pts >> 14) as u8 | 1,
        (pts >> 7) as u8,
        (pts << 1) as u8 | 1,
    ]
}

pub fn pes_at(pid: u8, counter: u8, pts: u64, marker: &[u8]) -> [u8; 188] {
    let id = if pid == 0x42 { 0xc0 } else { 0xe0 };
    let length = 8 + marker.len() as u8;
    let mut data = vec![0, 0, 1, id, 0, length, 0x80, 0x80, 5];
    data.extend(timestamp(0x20, pts));
    data.extend(marker);
    packet(pid, counter, &data)
}
