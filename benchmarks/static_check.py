"""Run the test-only arithmetic comparison on local main-profile archives."""

import argparse
from collections import Counter
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import zlib

from mpml import EXPECTED, unpack


TEST = "video::decoder::static_check::local_stream"
ROOT = Path(__file__).resolve().parents[1]


def build():
    cmd = ["cargo", "test", "--locked", "--release", "--lib", "--features", "alloc",
           "--no-run", "--message-format", "json"]
    output = subprocess.run(cmd, check=True, cwd=ROOT, stdout=subprocess.PIPE, text=True)
    (binary,) = [row["executable"] for row in map(json.loads, output.stdout.splitlines())
                 if row.get("executable") and row["target"]["name"] == "mpeg2"]
    return binary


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
    counts = Counter()
    out = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    out.writerow(["case", "es_sha256", "default", "playback", "details"])
    for archive in sorted(args.root.rglob("*.gz")):
        name = archive.relative_to(args.root)
        twilight = name.parts[0] == "twilight_zone"
        if archive.name == "INDEX.txt.gz" or twilight != (args.group == "twilight_zone"):
            continue
        digest, default, playback, details = "", "harness", "not_run", ""
        try:
            with tempfile.TemporaryDirectory() as work:
                path = Path(work).resolve() / "input.m2v"
                digest = unpack(archive, path)
                default, details = measure(binary, path, False, args.drift)
                if default == "incomplete":
                    playback = "harness"
                    playback, info = measure(binary, path, True, args.drift)
                    details += " | " + info
        except (OSError, EOFError, ValueError, KeyError, zlib.error, subprocess.TimeoutExpired) as exc:
            details += f" | {exc}"
        counts[default, playback] += 1
        out.writerow([name.as_posix(), digest, default, playback, details])
        sys.stdout.flush()
    expected = EXPECTED[args.group]
    print(f"{args.group} ({sum(counts.values())}/{expected}) (default, playback) {dict(counts)}",
          file=sys.stderr)
    return int(sum(counts.values()) != expected or counts["passed", "not_run"] != expected)


if __name__ == "__main__":
    sys.exit(main())
