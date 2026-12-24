"""Offline cross-check of a local 13818-4:2004 Video main-profile directory."""

import argparse
import collections
import csv
from dataclasses import dataclass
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
INPUT_WARNING = 2  # Completed despite input findings.
VIOLATIONS = {"prediction", "macroblock_bits", "profile", "vbv"}
UNCERTAIN = {"prediction_indeterminate", "vbv_indeterminate"}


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


@dataclass
class Result:
    digest: str = ""
    default: str = "not_run"
    playback: str = "not_run"
    pixels: str = "not_run"
    inputs: str = "incomplete"
    findings: str = "none"
    details: str = ""

    def accepted(self, check):
        # Local test gates only. No result here certifies ISO compliance.
        decoder = self.default == "complete" and self.pixels == "passed"
        inputs = self.inputs == "clear"
        return {"decoder": decoder, "input": inputs, "both": decoder and inputs}[check]

    def status(self):
        if self.default == "not_run" or "harness" in (self.playback, self.pixels):
            return "harness"
        if self.default != "complete" and self.playback != "complete":
            return "decode"
        if self.pixels == "reference_error":
            return "reference"
        if self.pixels == "mismatch":
            return "comparison"
        if self.findings != "none":
            return self.findings.split(",")[0]
        if self.default != "complete":
            return "playback_only"
        return "ok" if self.pixels == "passed" else "input_only"


def decode(args, es, strict, *params):
    cmd = [args.decoder, *(["--strict"] if strict else []), es, *params]
    result = subprocess.run(cmd, cwd=es.parent, capture_output=True,
                            text=True, errors="replace", timeout=90)
    info = " ".join((result.stdout + " " + result.stderr).split())
    lines = [line for line in result.stdout.splitlines() if line.startswith("decoder_mode=")]
    if result.returncode not in (0, 1, INPUT_WARNING) or len(lines) != 1:
        raise ValueError(f"no usable mpml report (exit {result.returncode}): {info}")
    row = dict(item.split("=", 1) for item in lines[0].split())
    if (row.get("decoder_mode") != ("default" if strict else "playback")
            or row.get("decoding") not in ("complete", "incomplete")
            or row.get("input_checks") not in ("clear", "violation", "indeterminate", "incomplete")
            or not row.get("input_findings")
            or row.get("pixels") not in ("not_run", "passed", "mismatch", "reference_error")):
        raise ValueError("unrecognized mpml report")
    complete = row["decoding"] == "complete"
    findings = set() if row["input_findings"] == "none" else set(row["input_findings"].split(","))
    if findings & VIOLATIONS:
        expected = "violation"
    elif not complete:
        expected = "incomplete"
    else:
        expected = "indeterminate" if findings else "clear"
    success = complete and row["pixels"] in ("passed", "not_run")
    code = (0 if expected == "clear" else INPUT_WARNING) if success else 1
    if (result.returncode != code or row["input_checks"] != expected
            or bool(findings - VIOLATIONS - UNCERTAIN)
            or (row["pixels"] != "not_run") != (complete and bool(params))):
        raise ValueError("inconsistent mpml report")
    return row, info


def check(archive, args):
    report = Result()
    with tempfile.TemporaryDirectory() as work:
        es = Path(work).resolve() / "input.m2v"
        ref = es.with_name("reference.i420")
        report.digest = unpack(archive, es)
        row, report.details = decode(args, es, True)
        report.default = row["decoding"]
        report.inputs = row["input_checks"]
        report.findings = row["input_findings"]
        strict = report.default == "complete"
        if not strict:
            # Retry only as a diagnostic. Preserve the default rejection.
            try:
                row, info = decode(args, es, False)
            except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
                report.playback = "harness"
                report.details += f" | playback: {exc}"
                return report
            report.playback = row["decoding"]
            report.details += " | playback: " + info
            report.inputs = row["input_checks"]
            report.findings = row["input_findings"]
        if row["decoding"] != "complete" or args.check == "input":
            return report

        if args.reference:
            command = [args.reference, es, ref]
        else:
            command = [
                "gst-launch-1.0", "-q", "filesrc", "location=input.m2v",
                "!", "mpegvideoparse", "!", "avdec_mpegvideo", "max-threads=1",
                "!", "video/x-raw,format=I420", "!", "filesink", "location=reference.i420",
            ]
        # A failed reference, timeout or comparison must never erase the
        # independent decode and bitstream observations from the first pass.
        try:
            result = subprocess.run(
                command, cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                timeout=90,
            )
            if result.returncode or not ref.is_file() or not ref.stat().st_size:
                report.pixels = "reference_error"
                report.details += f" | no usable reference (exit {result.returncode})"
                return report
            compared, info = decode(args, es, strict, ref, "3", "0.10")
            if any(row[key] != compared[key] for key in ("decoding", "input_checks", "input_findings")):
                raise ValueError("decoder results changed during comparison")
            report.pixels = compared["pixels"]
            if strict:
                report.details = info
            else:
                report.details += " | comparison: " + info
        except (OSError, ValueError, subprocess.TimeoutExpired) as exc:
            report.pixels = "harness"
            report.details += f" | {exc}"
        return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="directory containing the local .gz streams")
    parser.add_argument("--decoder", type=Path, default=DECODER, help="compiled Rust mpml example")
    parser.add_argument("--reference", type=Path, help="local executable INPUT.m2v OUTPUT.i420")
    parser.add_argument("--check", choices=["decoder", "input", "both"], default="both",
                        help="local exit criterion, input skips the external reference")
    parser.add_argument("--group", choices=["all", *EXPECTED], default="all")
    args = parser.parse_args()
    args.decoder = args.decoder.resolve()
    if args.reference:
        args.reference = args.reference.resolve()
    cases = sorted(p for p in args.root.rglob("*.gz") if p.name != "INDEX.txt.gz")
    groups = EXPECTED if args.group == "all" else {args.group: EXPECTED[args.group]}
    columns = ("default", "playback", "pixels", "inputs")
    counts = {name: {c: collections.Counter() for c in columns} for name in groups}
    out = csv.writer(sys.stdout, delimiter="\t", lineterminator="\n")
    out.writerow(["case", "es_sha256", "status", "details", *columns, "findings"])
    failed = False
    for archive in cases:
        name = archive.relative_to(args.root)
        group = "twilight_zone" if name.parts[0] == "twilight_zone" else "regular"
        if group not in groups:
            continue
        try:
            report = check(archive, args)
        except (OSError, EOFError, ValueError, zlib.error, subprocess.TimeoutExpired) as exc:
            report = Result(details=str(exc))
        failed |= not report.accepted(args.check)
        for column in columns:
            counts[group][column][getattr(report, column)] += 1
        out.writerow([name.as_posix(), report.digest, report.status(), report.details,
                      *(getattr(report, c) for c in columns), report.findings])
        sys.stdout.flush()
    for group, expected in groups.items():
        total = sum(counts[group]["default"].values())
        print(f"{group} ({total}/{expected}):", file=sys.stderr)
        for column in columns:
            print(f"  {column}: {dict(counts[group][column])}", file=sys.stderr)
        failed |= total != expected
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
