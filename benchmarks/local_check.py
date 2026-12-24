"""Build a test executable and run a local archive group with strict accounting."""

from collections import Counter
import csv
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import zlib

from mpml import EXPECTED, unpack


def build_test(target, *options):
    root = Path(__file__).resolve().parents[1]
    cmd = ["cargo", "test", "--locked", "--release", *options,
           "--no-run", "--message-format", "json"]
    output = subprocess.run(cmd, check=True, cwd=root, stdout=subprocess.PIPE, text=True)
    (binary,) = [row["executable"] for row in map(json.loads, output.stdout.splitlines())
                 if row.get("executable") and row["target"]["name"] == target]
    return binary


def run_group(root, group, measure):
    """Retry incomplete inputs only. A playback success never replaces a default failure."""
    counts = Counter()
    out = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    out.writerow(["case", "es_sha256", "default", "playback", "details"])
    for archive in sorted(root.rglob("*.gz")):
        name = archive.relative_to(root)
        twilight = name.parts[0] == "twilight_zone"
        if archive.name == "INDEX.txt.gz" or twilight != (group == "twilight_zone"):
            continue
        digest, default, playback, details = "", "harness", "not_run", ""
        try:
            with tempfile.TemporaryDirectory() as work:
                path = Path(work).resolve() / "input.m2v"
                digest = unpack(archive, path)
                default, details = measure(path, False)
                if default == "incomplete":
                    playback = "harness"
                    playback, info = measure(path, True)
                    details += " | " + info
        except (OSError, EOFError, ValueError, KeyError, zlib.error, subprocess.TimeoutExpired) as exc:
            details += f" | {exc}"
        counts[default, playback] += 1
        out.writerow([name.as_posix(), digest, default, playback, details])
        sys.stdout.flush()
    expected = EXPECTED[group]
    print(f"{group} ({sum(counts.values())}/{expected}) (default, playback) {dict(counts)}",
          file=sys.stderr)
    return int(sum(counts.values()) != expected or counts["passed", "not_run"] != expected)
