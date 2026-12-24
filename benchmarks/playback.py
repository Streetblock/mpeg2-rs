"""Benchmark complete SD playback on Linux, using only generated video.

From the checkout after building the release plugin:
GST_PLUGIN_PATH_1_0="$PWD/target/release" taskset -c 6 /usr/bin/python3 benchmarks/playback.py
"""
import argparse
import itertools
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile
import time

import gi

gi.require_version("Gst", "1.0")
from gi.repository import Gst

Gst.init(None)
FRAMES = 750
PERIOD = Gst.SECOND // 25
RAW = "video/x-raw,format=I420,width=720,height=576,framerate=25/1"
FRONT = "rsmpeg2tsdemux ! rsmpeg2videoparse ! "
LIBAV = "avdec_mpeg2video max-threads=1"
PATHS = {
    "reference": "tsdemux ! mpegvideoparse ! " + LIBAV,
    "hybrid": FRONT + LIBAV,
    "rust": FRONT + "rsmpeg2videodec",
}


def wait_eos(pipe):
    msg = pipe.get_bus().timed_pop_filtered(
        30 * Gst.SECOND, Gst.MessageType.ERROR | Gst.MessageType.EOS)
    if msg is None:
        raise TimeoutError("no EOS")
    if msg.type == Gst.MessageType.ERROR:
        raise RuntimeError(msg.parse_error())


def generate(work, pattern):
    # Some encoders stamp pictures in coded order. Use temporal_reference
    # within each GOP (H.262 §6.3.9), as in gstreamer/tests/reference.rs.
    subprocess.run([
        "gst-launch-1.0", "-q", "videotestsrc", f"num-buffers={FRAMES}",
        f"pattern={pattern}", "motion=sweep", "!", RAW, "!", "avenc_mpeg2video",
        "bitrate=5000000", "max-bframes=2", "gop-size=12", "!", "mpegvideoparse",
        "!", "multifilesink", "location=au-%04d.m2v",
    ], cwd=work, check=True, timeout=60)
    units = sorted(work.glob("au-*.m2v"))
    if len(units) != FRAMES:
        raise ValueError(f"generated {len(units)} pictures")
    path = work / f"{pattern}.ts"
    pipe = Gst.parse_launch(
        "appsrc name=input format=time ! video/mpeg,mpegversion=2,parsed=true,"
        "systemstream=false,width=720,height=576,framerate=25/1 ! mpegtsmux ! filesink name=out"
    )
    pipe.get_by_name("out").set_property("location", str(path))
    source = pipe.get_by_name("input")
    positions = []
    base = b_count = 0
    try:
        pipe.set_state(Gst.State.PLAYING)
        for index, file in enumerate(units):
            data = file.read_bytes()
            if b"\0\0\1\xb8" in data:
                base = index
            offset = data.index(b"\0\0\1\0") + 4
            header = int.from_bytes(data[offset:offset + 2], "big")
            b_count += ((header >> 3) & 7) == 3
            position = base + (header >> 6)
            positions.append(position)
            buf = Gst.Buffer.new_wrapped(data)
            buf.dts = index * PERIOD
            buf.pts = (position + 1) * PERIOD
            if source.emit("push-buffer", buf) != Gst.FlowReturn.OK:
                raise RuntimeError("muxer rejected picture")
        if not b_count or sorted(positions) != list(range(FRAMES)):
            raise ValueError("expected reordered B pictures and continuous display indices")
        source.emit("end-of-stream")
        wait_eos(pipe)
    finally:
        pipe.set_state(Gst.State.NULL)
    print(f"{pattern}: {path.stat().st_size} bytes, {FRAMES} frames, {b_count} B pictures")
    return path


def play(path, name, verify):
    # A tee with a single consumer keeps both demuxers in push mode.
    pipe = Gst.parse_launch(
        f"filesrc name=input blocksize=16384 ! tee pull-mode=never ! {PATHS[name]} ! "
        f"{RAW} ! fakesink name=out sync=false enable-last-sample=false"
    )
    pipe.get_by_name("input").set_property("location", str(path))
    sink = pipe.get_by_name("out")
    pts = []

    def observe(pad, info):
        pts.append(info.get_buffer().pts)
        return Gst.PadProbeReturn.OK

    if verify:
        sink.get_static_pad("sink").add_probe(Gst.PadProbeType.BUFFER, observe)
    try:
        start = time.perf_counter_ns()
        pipe.set_state(Gst.State.PLAYING)
        wait_eos(pipe)
        elapsed = time.perf_counter_ns() - start
        count = sink.get_property("stats").get_value("rendered")
        if count != FRAMES:
            raise ValueError(f"{name} rendered {count}/{FRAMES}")
        return pts, count * 1e9 / elapsed
    finally:
        pipe.set_state(Gst.State.NULL)


def measure(path, rounds):
    reference, _ = play(path, "reference", True)
    if len(reference) != FRAMES or any(t != reference[0] + i * PERIOD
                                       for i, t in enumerate(reference)):
        raise ValueError("reference differs from expected 25 Hz timeline")
    for name in ("hybrid", "rust"):
        if play(path, name, True)[0] != reference:
            raise ValueError(f"{name} PTS differ from reference")

    # A fresh worker isolates library loading and peak RSS. Only the time
    # from PLAYING to EOS counts. No probes or per-frame callbacks here.
    samples = {name: [] for name in PATHS}
    orders = itertools.cycle(itertools.permutations(PATHS))
    for _ in range(rounds):
        for name in next(orders):
            cmd = [sys.executable, __file__, "--worker", name, str(path)]
            out = subprocess.check_output(cmd, timeout=45, text=True)
            fps, rss = out.split()
            samples[name].append((float(fps), int(rss)))
    for name, rows in samples.items():
        rates, rss = zip(*rows)
        mid = median(rates)
        mad = median(abs(rate - mid) for rate in rates)
        print(f"  {name:10} {mid:.1f} fps, MAD {mad:.1f} fps, peak RSS {median(rss):.0f} KiB")
    for name in ("reference", "hybrid"):
        delta = [100 * (r[0] / other[0] - 1) for r, other in zip(samples["rust"], samples[name])]
        print(f"  paired throughput rust vs {name}: {median(delta):+.2f}%", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", default=12, type=int, help="runs per variant (multiple of six)")
    args = parser.parse_args()
    if args.rounds <= 0 or args.rounds % 6:
        parser.error("--rounds must be a positive multiple of six")
    decoder = Gst.ElementFactory.find("rsmpeg2videodec")
    if decoder is None:
        parser.error("build gst-plugin-mpeg2rs and point GST_PLUGIN_PATH_1_0 at its directory")
    print(Gst.version_string(), decoder.get_plugin().get_filename())
    for pattern in ("ball", "smpte"):
        with tempfile.TemporaryDirectory() as work:
            measure(generate(Path(work), pattern), args.rounds)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--worker":
        _, rate = play(sys.argv[3], sys.argv[2], False)
        peak = next(line for line in Path("/proc/self/status").read_text().splitlines()
                    if line.startswith("VmHWM:"))
        print(rate, peak.split()[1])
    else:
        main()
