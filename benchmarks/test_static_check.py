"""Exercise the local test runner without external material or Cargo."""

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

import static_check


def result(mode="default", verdict="passed", code=0, extra=""):
    line = (f"static_mode={mode} decoding=complete arithmetic={verdict} "
            f"pictures=1 exact=320 idct=64 outside_range=0\n{extra}")
    return subprocess.CompletedProcess([], code, line, "")


class StaticCheck(unittest.TestCase):
    def test_static_errors_keep_location_and_drift_is_diagnostic(self):
        for drift, measured in [(False, result(verdict="mismatch", code=101,
                                               extra="failure_at=0,1,5,7")),
                                (True, result(extra="free_exact_diff=1 free_idct_diff=7 free_peak=4"))]:
            with patch("static_check.subprocess.run", return_value=measured) as run:
                status, info = static_check.measure("test", Path("sample"), False, drift)
                self.assertEqual(status, "passed" if drift else "mismatch")
                self.assertIn("free_peak=4" if drift else "failure_at=0,1,5,7", info)
                self.assertEqual(run.call_args.kwargs["env"]["MPEG2_STATIC_DRIFT"], str(int(drift)))

    def test_empty_wrong_or_inconsistent_reports_are_never_passes(self):
        for measured in [result(mode="playback"), result(code=101), result(verdict="mismatch"),
                         subprocess.CompletedProcess([], 0, "0 tests\n", "")]:
            with patch("static_check.subprocess.run", return_value=measured):
                with self.assertRaises(ValueError):
                    static_check.measure("test", Path("sample"), False, False)

    def test_playback_does_not_replace_rejection_or_mask_missing_cases(self):
        rejected = subprocess.CompletedProcess([], 101,
            "static_mode=default decoding=incomplete error=InvalidPicture\n", "")
        for responses, expected, code in [([rejected, result(mode="playback")], 1, 1),
                                          ([result()], 1, 0), ([result()], 2, 1)]:
            with tempfile.TemporaryDirectory() as work:
                root = Path(work)
                (root / "one.gz").write_bytes(gzip.compress(b"synthetic"))
                out = io.StringIO()
                with (patch.object(sys, "argv", ["static_check.py", work]),
                      patch.dict(static_check.EXPECTED, regular=expected),
                      patch("static_check.build", return_value="test"),
                      patch("static_check.subprocess.run", side_effect=responses),
                      contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO())):
                    self.assertEqual(static_check.main(), code)
                (row,) = csv.DictReader(io.StringIO(out.getvalue()), delimiter="\t")
                self.assertEqual(row["default"], "incomplete" if len(responses) > 1 else "passed")
                self.assertEqual(row["playback"], "passed" if len(responses) > 1 else "not_run")
