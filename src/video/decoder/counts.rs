//! H.262 §§7.6 and 8.2. Prediction counts follow co-located macroblocks
//! independently of motion vectors. Bit lengths follow the coded syntax.
use super::{DecodeError, Picture};
use alloc::vec::Vec;

const LIMIT: u8 = 132;

/// H.262 §8.2, Table 8-6 bit lengths for the most recent MPEG-2 input.
/// For 4:2:0, two coded macroblocks per horizontal row may exceed 4608 bits.
/// See [`super::Decoder::macroblock_bits`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MacroblockBits {
    /// Explicitly coded macroblocks in I-, P- and B-pictures, excluding skips.
    pub coded: u16,
    /// Largest bit length from the address increment (including any escape)
    /// to the end of the macroblock, excluding slice headers and stuffing.
    pub maximum: u32,
    /// Macroblocks larger than 4608 bits, including the permitted exceptions.
    pub over_limit: u16,
    /// Macroblocks exceeding 4608 bits after the two exceptions in their row.
    pub violations: u16,
}

impl MacroblockBits {
    // At most a pair of fields per call, together at most 45 × 36 MBs.
    pub(super) fn merge(&mut self, picture: Self) {
        self.coded += picture.coded;
        self.maximum = self.maximum.max(picture.maximum);
        self.over_limit += picture.over_limit;
        self.violations += picture.violations;
    }
}

#[derive(Default)]
pub(super) struct BitLengths {
    pub(super) report: MacroblockBits,
    over_in_row: u8,
}

impl BitLengths {
    pub(super) fn record(&mut self, column: usize, bits: usize) {
        // Coverage ensures that each row starts with a coded column zero.
        // Additional slices in this row must retain the exception count.
        if column == 0 {
            self.over_in_row = 0;
        }
        self.report.coded += 1;
        self.report.maximum = self.report.maximum.max(bits as u32);
        if bits > 4608 {
            self.over_in_row += 1;
            self.report.over_limit += 1;
            self.report.violations += u16::from(self.over_in_row > 2);
        }
    }
}

#[test]
fn exact_limit_does_not_consume_a_row_exception() {
    let mut lengths = BitLengths::default();
    for (column, bits) in [4609, 4608, 4609].into_iter().enumerate() {
        lengths.record(column, bits);
    }
    assert_eq!(lengths.report.over_limit, 2);
    assert_eq!(lengths.report.violations, 0);
    lengths.record(3, 4609);
    assert_eq!(lengths.report.violations, 1);
}

/// Location within a coded P-picture, in macroblock units.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PredictionPosition {
    /// Zero-based horizontal position.
    pub column: u8,
    /// Zero-based row within the frame or individual field.
    pub row: u8,
    /// 1 for the top field, 2 for the bottom field, 3 for a frame.
    pub picture_structure: u8,
}

/// H.262 §7.6 prediction counts for the most recent decoder input.
///
/// Only MPEG-2 P-pictures contribute, including both P-fields when supplied
/// together. A count of 132 or more violates the bitstream constraint.
/// See [`super::Decoder::check_prediction_counts`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PredictionCounts {
    /// Number of P-picture macroblocks, including intra and skipped positions.
    pub macroblocks: u16,
    /// Largest observed lower bound, saturated at 132. Zero for an empty report.
    pub maximum: u8,
    /// Number of positions known to have reached or exceeded 132.
    pub violations: u16,
    /// First violation in coded order.
    pub first_violation: Option<PredictionPosition>,
    /// Positions with missing history where the limit cannot yet be assessed.
    pub indeterminate: u16,
}

// At random access, the preceding count is unknown but at least zero.
// Intra establishes an exact value. Even an unknown history can prove
// a violation after enough explicitly coded predictions.
#[derive(Clone, Copy, Default)]
struct Count {
    lower: u8,
    unknown: bool,
}

impl Count {
    fn maximum(self, other: Self) -> Self {
        Self {
            lower: self.lower.max(other.lower),
            unknown: self.unknown || other.unknown,
        }
    }
}

#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Skipped,
    Intra,
    Inter,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Slot {
    // History uses interleaved rows for a pair of fields. Modes are
    // temporary and always indexed in the current picture's raster order.
    prior: Count,
    mode: Mode,
}

impl Slot {
    pub(super) fn coded(&mut self, intra: bool) {
        self.mode = if intra { Mode::Intra } else { Mode::Inter };
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    pub(super) report: PredictionCounts,
    pub(super) bits: MacroblockBits,
    slots: Vec<Slot>,
    // None until we observe an anchor. Enabling diagnostics mid-stream
    // must not turn a previously decoded P-picture into a known zero.
    previous_was_field: Option<bool>,
}

impl Tracker {
    // Collect only explicitly coded modes during slice decoding. After
    // coverage validation, untouched entries are genuine skips. Never
    // advance the history from a partially decoded slice.
    pub(super) fn prepare(
        &mut self,
        size: usize,
        continuous: bool,
    ) -> Result<&mut [Slot], DecodeError> {
        self.slots
            .try_reserve_exact(size.saturating_sub(self.slots.len()))
            .map_err(|_| DecodeError::Allocation)?;
        self.slots.resize(size, Slot::default());
        if !continuous || self.previous_was_field.is_none() {
            self.slots.fill(Slot {
                prior: Count {
                    lower: 0,
                    unknown: true,
                },
                mode: Mode::Skipped,
            });
        }
        Ok(&mut self.slots)
    }

    pub(super) fn intra(&mut self) {
        // The only legal field pairs starting with I are I/I and I/P.
        // Both start a fresh history. Resize lazily on the next P-picture.
        self.slots.clear();
        self.previous_was_field = Some(false);
    }

    pub(super) fn finish(&mut self, pic: Picture, columns: usize, second: bool) {
        let field = pic.picture_structure != 3;
        // Adjacent rows hold either two frame rows or the two fields in
        // decoding order. Each field macroblock spans both frame rows.
        // On a change of structure both destinations inherit the maximum.
        if self.previous_was_field.is_some_and(|prior| prior != field) {
            for pair in self.slots.chunks_exact_mut(2 * columns) {
                let (a, b) = pair.split_at_mut(columns);
                for (a, b) in a.iter_mut().zip(b) {
                    let common = a.prior.maximum(b.prior);
                    a.prior = common;
                    b.prior = common;
                }
            }
        }
        self.previous_was_field = Some(field);
        let size = if field {
            self.slots.len() / 2
        } else {
            self.slots.len()
        };
        let report = &mut self.report;
        report.macroblocks += size as u16;
        for i in 0..size {
            let row = i / columns;
            let column = i % columns;
            let (src, dst) = if field {
                // The latest field precedes the current one in coded order,
                // regardless of field_select or top/bottom parity.
                let base = 2 * row * columns + column;
                (
                    base + usize::from(!second) * columns,
                    base + usize::from(second) * columns,
                )
            } else {
                (i, i)
            };
            let mut count = self.slots[src].prior;
            match core::mem::take(&mut self.slots[i].mode) {
                Mode::Intra => count = Count::default(),
                Mode::Skipped => {}
                Mode::Inter => count.lower = (count.lower + 1).min(LIMIT),
            }
            self.slots[dst].prior = count;
            report.maximum = report.maximum.max(count.lower);
            if count.lower == LIMIT {
                report.violations += 1;
                report.first_violation.get_or_insert(PredictionPosition {
                    column: column as u8,
                    row: row as u8,
                    picture_structure: pic.picture_structure,
                });
            } else if count.unknown {
                report.indeterminate += 1;
            }
        }
    }
}
