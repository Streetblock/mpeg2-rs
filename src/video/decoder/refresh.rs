//! Random access at P-pictures (H.262 §6.1.1.6 and Annex D.13.3.2).
//! Track dependencies only while the previous anchor is incomplete.
use super::{
    DecodeError, Prediction,
    motion::{FieldBlock, Footprint, frame_footprint},
};

// One set bit per missing sample. Both 4:2:0 chroma planes use the same
// motion vectors, so they share a map. Include all macroblock padding:
// samples outside the visible aperture can feed later predictions.
pub(super) fn map_size(luma: usize) -> usize {
    (luma + luma / 4) / 8
}

pub(super) struct Maps<'a> {
    previous: &'a [u8],
    current: &'a mut [u8],
    chroma: usize,
}

impl<'a> Maps<'a> {
    pub(super) fn new(previous: &'a [u8], current: &'a mut [u8], luma: usize) -> Self {
        Self {
            previous,
            current,
            chroma: luma / 8,
        }
    }

    // Called after motion compensation has validated every source and
    // destination. Reuse its exact coordinates, including field parity,
    // half-pel neighbours and chroma truncation toward zero (§7.6.3.7).
    #[inline(never)]
    pub(super) fn predict(
        &mut self,
        block: &FieldBlock,
        use_first: bool,
        prediction: &Prediction,
    ) -> Result<(), DecodeError> {
        match prediction {
            Prediction::Frame { vectors, .. } => {
                let [x, y] = vectors[0];
                let y_area = frame_footprint::<16>(block.columns, block.column, block.row, [x, y])?;
                let c_area =
                    frame_footprint::<8>(block.columns, block.column, block.row, [x / 2, y / 2])?;
                self.propagate::<16>(y_area, 16, false);
                self.propagate::<8>(c_area, 8, false);
            }
            Prediction::Fields { parts, len } => {
                for part in &parts[..*len] {
                    let partner = use_first && part.source != block.structure - 1;
                    self.propagate::<16>(block.footprint::<16>(part)?, 8, partner);
                    self.propagate::<8>(block.footprint::<8>(part)?, 4, partner);
                }
            }
            Prediction::Intra => return Err(DecodeError::InvalidPicture),
        }
        Ok(())
    }

    fn propagate<const N: usize>(&mut self, area: Footprint, lines: usize, partner: bool) {
        let offset = if N == 16 { 0 } else { self.chroma };
        let pitch = area.pitch / 8;
        let shift = area.from % 8;
        // The aligned destination is written eight samples at a time.
        // The source may straddle a byte boundary. Never read beyond it
        // for an aligned integer prediction at the right edge.
        for line in 0..lines {
            for byte in 0..N / 8 {
                let base = offset + line * pitch + byte;
                let from = base + area.from / 8;
                let source = if partner {
                    &*self.current
                } else {
                    self.previous
                };
                let read = |i| {
                    let mut bits = u16::from(source[i]);
                    if shift + area.hx != 0 {
                        bits |= u16::from(source[i + 1]) << 8;
                    }
                    bits
                };
                let bits = read(from) | read(from + area.hy * pitch);
                // Every contributing sample must be known, including both
                // predictors for dual prime. Residuals cannot repair a gap.
                self.current[base + area.to / 8] |= ((bits | (bits >> area.hx)) >> shift) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::decoder::vectors::Part;

    #[test]
    fn packed_masks_match_individual_sample_dependencies() {
        // A 64 × 64 frame with sparse unknown samples in both maps.
        const Y: usize = 64 * 64;
        let previous: [u8; 640] = core::array::from_fn(|i| 1 << ((i * 3 + i / 7) % 8));
        let block = FieldBlock {
            columns: 4,
            column: 1,
            row: 1,
            structure: 3,
        };
        for dx in -16..=16 {
            for dy in [-7, -3, -1, 0, 1, 2, 5] {
                let mut actual = [0; 640];
                let mut expected = [0u8; 640];
                let prediction = Prediction::Frame {
                    vectors: [[dx, dy], [0, 0]],
                    directions: [true, false],
                };
                Maps::new(&previous, &mut actual, Y)
                    .predict(&block, false, &prediction)
                    .unwrap();
                for (offset, n, scale) in [(0, 16, 1), (Y, 8, 2)] {
                    let stride = 4 * n;
                    for y in n..2 * n {
                        for x in n..2 * n {
                            let dst = offset + y * stride + x;
                            let sx = 2 * x as i32 + dx / scale;
                            let sy = 2 * y as i32 + dy / scale;
                            for row in sy / 2..=(sy + 1) / 2 {
                                for col in sx / 2..=(sx + 1) / 2 {
                                    let src = offset + row as usize * stride + col as usize;
                                    let missing = (previous[src / 8] >> (src % 8)) & 1;
                                    expected[dst / 8] |= missing << (dst % 8);
                                }
                            }
                        }
                    }
                }
                assert_eq!(actual, expected, "vector {dx},{dy}");
            }
        }
    }

    #[test]
    fn dual_prime_averaging_requires_both_sources_even_for_chroma_only_gaps() {
        let block = FieldBlock {
            columns: 1,
            column: 0,
            row: 0,
            structure: 3,
        };
        let prediction = Prediction::Fields {
            parts: core::array::from_fn(|i| Part {
                source: ((i % 2) ^ (i / 2)) as u8,
                index: (i % 2) as u8,
                average: i >= 2,
                ..Part::default()
            }),
            len: 4,
        };
        for row in [0, 1] {
            let mut previous = [0; 40];
            previous[32 + row] = 0x80;
            let mut current = [0; 40];
            Maps::new(&previous, &mut current, 256)
                .predict(&block, false, &prediction)
                .unwrap();
            let mut expected = [0; 40];
            expected[32..34].fill(0x80);
            assert_eq!(current, expected);
        }
    }
}
