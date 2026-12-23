//! Borrowed MPEG-2 transport packets without `std`, heap allocation or I/O.
//!
//! Use [`ts::Packet`] when the boundary and size of each input frame are known.
//! The `pids` example shows how to process an unaligned byte stream.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod ts;
