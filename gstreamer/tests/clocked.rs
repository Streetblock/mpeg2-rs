//! Real-clock presentation check. The fakesink handoff runs after
//! GstBaseSink has waited for the buffer's presentation time.
use gst::{Buffer, ClockTime, MessageType, prelude::*};
use gst_video::{VideoBufferFlags as Flags, prelude::VideoBufferExt};
use std::sync::mpsc;

// H.262 §§6.3.10 and 7.12. Two 16 × 16 slices per frame at 25 Hz. The first
// picture displays top, bottom, top. Each successor starts bottom first.
// P adds 3 to the top-left 8 × 8 block, B averages both anchors.
fn pictures() -> [Vec<u8>; 4] {
    let mut i = vec![
        0, 0, 1, 0xb3, 1, 0, 32, 0x13, 9, 0xc4, 0x23, 0x80, 0, 0, 1, 0xb5, 0x14, 0x82, 0, 1, 0, 0,
        0, 0, 1, 0, 0, 0x0f, 0xff, 0xf8, 0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0xc3, 0x80,
    ];
    let mut p = vec![
        0, 0, 1, 0, 0, 0x97, 0xff, 0xfb, 0x80, 0, 0, 1, 0xb5, 0x81, 0x1f, 0xf3, 0x41, 0x80,
    ];
    let mut b = vec![
        0, 0, 1, 0, 0, 0x5f, 0xff, 0xfb, 0xb8, 0, 0, 1, 0xb5, 0x81, 0x11, 0x13, 0x41, 0x80,
    ];
    for row in [1, 2] {
        i.extend([0, 0, 1, row, 0x13, 0x34, 0xa5, 0x2a, 0xa2]);
        p.extend([0, 0, 1, row, 0x42, 0xd5, 0]);
        b.extend([0, 0, 1, row, 0x13, 0x78]);
    }
    let mut last = p.clone();
    last[5] = 0xd7; // temporal_reference 3, drained at EOS
    [i, p, b, last]
}

#[test]
#[ignore = "wall clock, requires appsrc and fakesink on an idle host"]
fn synchronized_handoffs_follow_display_order_and_repeat_duration() {
    gst::init().unwrap();
    gstmpeg2rs::plugin_register_static().unwrap();
    let pipeline = gst::parse::launch(
        "appsrc name=input format=time block=false !
         video/mpeg,mpegversion=2,parsed=true,systemstream=false,width=16,height=32,framerate=25/1 !
         rsmpeg2videodec ! fakesink name=out sync=true signal-handoffs=true",
    )
    .unwrap()
    .downcast::<gst::Pipeline>()
    .unwrap();
    pipeline.use_clock(Some(&gst::SystemClock::obtain()));
    let source = pipeline.by_name("input").unwrap();
    let sink = pipeline.by_name("out").unwrap();
    let (tx, rx) = mpsc::channel();
    sink.connect("handoff", false, move |values| {
        let time = values[0]
            .get::<gst::Element>()
            .ok()?
            .current_running_time()?;
        let buffer = values[1].get::<Buffer>().ok()?;
        let luma = *buffer.map_readable().ok()?.first()?;
        tx.send((
            time,
            buffer.pts(),
            buffer.duration(),
            buffer.video_flags(),
            luma,
        ))
        .ok()?;
        None
    });

    // Non-live preroll keeps setup time out of the measurement. Queue
    // the whole sequence without sleeps, with just the first PTS set.
    let bus = pipeline.bus().unwrap();
    pipeline.set_state(gst::State::Playing).unwrap();
    for (index, bytes) in pictures().into_iter().enumerate() {
        let mut input = Buffer::from_mut_slice(bytes);
        if index == 0 {
            input
                .get_mut()
                .unwrap()
                .set_pts(ClockTime::from_mseconds(120));
        }
        source
            .emit_by_name::<gst::FlowReturn>("push-buffer", &[&input])
            .into_result()
            .unwrap();
    }
    source
        .emit_by_name::<gst::FlowReturn>("end-of-stream", &[])
        .into_result()
        .unwrap();
    let message = bus.timed_pop_filtered(
        ClockTime::from_seconds(5),
        &[MessageType::Eos, MessageType::Error],
    );
    pipeline.set_state(gst::State::Null).unwrap();
    let message = message.expect("timed out waiting for synchronized output");
    if let gst::MessageView::Error(err) = message.view() {
        panic!("pipeline failed: {} {:?}", err.error(), err.debug());
    }
    let samples: Vec<_> = rx.try_iter().collect();
    let expected = [
        (120, 60, 129),
        (180, 40, 131),
        (220, 40, 132),
        (260, 40, 135),
    ];
    assert_eq!(samples.len(), expected.len());
    for ((time, pts, duration, flags, luma), (ms, span, value)) in samples.into_iter().zip(expected)
    {
        let target = ClockTime::from_mseconds(ms);
        let delta = i128::from(time.nseconds()) - i128::from(target.nseconds());
        println!("target={target} handoff={time} delta_ns={delta} luma={luma}");
        assert_eq!(
            (pts, duration, luma),
            (Some(target), Some(ClockTime::from_mseconds(span)), value)
        );
        assert!(!flags.intersects(Flags::INTERLACED | Flags::ONEFIELD));
        assert_eq!(flags.contains(Flags::RFF), ms == 120);
        assert_eq!(flags.contains(Flags::TFF), ms == 120);
        // Local scheduling margin on the host. PTS and duration are exact.
        assert!(
            (-1_000_000..=35_000_000).contains(&delta),
            "handoff error {delta} ns"
        );
    }
}
