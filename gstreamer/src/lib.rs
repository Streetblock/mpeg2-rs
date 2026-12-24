//! GStreamer adapters for MPEG-TS demultiplexing, video parsing and I-picture decoding.
#![forbid(unsafe_code)]

mod decoder;
mod element;
mod output;
mod timeline;
mod video;

use gst::{glib, prelude::*};

glib::wrapper! {
    /// Push-mode transport demultiplexer with one source pad per supported PID.
    pub struct TsDemux(ObjectSubclass<element::TsDemux>) @extends gst::Element, gst::Object;
}

glib::wrapper! {
    /// MPEG-2 video elementary stream parser with one coded picture per buffer.
    pub struct VideoParse(ObjectSubclass<video::VideoParse>)
        @extends gst_base::BaseParse, gst::Element, gst::Object;
}

glib::wrapper! {
    /// MPEG-2 intra-picture decoder producing planar I420 video.
    pub struct VideoDec(ObjectSubclass<decoder::VideoDec>)
        @extends gst_video::VideoDecoder, gst::Element, gst::Object;
}

fn plugin_init(plugin: &gst::Plugin) -> Result<(), glib::BoolError> {
    // Keep auto-plugging opt-in until the adapter has broader stream coverage.
    gst::Element::register(
        Some(plugin),
        "rsmpeg2tsdemux",
        gst::Rank::NONE,
        TsDemux::static_type(),
    )?;
    gst::Element::register(
        Some(plugin),
        "rsmpeg2videoparse",
        gst::Rank::NONE,
        VideoParse::static_type(),
    )?;
    gst::Element::register(
        Some(plugin),
        "rsmpeg2videodec",
        gst::Rank::NONE,
        VideoDec::static_type(),
    )
}

// GStreamer's license vocabulary calls the MIT option MIT/X11.
gst::plugin_define!(
    mpeg2rs,
    env!("CARGO_PKG_DESCRIPTION"),
    plugin_init,
    env!("CARGO_PKG_VERSION"),
    "MIT/X11",
    "mpeg2-rs",
    env!("CARGO_PKG_NAME"),
    "mpeg2-rs"
);
