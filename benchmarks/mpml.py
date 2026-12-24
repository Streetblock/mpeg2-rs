"""Offline cross-check of a local 13818-4:2004 Video main-profile directory."""

import argparse
import collections
import csv
import gzip
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import zlib


MAX_BYTES = 128 * 1024 * 1024
DECODER = Path(__file__).resolve().parent / "target/release/examples/mpml"
EXPECTED = {"regular": 43, "twilight_zone": 5}
PROFILE_ONLY = 2  # Complete decode with out-of-profile headers (examples/mpml.rs).


def unpack(archive, target):
    digest = hashlib.sha256()
    if archive.stat().st_size > MAX_BYTES:
        raise ValueError("archive exceeds 128 MiB")
    with gzip.open(archive, "rb") as src, target.open("xb") as dst:
        while chunk := src.read(65536):
            if dst.tell() + len(chunk) > MAX_BYTES:
                raise ValueError("stream exceeds 128 MiB")
            digest.update(chunk)
            dst.write(chunk)
    return digest.hexdigest()


def check(archive, args):
    with tempfile.TemporaryDirectory() as work:
        es = Path(work).resolve() / "input.m2v"
        ref = es.with_name("reference.i420")
        digest = unpack(archive, es)

        def decode(*params):
            result = subprocess.run(
                [args.decoder, es, *params], cwd=work, capture_output=True,
                text=True, errors="replace", timeout=90,
            )
            if result.returncode not in (0, 1, PROFILE_ONLY):
                raise ValueError(f"decoder exited with {result.returncode}")
            info = " ".join((result.stdout + result.stderr).split())
            return result.returncode, info

        decoded, info = decode()
        if decoded == 1:
            return digest, "decode", info
        if args.reference:
            command = [args.reference, es, ref]
        else:
            command = [
                "gst-launch-1.0", "-q", "filesrc", "location=input.m2v",
                "!", "mpegvideoparse", "!", "avdec_mpegvideo", "max-threads=1",
                "!", "video/x-raw,format=I420", "!", "filesink", "location=reference.i420",
            ]
        result = subprocess.run(
            command, cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=90,
        )
        if result.returncode or not ref.is_file() or not ref.stat().st_size:
            return digest, "reference", f"no usable reference (exit {result.returncode}) | {info}"
        compared, info = decode(ref, "3", "0.10")
        if compared == 1:
            return digest, "comparison", info
        if PROFILE_ONLY in (decoded, compared):
            return digest, "profile", info
        return digest, "ok", info


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory containing the local .gz streams")
    parser.add_argument("--decoder", type=Path, default=DECODER, help="compiled Rust mpml example")
    parser.add_argument("--reference", type=Path, help="local executable INPUT.m2v OUTPUT.i420")
    args = parser.parse_args()
    args.decoder = args.decoder.resolve()
    if args.reference:
        args.reference = args.reference.resolve()
    cases = sorted(p for p in args.root.rglob("*.gz") if p.name != "INDEX.txt.gz")
    counts = {name: collections.Counter() for name in EXPECTED}
    out = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    out.writerow(["case", "es_sha256", "status", "details"])
    for archive in cases:
        name = archive.relative_to(args.root)
        group = "twilight_zone" if name.parts[0] == "twilight_zone" else "regular"
        try:
            digest, status, info = check(archive, args)
        except (OSError, EOFError, ValueError, zlib.error, subprocess.TimeoutExpired) as exc:
            digest, status, info = "", "harness", str(exc)
        counts[group][status] += 1
        out.writerow([name.as_posix(), digest, status, info])
        sys.stdout.flush()
    failed = False
    for group, expected in EXPECTED.items():
        count = counts[group]
        print(f"{group} ({expected} expected): {dict(count)}", file=sys.stderr)
        failed |= sum(count.values()) != expected or count["ok"] != expected
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
