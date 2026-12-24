"""Warm push pipelines for locating overhead outside the M4 memory benchmark."""
from pathlib import Path
import statistics
import sys

from pipelines import PARSERS, ROUNDS, VIDEO_CAPS, pipeline


def measure(path):
    original = path.read_bytes()
    # The control keeps the same filesrc, tee, capsfilter and fakesink.
    # It emits input blocks. The parsers emit complete pictures.
    cases = [(block, name) for block in (1316, 16384, 65536)
             for name in (f"capsfilter caps={VIDEO_CAPS}", *PARSERS)]
    sizes = None
    samples = {}
    counts = {}
    for case in cases:
        block, name = case
        _, count, data, stamps = pipeline(str(path), name, block, True, True)
        assert data == original
        if name in PARSERS:
            boundaries = [stamp[2] for stamp in stamps]
            if sizes is None:
                sizes = boundaries
            assert boundaries == sizes
        counts[case] = count
        samples[case] = []
    del data, original
    for i in range(ROUNDS):
        for case in cases[i % len(cases):] + cases[:i % len(cases)]:
            block, name = case
            elapsed, count, _, _ = pipeline(str(path), name, block, True, False)
            assert count == counts[case]
            samples[case].append(elapsed)
    mib = path.stat().st_size / 1048576
    for case, times in samples.items():
        block, name = case
        median = statistics.median(times)
        label = name if name in PARSERS else "no parser"
        print(f"{block:6}  {label:18} {median * 1000:7.2f} ms  {mib / median:7.0f} MiB/s")


if __name__ == "__main__":
    measure(Path(sys.argv[1]))
