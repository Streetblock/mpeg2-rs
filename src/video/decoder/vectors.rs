//! H.262 §§6.2.5.2, 7.6.3 and 7.6.6. Slice-local motion predictors.
use super::{Bits, DecodeError, Picture, vlc};

/// A field operation covers half a macroblock. For a frame the index selects
/// the destination parity, for a field picture it selects the upper/lower half.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Part {
    pub(super) direction: u8,
    pub(super) source: u8,
    pub(super) index: u8,
    pub(super) vector: [i32; 2],
    pub(super) average: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prediction {
    Intra,
    Frame {
        vectors: [[i32; 2]; 2],
        directions: [bool; 2],
    },
    Fields {
        parts: [Part; 4],
        len: usize,
    },
}

impl Prediction {
    pub(super) fn half_pel(mut self, full_pel: [bool; 2]) -> Self {
        if let Self::Frame { vectors, .. } = &mut self {
            for (vector, double) in vectors.iter_mut().zip(full_pel) {
                if double {
                    *vector = vector.map(|component| component * 2);
                }
            }
        }
        self
    }
}

// PMV[vector slot][prediction direction][component]. In a frame picture
// the predictors always use frame units, including after field prediction.
#[derive(Default)]
pub(super) struct Predictors {
    pmv: [[[i32; 2]; 2]; 2],
}

impl Predictors {
    #[inline(always)]
    pub(super) fn read(
        &mut self,
        bits: &mut Bits<'_>,
        pic: Picture,
        modes: vlc::Modes,
        motion_type: u8,
    ) -> Result<Prediction, DecodeError> {
        let frame = pic.picture_structure == 3;
        if modes.intra {
            if pic.concealment_motion_vectors {
                // Tables 6-17/18. The selector has no effect on reconstructed
                // pixels, but the vector still updates both forward slots.
                if !frame {
                    bits.skip(1)?;
                }
                self.single(bits, pic, 0)?;
                if bits.read(1)? != 1 {
                    return Err(DecodeError::InvalidPicture);
                }
            } else {
                *self = Self::default();
            }
            return Ok(Prediction::Intra);
        }
        let directions = [modes.forward, modes.backward];
        if !modes.forward && !modes.backward {
            // §7.6.3.5. Implicit zero motion occurs only in a P-picture.
            if frame {
                *self = Self::default();
                return Ok(Prediction::Frame {
                    vectors: self.pmv[0],
                    directions: [true, false],
                });
            }
            return self.skipped(pic, Prediction::Intra);
        }
        if frame && motion_type == 2 {
            for (direction, active) in directions.into_iter().enumerate() {
                if active {
                    self.single(bits, pic, direction)?;
                }
            }
            return Ok(Prediction::Frame {
                vectors: self.pmv[0],
                directions,
            });
        }
        self.read_fields(bits, pic, directions, motion_type)
    }

    // Keep the field and dual-prime loops out of the frame macroblock path.
    #[inline(never)]
    fn read_fields(
        &mut self,
        bits: &mut Bits<'_>,
        pic: Picture,
        directions: [bool; 2],
        motion_type: u8,
    ) -> Result<Prediction, DecodeError> {
        if motion_type == 3 {
            return self.dual_prime(bits, pic);
        }
        let frame = pic.picture_structure == 3;
        // Two separate vectors in a frame with field prediction or in a
        // 16×8 field macroblock. A whole-field vector covers both halves.
        let whole = !frame && motion_type == 1;
        let mut parts = [Part::default(); 4];
        let mut len = 0;
        for (direction, active) in directions.into_iter().enumerate() {
            if !active {
                continue;
            }
            for index in 0..2 {
                let (source, vector) = if whole && index == 1 {
                    (parts[len - 1].source, self.pmv[0][direction])
                } else {
                    let source = bits.read(1)? as u8;
                    let mut predictor = self.pmv[index][direction];
                    if frame {
                        predictor[1] >>= 1; // DIV rounds negative odd numbers down.
                    }
                    let f_code = pic.f_code[direction];
                    (source, vlc::motion_vector(bits, f_code, predictor)?)
                };
                self.pmv[index][direction] = stored_vector(pic, direction, vector)?;
                parts[len] = Part {
                    direction: direction as u8,
                    source,
                    index: index as u8,
                    vector,
                    average: direction == 1 && directions[0],
                };
                len += 1;
            }
        }
        Ok(Prediction::Fields { parts, len })
    }

    // One vector in picture units updates both slots (Tables 7-9 and 7-10).
    #[inline]
    fn single(
        &mut self,
        bits: &mut Bits<'_>,
        pic: Picture,
        direction: usize,
    ) -> Result<(), DecodeError> {
        let vector = vlc::motion_vector(bits, pic.f_code[direction], self.pmv[0][direction])?;
        self.pmv[0][direction] = vector;
        self.pmv[1][direction] = vector;
        Ok(())
    }

    fn dual_prime(&mut self, bits: &mut Bits<'_>, pic: Picture) -> Result<Prediction, DecodeError> {
        // Each differential VLC follows its own component (§6.2.5.2.1).
        let frame = pic.picture_structure == 3;
        let [px, py] = self.pmv[0][0];
        let [fx, fy] = pic.f_code[0];
        let x = vlc::motion_component(bits, fx, px)?;
        let dx = differential(bits)?;
        let y = vlc::motion_component(bits, fy, if frame { py >> 1 } else { py })?;
        let dy = differential(bits)?;
        let vector = [x, y];
        self.pmv[0][0] = stored_vector(pic, 0, vector)?;
        self.pmv[1][0] = self.pmv[0][0];

        // Tables 7-11/12. Both same-parity predictions come first. The
        // opposite field is one or three field periods back, displaced by
        // one frame line. Half-integers round away from zero (§4.1).
        let parts = core::array::from_fn(|i| {
            let index = (i % 2) as u8;
            let parity = if frame {
                index
            } else {
                pic.picture_structure - 1
            };
            let average = i >= 2;
            let source = parity ^ u8::from(average);
            let vector = if average {
                let distance = if frame && (parity == 0) != pic.top_field_first {
                    3
                } else {
                    1
                };
                let scale = |v: i32| (v * distance + v.signum()) / 2;
                let shift = if parity == 0 { -1 } else { 1 };
                [scale(x) + dx, scale(y) + dy + shift]
            } else {
                vector
            };
            Part {
                direction: 0,
                source,
                index,
                vector,
                average,
            }
        });
        Ok(Prediction::Fields { parts, len: 4 })
    }

    pub(super) fn skipped(
        &mut self,
        pic: Picture,
        previous: Prediction,
    ) -> Result<Prediction, DecodeError> {
        let directions = match pic.coding_type {
            2 => {
                *self = Self::default();
                [true, false]
            }
            3 => match previous {
                Prediction::Intra => return Err(DecodeError::Coverage),
                Prediction::Frame { directions, .. } => directions,
                Prediction::Fields { parts, len } => {
                    [parts[0].direction == 0, parts[len - 1].direction == 1]
                }
            },
            _ => return Err(DecodeError::Coverage),
        };
        // B skips inherit the *directions* only. They always use slot 0,
        // with frame prediction or the same parity in a field picture.
        if pic.picture_structure == 3 {
            return Ok(Prediction::Frame {
                vectors: self.pmv[0],
                directions,
            });
        }
        let mut parts = [Part::default(); 4];
        let mut len = 0;
        for (direction, active) in directions.into_iter().enumerate() {
            if active {
                for index in 0..2 {
                    parts[len] = Part {
                        direction: direction as u8,
                        source: pic.picture_structure - 1,
                        index,
                        vector: self.pmv[0][direction],
                        average: direction == 1 && directions[0],
                    };
                    len += 1;
                }
            }
        }
        Ok(Prediction::Fields { parts, len })
    }
}

// §7.6.3.2 and Table 7-8. Doubling a field vector's vertical component for
// storage must not exceed the range specified for a frame predictor.
fn stored_vector(
    pic: Picture,
    direction: usize,
    mut vector: [i32; 2],
) -> Result<[i32; 2], DecodeError> {
    if pic.picture_structure == 3 {
        let limit = 8 << (pic.f_code[direction][1] - 1);
        if !(-limit..limit).contains(&vector[1]) {
            return Err(DecodeError::InvalidVlc);
        }
        vector[1] *= 2;
    }
    Ok(vector)
}

// Table B.11.
fn differential(bits: &mut Bits<'_>) -> Result<i32, DecodeError> {
    if bits.read(1)? == 0 {
        Ok(0)
    } else if bits.read(1)? == 0 {
        Ok(1)
    } else {
        Ok(-1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORWARD: vlc::Modes = vlc::Modes {
        intra: false,
        quant: false,
        forward: true,
        backward: false,
        pattern: false,
    };
    const BOTH: vlc::Modes = vlc::Modes {
        backward: true,
        ..FORWARD
    };
    const INTRA: vlc::Modes = vlc::Modes {
        forward: false,
        intra: true,
        ..FORWARD
    };

    fn picture(structure: u8, coding_type: u8) -> Picture {
        Picture {
            picture_structure: structure,
            coding_type,
            progressive_frame: false,
            frame_pred_frame_dct: false,
            f_code: [[1; 2]; 2],
            ..crate::video::picture(&[0, 0x0f, 0xff, 0xf8]).unwrap()
        }
    }

    // Right-align short codes to ensure the parser consumes exactly the VLCs.
    fn read(
        predictors: &mut Predictors,
        pic: Picture,
        modes: vlc::Modes,
        motion_type: u8,
        codes: &str,
    ) -> Result<Prediction, DecodeError> {
        let mut word = 0u32;
        let mut pos = 32;
        for bit in codes.bytes().filter(|&b| b != b' ') {
            word = (word << 1) | u32::from(bit - b'0');
            pos -= 1;
        }
        let bytes = word.to_be_bytes();
        let mut bits = Bits { data: &bytes, pos };
        let prediction = predictors.read(&mut bits, pic, modes, motion_type)?;
        assert_eq!(bits.remaining(), 0);
        Ok(prediction)
    }

    fn fields(prediction: Prediction, count: usize) -> [Part; 4] {
        let Prediction::Fields { parts, len } = prediction else {
            panic!()
        };
        assert_eq!(len, count);
        parts
    }

    #[test]
    fn frame_predictors_scale_each_field_and_round_negative_odds_down() {
        let pic = picture(3, 3);
        let mut predictors = Predictors::default();
        read(&mut predictors, pic, FORWARD, 2, "010 011").unwrap(); // (+1, −1)
        let coded = read(
            &mut predictors,
            pic,
            BOTH,
            1,
            "0 1 1  1 011 010  1 0010 1  0 1 010",
        )
        .unwrap();
        let parts = fields(coded, 4);
        assert_eq!(parts.map(|p| p.vector), [[1, -1], [0, 0], [2, 0], [0, 1]]);
        assert_eq!(parts.map(|p| p.source), [0, 1, 1, 0]);
        assert_eq!(parts.map(|p| p.average), [false, false, true, true]);
        assert_eq!(predictors.pmv, [[[1, -2], [2, 0]], [[0, 0], [0, 2]]]);
        assert_eq!(
            predictors.skipped(pic, coded),
            Ok(Prediction::Frame {
                vectors: [[1, -2], [2, 0]],
                directions: [true; 2]
            })
        );
        read(&mut predictors, pic, FORWARD, 2, "1 1").unwrap();
        assert_eq!(predictors.pmv, [[[1, -2], [2, 0]], [[1, -2], [0, 2]]]);
    }

    #[test]
    fn field_skip_uses_first_slot_and_same_parity_after_16x8() {
        let pic = picture(2, 3);
        let mut predictors = Predictors::default();
        let backward = vlc::Modes {
            forward: false,
            ..BOTH
        };
        let coded = read(&mut predictors, pic, backward, 2, "0 011 010  1 1 011").unwrap();
        let parts = fields(coded, 2);
        assert_eq!(parts[0].vector, [-1, 1]);
        assert_eq!(parts[1].vector, [0, -1]);
        let skipped = fields(predictors.skipped(pic, coded).unwrap(), 2);
        for (index, p) in skipped[..2].iter().enumerate() {
            assert_eq!(
                *p,
                Part {
                    direction: 1,
                    source: 1,
                    index: index as u8,
                    vector: [-1, 1],
                    average: false
                }
            );
        }
        assert_eq!(predictors.pmv[1][1], [0, -1]);
        let coded = read(&mut predictors, pic, backward, 1, "0 1 1").unwrap();
        let parts = fields(coded, 2);
        assert_eq!(parts[1].vector, [-1, 1]);
        assert_eq!(parts[1].source, 0);
        assert_eq!(predictors.pmv[1], predictors.pmv[0]);
    }

    #[test]
    fn field_concealment_updates_forward_slots_and_checks_the_marker() {
        let mut pic = picture(1, 2);
        pic.concealment_motion_vectors = true;
        let mut predictors = Predictors::default();
        assert_eq!(
            read(&mut predictors, pic, INTRA, 0, "1 010 011 1"),
            Ok(Prediction::Intra)
        );
        assert_eq!(predictors.pmv, [[[1, -1], [0, 0]]; 2]);
        assert_eq!(
            read(&mut predictors, pic, INTRA, 0, "0 1 1 0"),
            Err(DecodeError::InvalidPicture)
        );
        assert_eq!(
            read(&mut predictors, pic, INTRA, 0, "0 1 1"),
            Err(DecodeError::Truncated)
        );
        let parts = fields(predictors.skipped(pic, Prediction::Intra).unwrap(), 2);
        assert_eq!(predictors.pmv, [[[0; 2]; 2]; 2]);
        assert_eq!(parts[0], Part::default());
        assert_eq!(
            parts[1],
            Part {
                index: 1,
                ..Part::default()
            }
        );
    }

    #[test]
    fn dual_prime_distances_shifts_and_signed_rounding_for_both_orders() {
        for (structure, top_first, source, opposite) in [
            (3, true, [0, 1], [[1, -2], [4, -3]]),
            (3, false, [0, 1], [[4, -5], [1, 0]]),
            (1, false, [0, 0], [[1, -2]; 2]),
            (2, false, [1, 1], [[1, 0]; 2]),
        ] {
            let mut pic = picture(structure, 2);
            pic.top_field_first = top_first;
            let mut predictors = Predictors::default();
            // (+3, −3) with differential (−1, +1), interleaved by component.
            let parts = fields(
                read(&mut predictors, pic, FORWARD, 3, "00010 11 00011 10").unwrap(),
                4,
            );
            let y = if structure == 3 { -6 } else { -3 };
            assert_eq!(predictors.pmv, [[[3, y], [0, 0]]; 2]);
            for i in 0..2 {
                assert_eq!(
                    parts[i],
                    Part {
                        source: source[i],
                        index: i as u8,
                        vector: [3, -3],
                        ..Part::default()
                    }
                );
                assert_eq!(
                    parts[i + 2],
                    Part {
                        source: 1 - source[i],
                        index: i as u8,
                        vector: opposite[i],
                        average: true,
                        direction: 0
                    }
                );
            }
        }
    }

    #[test]
    fn dual_prime_residuals_and_differentials_must_be_complete() {
        let mut pic = picture(1, 2);
        pic.f_code[0] = [2, 2];
        let codes = "00101100011011"; // 0010 1 10, 0011 0 11
        for n in 0..codes.len() {
            assert_eq!(
                read(&mut Predictors::default(), pic, FORWARD, 3, &codes[..n]),
                Err(DecodeError::Truncated)
            );
        }
        let parts = fields(
            read(&mut Predictors::default(), pic, FORWARD, 3, codes).unwrap(),
            4,
        );
        assert_eq!(parts[0].vector, [4, -3]);
        assert_eq!(parts[2].vector, [3, -4]);
    }

    #[test]
    fn field_prediction_inside_a_frame_has_half_the_vertical_range() {
        for code in 1..=9 {
            let mut pic = picture(3, 2);
            pic.f_code[0][1] = code;
            let limit = 8 << (code - 1);
            for y in [-limit, limit - 1] {
                assert_eq!(stored_vector(pic, 0, [0, y]), Ok([0, y * 2]));
            }
            for y in [-limit - 1, limit] {
                assert_eq!(stored_vector(pic, 0, [0, y]), Err(DecodeError::InvalidVlc));
            }
        }
    }
}
