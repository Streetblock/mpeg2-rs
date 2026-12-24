"""Rotate local plugin builds in independent GStreamer processes."""

import contextlib
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile


def measure(path, directory):
    # GStreamer cannot register multiple versions of one factory in a process.
    from pipelines import Gst, NAMES, pipeline

    reference, element = NAMES
    loaded = Path(Gst.ElementFactory.find(element).get_plugin().get_filename())
    if not loaded.samefile(directory / "libgstmpeg2rs.so"):
        raise RuntimeError(f"unexpected plugin {loaded}")
    print(f"Testing {loaded}", file=sys.stderr)
    with contextlib.redirect_stdout(sys.stderr):
        _, count, data, stamps = pipeline(path, reference, 16384, True, True)
        _, actual, check, times = pipeline(path, element, 16384, True, True)
    assert count == actual and data == check and stamps == times
    del data, check, stamps, times
    print("ready", flush=True)
    for line in sys.stdin:
        name = reference if line.strip() == "reference" else element
        elapsed, actual, _, _ = pipeline(path, name, 16384, True, False)
        assert count == actual
        print(elapsed, flush=True)


def compare(path, directories):
    mib = path.stat().st_size / 1048576
    workers = []
    with tempfile.TemporaryDirectory() as temp, contextlib.ExitStack() as stack:
        for index, directory in enumerate(directories):
            env = dict(os.environ, GST_PLUGIN_PATH_1_0=str(directory),
                       GST_REGISTRY_1_0=f"{temp}/{index}.bin")
            proc = stack.enter_context(subprocess.Popen(
                [sys.executable, __file__, "--worker", path, directory],
                env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
            ))
            if proc.stdout.readline().strip() != "ready":
                raise RuntimeError(f"failed to verify {directory}")
            workers.append(proc)

        # The first process also measures the stock tsdemux.
        samples = [[] for _ in range(len(workers) + 1)]
        for round_number in range(32):
            for step in range(len(samples)):
                i = (step + round_number) % len(samples)
                proc = workers[i] if i < len(workers) else workers[0]
                print("plugin" if i < len(workers) else "reference", file=proc.stdin, flush=True)
                samples[i].append(mib / float(proc.stdout.readline()))
        for proc in workers:
            proc.stdin.close()
            if proc.wait() != 0:
                raise RuntimeError("benchmark subprocess failed")
    for label, rates in zip([*directories, "tsdemux"], samples):
        print(f"{statistics.median(rates):6.0f} MiB/s  {label}")


def peak_memory(path, directories, video=False):
    # Separate processes keep the byte-for-byte preflight and Python itself
    # out of the measured peak. Warm each registry before measuring.
    with tempfile.TemporaryDirectory() as temp:
        reading = Path(temp) / "rss"
        variants = []
        for index, directory in enumerate([*directories, None]):
            if video:
                name = "rsmpeg2videoparse" if directory else "mpegvideoparse"
            else:
                name = "rsmpeg2tsdemux" if directory else "tsdemux"
            env = dict(os.environ, GST_PLUGIN_PATH_1_0=str(directory or ""),
                       GST_REGISTRY_1_0=f"{temp}/{index}.bin")
            details = subprocess.check_output(["gst-inspect-1.0", name], env=env, text=True)
            if directory and str(directory / "libgstmpeg2rs.so") not in details:
                raise RuntimeError(f"plugin not found in {directory}")
            caps = ["video/mpeg,mpegversion=2,systemstream=false", "!"] if video else []
            cmd = ["/usr/bin/time", "-f", "%M", "-o", reading, "gst-launch-1.0", "-q",
                   "filesrc", f"location={path}", "blocksize=16384", "!", "tee",
                   "pull-mode=never", "!", *caps, name, "!", "fakesink", "sync=false",
                   "enable-last-sample=false"]
            variants.append((directory or name, cmd, env, []))
        for i in range(9):
            for j in range(len(variants)):
                _, cmd, env, samples = variants[(i + j) % len(variants)]
                subprocess.run(cmd, env=env, check=True, timeout=30)
                samples.append(int(reading.read_text()))
        for label, _, _, samples in variants:
            print(f"{statistics.median(samples):6} KiB peak RSS  {label}")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--worker":
        measure(Path(sys.argv[2]), Path(sys.argv[3]))
    elif len(sys.argv) == 4 and sys.argv[1] == "--video-rss":
        peak_memory(Path(sys.argv[2]), [Path(sys.argv[3]).resolve()], video=True)
    elif len(sys.argv) >= 5 and sys.argv[1] == "--rss":
        peak_memory(Path(sys.argv[2]), [Path(d).resolve() for d in sys.argv[3:]])
    elif len(sys.argv) >= 4:
        compare(Path(sys.argv[1]), [Path(d).resolve() for d in sys.argv[2:]])
    else:
        sys.exit("usage: variants.py [--rss] INPUT.ts BASE_DIR [OTHER_DIR ...] EXPERIMENT_DIR"
                 " | --video-rss INPUT.m2v PLUGIN_DIR")
