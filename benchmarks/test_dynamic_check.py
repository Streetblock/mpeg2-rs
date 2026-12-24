"""Test dynamic report handling with synthetic inputs and a stub test executable."""

import contextlib
import csv
import gzip
import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import dynamic_check


REPORT = ("dynamic_mode=default decoding=complete frames=2 field_pictures=4 "
          "rff=0 frame_events=0 field_events=4 parity_breaks=1")


def result(line, code=0):
    return subprocess.CompletedProcess([], code, f"running 1 test\n{line}\n", "")


class DynamicCheck(unittest.TestCase):
    def test_input_parity_is_retained_separately_from_output_verdict(self):
        with patch("dynamic_check.subprocess.run", return_value=result(REPORT)) as run:
            path = Path("example.m2v")
            self.assertEqual(dynamic_check.measure("test", path, False), ("passed", REPORT))
            self.assertIn("dynamic::elementary::local_stream", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["env"]["MPEG2_DYNAMIC_ES"], str(path))
            self.assertEqual(run.call_args.kwargs["env"]["MPEG2_DYNAMIC_PLAYBACK"], "0")

    def test_missing_duplicate_or_inconsistent_reports_are_never_passes(self):
        for line in ["", REPORT + "\n" + REPORT, REPORT.replace("default", "playback"),
                     REPORT + " frames=2", REPORT.replace("frames=2", "frames=0"),
                     REPORT.replace("pictures=4", "pictures=3"),
                     REPORT.replace("field_events=4", "field_events=0"),
                     "dynamic_mode=default decoding=incomplete error=InvalidPicture"]:
            with (self.subTest(line=line),
                  patch("dynamic_check.subprocess.run", return_value=result(line))):
                with self.assertRaises(ValueError):
                    dynamic_check.measure("test", Path("sample"), False)

    def test_only_explicit_input_rejection_gets_a_second_attempt(self):
        rejected = result("dynamic_mode=default decoding=incomplete error=InvalidPicture", 101)
        playback = result(REPORT.replace("default", "playback"))
        for responses, status in [([rejected, playback], ("incomplete", "passed")),
                                  ([result("assertion failed", 101)], ("harness", "not_run")),
                                  ([result(REPORT, 101)], ("harness", "not_run"))]:
            with tempfile.TemporaryDirectory() as work:
                root = Path(work)
                (root / "one.gz").write_bytes(gzip.compress(b"synthetic"))
                out = io.StringIO()
                with (patch.object(sys, "argv", ["dynamic_check.py", work]),
                      patch.dict(dynamic_check.EXPECTED, regular=1),
                      patch("dynamic_check.build_test", return_value="test"),
                      patch("dynamic_check.subprocess.run", side_effect=responses) as run,
                      contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO())):
                    self.assertEqual(dynamic_check.main(), 1)
                self.assertEqual(run.call_count, len(responses))
                self.assertEqual(run.call_args.kwargs["env"]["MPEG2_DYNAMIC_PLAYBACK"],
                                 str(len(responses) - 1))
                (row,) = csv.DictReader(io.StringIO(out.getvalue()), delimiter="\t")
                self.assertEqual((row["default"], row["playback"]), status)
