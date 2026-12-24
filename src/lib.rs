//! MPEG-2 transport and MPEG-1/2 video parsing and decoding without `std` or I/O.
//!
//! Use [`ts::Packet`] when the boundary and size of each input frame are known.
//! Feed arbitrary chunks to [`ts::Synchronizer`] to locate packet boundaries
//! in a byte stream. [`ts::pes::PesAssembler`] handles split PES headers.
//! All three work without heap allocation. Enable the `alloc` feature for
//! program selection and demultiplexing with `ts::demux::Demuxer`.
//! [`video::Parser`] frames an elementary video stream independently of
//! the transport and does not require an allocator.
//! With `alloc`, `video::Decoder` reconstructs 4:2:0 I-, P- and B-pictures,
//! including paired fields, and MPEG-1 DC-only D pictures.
//! `video::DisplayDecoder` returns them in display order with caller tags.
//! Use `video::IntraDecoder` for I-pictures alone.

#![no_std]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(feature = "alloc")]
extern crate alloc;

pub mod ts;
pub mod video;
