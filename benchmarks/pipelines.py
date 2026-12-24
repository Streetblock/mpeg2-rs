"""Warm GStreamer pipeline comparison. Run with the local plugin on GST_PLUGIN_PATH_1_0."""
import os
import statistics
import sys
import time

import gi

gi.require_version("Gst", "1.0")
from gi.repository import Gst

Gst.init(None)
NAMES = ("tsdemux", "rsmpeg2tsdemux")
ROUNDS = 15


def pipeline(path, name, block, push, verify):
    # A one-branch tee prevents pull scheduling without adding a queue or
    # another streaming thread. 'filesrc blocksize' alone cannot force this.
    bridge = "tee pull-mode=never ! " if push else ""
    pipe = Gst.parse_launch(
        f"filesrc name=source blocksize={block} ! {bridge}{name} name=demux ! "
        "fakesink name=out sync=false enable-last-sample=false"
    )
    source = pipe.get_by_name("source")
    source.set_property("location", path)
    sink = pipe.get_by_name("out")
    bus = pipe.get_bus()
    data = bytearray()
    stamps = []
    sizes = []

    def observe_input(pad, info):
        sizes.append((pad.mode, info.get_buffer().get_size()))
        return Gst.PadProbeReturn.OK

    def observe_output(pad, info):
        buf = info.get_buffer()
        stamps.append((buf.pts, buf.dts, buf.get_size()))
        data.extend(buf.extract_dup(0, buf.get_size()))
        return Gst.PadProbeReturn.OK

    if verify:
        source.get_static_pad("src").add_probe(Gst.PadProbeType.BUFFER, observe_input)
        sink.get_static_pad("sink").add_probe(Gst.PadProbeType.BUFFER, observe_output)

    try:
        # Plugin loading, construction, teardown and Python probes are outside
        # the timed region. The timed streaming path has no Python callbacks.
        start = time.perf_counter_ns()
        pipe.set_state(Gst.State.PLAYING)
        msg = bus.timed_pop_filtered(30 * Gst.SECOND, Gst.MessageType.ERROR | Gst.MessageType.EOS)
        elapsed = (time.perf_counter_ns() - start) / 1e9
        if msg is None:
            raise TimeoutError(name)
        if msg.type == Gst.MessageType.ERROR:
            raise RuntimeError(msg.parse_error())
        count = sink.get_property("stats").get_value("rendered")
        if verify:
            print(name, "requested", block, "mode", sizes[0][0].value_nick,
                  "input buffers", len(sizes), "median bytes", statistics.median(n for _, n in sizes),
                  "output", count, "buffers", len(data), "bytes")
            assert count == len(stamps) and data
            if push:
                assert all(mode == Gst.PadMode.PUSH for mode, _ in sizes)
                assert all(n == block for _, n in sizes[:-1])
        return elapsed, count, data, stamps
    finally:
        pipe.set_state(Gst.State.NULL)


def main(path):
    print(Gst.version_string())
    for name in NAMES:
        print(name, Gst.ElementFactory.find(name).get_plugin().get_filename())
    mib = os.stat(path).st_size / 1048576
    for block, push in [(16384, False), (1316, True), (16384, True), (65536, True)]:
        print("forced push" if push else "automatic scheduling")
        _, expected, data, stamps = pipeline(path, NAMES[0], block, push, True)
        _, count, check, times = pipeline(path, NAMES[1], block, push, True)
        assert count == expected and check == data, "payload mismatch"
        assert times == stamps, "buffer boundaries, PTS or DTS differ"
        del data, check
        samples = {name: [] for name in NAMES}
        for i in range(ROUNDS):
            for name in (NAMES if i % 2 == 0 else NAMES[::-1]):
                elapsed, count, _, _ = pipeline(path, name, block, push, False)
                assert count == expected
                samples[name].append(mib / elapsed)
        for name, rates in samples.items():
            q1, median, q3 = statistics.quantiles(rates, n=4)
            print(f"{block:6}  {name:16} {median:6.0f} MiB/s (quartiles {q1:.0f}..{q3:.0f})")
        paired = [100 * (r / c - 1) for c, r in zip(*samples.values())]
        print(f"median paired throughput difference {statistics.median(paired):+.1f}%")


if __name__ == "__main__":
    main(sys.argv[1])
