//! MPEG-2 transport and video parsing without `std` or I/O.
//!
//! Use [`ts::Packet`] when the boundary and size of each input frame are known.
//! Feed arbitrary chunks to [`ts::Synchronizer`] to locate packet boundaries
//! in a byte stream. [`ts::pes::PesAssembler`] handles split PES headers.
//! All three work without heap allocation. Enable the `alloc` feature for
//! program selection and demultiplexing with `ts::demux::Demuxer`.
//! [`video::Parser`] frames an elementary video stream independently of
//! the transport and does not require an allocator.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(feature = "alloc")]
extern crate alloc;

pub mod ts;
pub mod video;
