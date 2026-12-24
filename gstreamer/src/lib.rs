//! GStreamer adapter for the mpeg2 transport demultiplexer.
#![forbid(unsafe_code)]

mod element;
mod output;
mod timeline;

use gst::{glib, prelude::*};

glib::wrapper! {
    /// Push-mode transport demultiplexer with one source pad per supported PID.
    pub struct TsDemux(ObjectSubclass<element::TsDemux>) @extends gst::Element, gst::Object;
}

fn plugin_init(plugin: &gst::Plugin) -> Result<(), glib::BoolError> {
    // Keep auto-plugging opt-in until the adapter has broader stream coverage.
    gst::Element::register(
        Some(plugin),
        "rsmpeg2tsdemux",
        gst::Rank::NONE,
        TsDemux::static_type(),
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
