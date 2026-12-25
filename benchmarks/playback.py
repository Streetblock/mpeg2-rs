"""Benchmark complete SD playback on Linux with generated or local raw video.

From the checkout after building the release plugin:
GST_PLUGIN_PATH_1_0="$PWD/target/release" taskset -c 6 /usr/bin/python3 benchmarks/playback.py
"""
import argparse
import itertools
import os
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
I420_BYTES = 720 * 576 * 3 // 2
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


def generate(work, pattern, raw=None):
    if raw is None:
        source = ["videotestsrc", f"num-buffers={FRAMES}", f"pattern={pattern}", "motion=sweep"]
    else:
        # Keep the same encoder, timestamps and measured pipeline for both sources.
        source = ["filesrc", f"location={raw.resolve()}", f"blocksize={I420_BYTES}",
                  f"num-buffers={FRAMES}", "!", "rawvideoparse", "format=i420",
                  "width=720", "height=576", "framerate=25/1"]
    # Some encoders stamp pictures in coded order. Use temporal_reference
    # within each GOP (H.262 §6.3.9), as in gstreamer/tests/reference.rs.
    subprocess.run([
        "gst-launch-1.0", "-q", *source, "!", RAW, "!", "avenc_mpeg2video",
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
        cpu_start = time.process_time_ns()
        start = time.perf_counter_ns()
        pipe.set_state(Gst.State.PLAYING)
        wait_eos(pipe)
        elapsed = time.perf_counter_ns() - start
        cpu = time.process_time_ns() - cpu_start
        count = sink.get_property("stats").get_value("rendered")
        if count != FRAMES:
            raise ValueError(f"{name} rendered {count}/{FRAMES}")
        return pts, count * 1e9 / elapsed, cpu / count / 1000
    finally:
        pipe.set_state(Gst.State.NULL)


def sample(path, name, env=None):
    # A fresh worker isolates library loading and peak RSS. Only the time
    # from PLAYING to EOS counts. No probes or per-frame callbacks here.
    cmd = [sys.executable, __file__, "--worker", name, str(path)]
    out = subprocess.check_output(cmd, env=env, timeout=45, text=True)
    fps, rss, cpu = out.split()
    return float(fps), int(rss), float(cpu)


def paired_change(before, after):
    delta = [100 * (b / a - 1) for a, b in zip(before, after)]
    change = median(delta)
    mad = median(abs(d - change) for d in delta)
    return f"{change:+.2f}%, MAD {mad:.2f} pp"


def measure(path, rounds):
    reference = play(path, "reference", True)[0]
    if len(reference) != FRAMES or any(t != reference[0] + i * PERIOD
                                       for i, t in enumerate(reference)):
        raise ValueError("reference differs from expected 25 Hz timeline")
    for name in ("hybrid", "rust"):
        if play(path, name, True)[0] != reference:
            raise ValueError(f"{name} PTS differ from reference")

    samples = {name: [] for name in PATHS}
    orders = itertools.cycle(itertools.permutations(PATHS))
    for _ in range(rounds):
        for name in next(orders):
            samples[name].append(sample(path, name))
    for name, rows in samples.items():
        rates, rss, cpu = zip(*rows)
        mid = median(rates)
        mad = median(abs(rate - mid) for rate in rates)
        print(f"  {name:10} {mid:.1f} fps, MAD {mad:.1f} fps, peak RSS {median(rss):.0f} KiB, "
              f"CPU {median(cpu):.2f} us/frame")
    for name in ("reference", "hybrid"):
        change = paired_change((r[0] for r in samples[name]), (r[0] for r in samples["rust"]))
        print(f"  paired throughput rust vs {name}: {change}", flush=True)


def compare(path, rounds, baseline, candidate):
    # Each worker gets its own plugin search path. Never time the checksum pass.
    environments = []
    outputs = []
    for label, plugin in zip(("baseline", "candidate"), (baseline, candidate)):
        env = dict(os.environ, GST_PLUGIN_PATH_1_0=str(plugin.parent),
                   GST_REGISTRY_1_0=str(path.parent / f"{label}.bin"))
        details = subprocess.check_output(
            ["gst-inspect-1.0", "rsmpeg2videodec"], env=env, text=True, timeout=30)
        if not any(line.rstrip().endswith(f" {plugin}") for line in details.splitlines()):
            raise RuntimeError(f"did not load {plugin}")
        environments.append(env)
        cmd = ["gst-launch-1.0", "-q", "filesrc", f"location={path}", "blocksize=16384",
               "!", "tee", "pull-mode=never", "!", *PATHS["rust"].split(), "!", RAW,
               "!", "checksumsink", "hash=sha256", "sync=false"]
        rows = subprocess.check_output(cmd, env=env, timeout=60).splitlines()
        if len(rows) != FRAMES:
            raise ValueError(f"{label} returned {len(rows)} checksums")
        outputs.append(rows)
    if outputs[0] != outputs[1]:
        raise ValueError("presentation timestamps or decoded pixels differ")

    samples = [[], []]
    for i in range(rounds):
        for index in ((0, 1) if i % 2 == 0 else (1, 0)):
            samples[index].append(sample(path, "rust", environments[index]))
    print(f"  {FRAMES} matching PTS and SHA-256 checksums, {rounds} pairs")
    for metric, before, after in zip(("fps", "peak RSS KiB", "CPU us/frame"),
                                     zip(*samples[0]), zip(*samples[1])):
        print(f"  {metric}: {median(before):.2f} -> {median(after):.2f}, "
              f"paired {paired_change(before, after)}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", default=12, type=int, help="runs per variant (multiple of six)")
    parser.add_argument("--compare", type=Path, metavar="BASELINE_SO",
                        help="compare two builds of the Rust plugin on identical input")
    parser.add_argument("--i420", type=Path, action="append", metavar="FILE",
                        help="use the first 750 frames of local 720x576 I420 at 25 fps "
                             "instead of generated patterns (repeatable)")
    args = parser.parse_args()
    if args.rounds <= 0 or args.rounds % 6:
        parser.error("--rounds must be a positive multiple of six")
    for raw in args.i420 or []:
        if not raw.is_file() or raw.stat().st_size < FRAMES * I420_BYTES:
            parser.error(f"{raw} must contain at least {FRAMES} complete 720x576 I420 frames")
    decoder = Gst.ElementFactory.find("rsmpeg2videodec")
    if decoder is None:
        parser.error("build gst-plugin-mpeg2rs and point GST_PLUGIN_PATH_1_0 at its directory")
    candidate = Path(decoder.get_plugin().get_filename()).resolve()
    print(Gst.version_string(), candidate)
    if args.compare:
        baseline = args.compare.resolve(strict=True)
        print("Baseline", baseline)
        if candidate.samefile(baseline):
            parser.error("baseline and current plugin must be different files")
    inputs = [("local", raw) for raw in args.i420 or []] or [("ball", None), ("smpte", None)]
    for pattern, raw in inputs:
        if raw is not None:
            print("Input", raw, flush=True)
        with tempfile.TemporaryDirectory() as work:
            path = generate(Path(work), pattern, raw)
            if args.compare:
                compare(path, args.rounds, baseline, candidate)
            else:
                measure(path, args.rounds)


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--worker":
        _, rate, cpu = play(sys.argv[3], sys.argv[2], False)
        peak = next(line for line in Path("/proc/self/status").read_text().splitlines()
                    if line.startswith("VmHWM:"))
        print(rate, peak.split()[1], cpu)
    else:
        main()
