"""Run the test-only arithmetic comparison on local main-profile archives."""

import argparse
import os
from pathlib import Path
import subprocess
import sys

from local_check import build_test, run_group
from mpml import EXPECTED


TEST = "video::decoder::static_check::local_stream"


def build():
    return build_test("mpeg2", "--lib", "--features", "alloc")


def measure(binary, path, playback, drift):
    mode = "playback" if playback else "default"
    env = dict(os.environ, MPEG2_STATIC_ES=str(path), MPEG2_STATIC_PLAYBACK=str(int(playback)),
               MPEG2_STATIC_DRIFT=str(int(drift)))
    result = subprocess.run([binary, "--exact", TEST, "--ignored", "--nocapture"],
                            cwd=path.parent, env=env, capture_output=True, timeout=120,
                            text=True, errors="replace")
    lines = result.stdout.splitlines()
    (summary,) = [line for line in lines if line.startswith("static_mode=")]
    row = dict(item.split("=", 1) for item in summary.split())
    if row["static_mode"] != mode:
        raise ValueError("unexpected decoder mode")
    if row["decoding"] == "incomplete" and result.returncode == 101 and "error" in row:
        return "incomplete", summary
    status = row.get("arithmetic")
    if (row["decoding"] != "complete" or status not in ("passed", "mismatch")
            or result.returncode != (0 if status == "passed" else 101)
            or int(row["pictures"]) < 1 or int(row["exact"]) + int(row["idct"]) < 1):
        raise ValueError("inconsistent static report")
    if status == "mismatch":
        # Preserve the position independently of Rust's diagnostic format.
        (failure,) = [line for line in lines if line.startswith("failure_at=")]
        summary += " " + failure
    if drift:
        (control,) = [line for line in lines if line.startswith("free_exact_diff=")]
        summary += " " + control
    return status, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="local main-profile directory")
    parser.add_argument("--group", choices=list(EXPECTED), default="regular")
    parser.add_argument("--drift", action="store_true", help="also measure freely evolving anchors")
    args = parser.parse_args()
    binary = build()
    return run_group(args.root, args.group,
                     lambda path, playback: measure(binary, path, playback, args.drift))


if __name__ == "__main__":
    sys.exit(main())
