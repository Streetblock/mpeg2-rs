"""Check GStreamer presentation timing and field flags on local main-profile archives."""

import argparse
import os
from pathlib import Path
import subprocess
import sys

from local_check import build_test, run_group
from mpml import EXPECTED


TEST = "dynamic::elementary::local_stream"


def measure(binary, path, playback):
    mode = "playback" if playback else "default"
    env = dict(os.environ, MPEG2_DYNAMIC_ES=str(path), MPEG2_DYNAMIC_PLAYBACK=str(int(playback)))
    result = subprocess.run([binary, "--exact", TEST, "--ignored", "--nocapture"],
                            cwd=path.parent, env=env, capture_output=True, timeout=120,
                            text=True, errors="replace")
    summaries = [line for line in result.stdout.splitlines() if line.startswith("dynamic_mode=")]
    if len(summaries) != 1:
        raise ValueError(f"got {len(summaries)} dynamic reports (exit {result.returncode})")
    summary = summaries[0]
    row = dict(item.split("=", 1) for item in summary.split())
    if len(row) != len(summary.split()) or row["dynamic_mode"] != mode:
        raise ValueError("duplicate report key or unexpected decoder mode")
    if row["decoding"] == "incomplete" and result.returncode == 101 and row.get("error"):
        return "incomplete", summary
    if row["decoding"] != "complete" or result.returncode != 0:
        raise ValueError("inconsistent dynamic result")
    # Parity discontinuities belong to the input. Preserve the count in
    # the TSV even when the adapter passed all of its output assertions.
    frames, fields, repeats, whole, halves, breaks = (
        int(row[k]) for k in ("frames", "field_pictures", "rff", "frame_events",
                              "field_events", "parity_breaks"))
    if (frames < 1 or fields % 2 or not 0 <= fields <= 2 * frames or not 0 <= repeats <= frames
            or not 0 <= breaks < frames or min(whole, halves) < 0
            or not frames <= whole + halves <= 3 * frames):
        raise ValueError("inconsistent dynamic counts")
    return "passed", summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="local main-profile directory")
    parser.add_argument("--group", choices=list(EXPECTED), default="regular")
    args = parser.parse_args()
    binary = build_test("decoder", "-p", "gst-plugin-mpeg2rs", "--test", "decoder")
    return run_group(args.root, args.group, lambda path, playback: measure(binary, path, playback))


if __name__ == "__main__":
    sys.exit(main())
