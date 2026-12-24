//! Borrowed MPEG-2 transport packets without `std`, heap allocation or I/O.
//!
//! Use [`ts::Packet`] when the boundary and size of each input frame are known.
//! Feed arbitrary chunks to [`ts::Synchronizer`] to locate packet boundaries
//! in a byte stream. The `pids` example counts packets on standard input.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod ts;
