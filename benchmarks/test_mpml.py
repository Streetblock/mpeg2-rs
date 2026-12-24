"""Synthetic cases for the offline runner. No media or external tools."""

import contextlib
import gzip
import io
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import mpml


def outcome(code=0, mode="default", decoding="complete", inputs="clear",
            findings="none", pixels="not_run"):
    line = (f"decoder_mode={mode} decoding={decoding} input_checks={inputs} "
            f"input_findings={findings} pixels={pixels}\n")
    return subprocess.CompletedProcess([], code, line, "")


def reference(cmd, **kwargs):
    Path(cmd[2]).write_bytes(b"synthetic")
    return subprocess.CompletedProcess(cmd, 0)


class Runner(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.archive = self.root / "sample.gz"
        self.archive.write_bytes(gzip.compress(b"synthetic"))
        self.args = SimpleNamespace(decoder="decoder", reference="reference", check="both")

    def check(self, *steps):
        actions = iter(steps)

        def fake(cmd, **kwargs):
            step = next(actions)
            if isinstance(step, Exception):
                raise step
            return step(cmd, **kwargs) if callable(step) else step

        with patch("mpml.subprocess.run", side_effect=fake) as run:
            result = mpml.check(self.archive, self.args)
        self.assertEqual(run.call_count, len(steps))
        self.assertIn("--strict", run.call_args_list[0].args[0])
        return result

    def test_findings_do_not_prevent_comparison(self):
        issues = dict(inputs="violation", findings="profile,vbv,vbv_indeterminate")
        for pixels, code in [("passed", 2), ("mismatch", 1), ("reference_error", 1)]:
            result = self.check(outcome(2, **issues), reference,
                                outcome(code, pixels=pixels, **issues))
            self.assertEqual(result.findings, issues["findings"])
            self.assertEqual(result.pixels, pixels)
            self.assertEqual(result.accepted("decoder"), pixels == "passed")
            self.assertFalse(result.accepted("input"))
            self.assertFalse(result.accepted("both"))

    def test_playback_does_not_replace_default_result(self):
        rejected = outcome(1, decoding="incomplete", inputs="incomplete")
        playback = dict(mode="playback", inputs="violation", findings="profile")
        result = self.check(rejected, outcome(2, **playback), reference,
                            outcome(2, pixels="passed", **playback))
        self.assertEqual((result.default, result.playback), ("incomplete", "complete"))
        self.assertFalse(result.accepted("decoder"))
        failed = self.check(rejected, subprocess.TimeoutExpired("decoder", 90))
        self.assertEqual((failed.default, failed.status()), ("incomplete", "harness"))
        self.assertFalse(failed.accepted("input"))

    def test_bad_reference_preserves_input_checks(self):
        for error in [subprocess.CompletedProcess([], 1), subprocess.CompletedProcess([], 0),
                      subprocess.TimeoutExpired("reference", 90), FileNotFoundError()]:
            result = self.check(outcome(), error)
            self.assertTrue(result.accepted("input"))
            self.assertFalse(result.accepted("decoder"))
            self.assertEqual(result.default, "complete")
        changed = self.check(outcome(), reference, outcome(2, inputs="violation",
                                                         findings="vbv", pixels="passed"))
        self.assertEqual(changed.status(), "harness")
        self.assertEqual(changed.inputs, "clear")

    def test_input_only_skips_reference_and_keeps_unknowns(self):
        self.args.check = "input"
        result = self.check(outcome())
        self.assertTrue(result.accepted("input"))
        self.assertFalse(result.accepted("decoder"))
        unknown = self.check(outcome(2, inputs="indeterminate", findings="vbv_indeterminate"))
        self.assertFalse(unknown.accepted("input"))
        self.assertEqual(unknown.pixels, "not_run")

    def test_inconsistent_reports_are_never_passes(self):
        for bad in [outcome(1), outcome(0, pixels="passed"), outcome(2, inputs="violation"),
                    outcome(1, decoding="incomplete"), outcome(0, mode="playback"),
                    outcome(2, inputs="indeterminate", findings="vbv")]:
            with self.assertRaises(ValueError):
                self.check(bad)

    def test_group_selection_and_missing_cases(self):
        extra = self.root / "twilight_zone"
        extra.mkdir()
        (extra / "broken.gz").write_bytes(b"bad")
        argv = ["mpml.py", str(self.root), "--group", "regular", "--check", "input"]
        for expected, status in [(1, 0), (2, 1)]:
            output = io.StringIO()
            with (patch.object(sys, "argv", argv), patch.dict(mpml.EXPECTED, regular=expected),
                  patch("mpml.subprocess.run", return_value=outcome()),
                  contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO())):
                self.assertEqual(mpml.main(), status)
            self.assertEqual(len(output.getvalue().splitlines()), 2)
            self.assertNotIn("broken", output.getvalue())
