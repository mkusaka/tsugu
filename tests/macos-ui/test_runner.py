"""Portable result-path tests. All external processes are simulated.

Run with python3 tests/macos-ui/test_runner.py on any supported CI host.
"""
from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
from subprocess import CompletedProcess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import runner


class HostedUIResults(unittest.TestCase):
    def exercise(self, summary=None, *, host="TextEdit", probe=False, test_error=None, tool_status=0):
        """Execute the actual runner with a disposable fixture and no desktop access."""
        self.output = StringIO()
        self.commands = []

        def simulate(argv, **options):
            self.commands.append(argv[0])
            if argv[0].endswith("/InputHost"):
                self.assertEqual(host, "FirstUse")
                self.assertEqual(argv[1:], ["--prime"])
                self.assertTrue(options["capture_output"])
                return CompletedProcess(argv, 0)
            if argv[0] == "pgrep":
                self.assertEqual(argv, ["pgrep", "-x", "tsugu-ime"])
                self.assertTrue(options["capture_output"])
                self.assertIsNotNone(test_error)
                self.assertFalse(probe)
                self.assertNotEqual(host, "Keyboard")
                return CompletedProcess(argv, 0, stdout=b"DO_NOT_ECHO")
            if argv[0] == "open":
                if host == "Keyboard":
                    self.assertEqual(argv, ["open", "-b", "com.apple.systempreferences",
                        "x-apple.systempreferences:com.apple.Keyboard-Settings.extension?InputSources"])
                else:
                    self.assertEqual(argv[2], "com.apple." + host)
                    self.assertTrue(Path(argv[3]).is_file())
                return CompletedProcess(argv, 0)
            if argv[0] == "xcodebuild":
                self.assertEqual("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOSTED_FIRST_USE" in argv,
                                 host == "FirstUse")
                option = "SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE"
                self.assertEqual(option in argv, probe)
                self.assertEqual("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOSTED_KEYBOARD" in argv,
                                 host == "Keyboard")
                if argv[-1] == "test-without-building" and test_error is not None:
                    options["stdout"].write(test_error.encode())
                    return CompletedProcess(argv, 65)
                return CompletedProcess(argv, 0)
            self.assertEqual(argv[:5], ["xcrun", "xcresulttool", "get", "test-results", "summary"])
            return CompletedProcess(argv, tool_status, stdout=json.dumps(summary).encode())

        with tempfile.TemporaryDirectory() as work:
            env = dict(HOME=work, GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                       RUNNER_OS="macOS", RUNNER_TEMP=work)
            system = SimpleNamespace(platform="darwin", argv=["runner.py", host] + (["--probe"] if probe else []))
            with patch.object(runner.subprocess, "run", side_effect=simulate), \
                    patch.object(runner, "sys", system), patch.dict(os.environ, env), \
                    redirect_stdout(self.output):
                runner.run()

    def test_first_use_is_main_only_and_not_acceptance(self):
        trusted = dict(GITHUB_REPOSITORY="mkusaka/tsugu", GITHUB_REF="refs/heads/main",
                       GITHUB_EVENT_NAME="push", TSUGU_CONFIRM_SOURCE="org.tsugu.inputmethod.Tsugu")
        for key in trusted:
            with self.subTest(key=key), patch.dict(os.environ, {**trusted, key: "untrusted"}):
                with self.assertRaises(SystemExit):
                    self.exercise(host="FirstUse")
                self.assertEqual(self.commands, [])
        with patch.dict(os.environ, trusted):
            self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0), host="FirstUse")
            self.assertIn("Verify input independently", self.output.getvalue())
            self.assertNotIn("SKK verified", self.output.getvalue())
            with self.assertRaises(SystemExit):
                self.exercise(host="FirstUse", probe=True)
            self.assertEqual(self.commands, [])

    def test_one_confirmed_pass_per_host(self):
        for host in ("TextEdit", "Safari"):
            with self.subTest(host=host):
                self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0), host=host)
                self.assertIn(f"{host} XCTest passed", self.output.getvalue())
                self.assertEqual(self.commands, ["xcodebuild", "open", "xcodebuild", "xcrun"])

    def test_keyboard_never_reports_an_input_pass(self):
        self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0), host="Keyboard")
        self.assertIn("Verify source state separately", self.output.getvalue())
        self.assertNotIn("SKK verified", self.output.getvalue())
        with self.assertRaisesRegex(SystemExit, "keyboard-sheet"):
            self.exercise(host="Keyboard", test_error="TSUGU_UI keyboard-sheet")
        with self.assertRaisesRegex(SystemExit, "do not accept flags"):
            self.exercise(host="Keyboard", probe=True)
        self.assertEqual(self.commands, [])

    def test_probe_cannot_report_ime_success(self):
        for host in ("TextEdit", "Safari"):
            with self.subTest(host=host):
                self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0),
                              host=host, probe=True)
                self.assertIn("probe passed. IME untested.", self.output.getvalue())
                self.assertNotIn("SKK verified", self.output.getvalue())
                with self.assertRaisesRegex(SystemExit, "digit-mismatch"):
                    self.exercise(host=host, probe=True, test_error="TSUGU_UI digit-mismatch")

    def test_no_success_on_failure_skip_empty_or_extra_test(self):
        for passed, failed, skipped in [(0, 1, 0), (1, 1, 0), (0, 0, 1),
                                        (1, 0, 1), (0, 0, 0), (2, 0, 0)]:
            with self.subTest(counts=(passed, failed, skipped)):
                with self.assertRaises(SystemExit):
                    self.exercise(dict(passedTests=passed, failedTests=failed, skippedTests=skipped))
                self.assertNotIn("XCTest passed", self.output.getvalue())

    def test_incomplete_or_unreadable_summary_is_not_a_pass(self):
        with self.assertRaises(SystemExit):
            self.exercise(dict(passedTests=1, failedTests=0))
        with self.assertRaises(SystemExit):
            self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0), tool_status=1)

    def test_permission_failures_do_not_echo_ax_values(self):
        for fragment, label in [
            ("TextEditTests.swift:7:4: error: DO_NOT_ECHO keyboard focus", "Host lost keyboard focus"),
            ("Not authorized to perform UI automation", "authorization denied"),
            ("Operation not permitted", "permission unavailable"),
            ("Accessibility API disabled", "Accessibility unavailable"),
            ("TSUGU_UI standard-mismatch\nTSUGU_UI skk-mismatch", "skk-mismatch"),
        ]:
            with self.subTest(fragment=fragment):
                with self.assertRaises(SystemExit) as failure:
                    self.exercise(test_error=fragment + "\nAXValue: DO_NOT_ECHO")
                self.assertIn("running=True, crash report present=False", self.output.getvalue())
                self.assertIn(label, str(failure.exception))
                self.assertNotIn("DO_NOT_ECHO", str(failure.exception) + self.output.getvalue())
                self.assertNotIn("xcrun", self.commands)

    def test_crash_output_is_allowlisted(self):
        with tempfile.TemporaryDirectory() as work:
            report = dict(procName="tsugu-ime", exception={"signal": "SIGABRT"},
                          usedImages=[{"name": "tsugu-ime"}],
                          threads=[dict(triggered=True, frames=[
                              dict(imageIndex=0, imageOffset=8, symbol="dispatch DO_NOT_ECHO")])])
            Path(work, "tsugu-ime-test.ips").write_text("{}\n" + json.dumps(report))
            with redirect_stdout(StringIO()) as output:
                runner.classify_crash(Path(work))
            self.assertIn("ime-dispatch", output.getvalue())
            self.assertNotIn("DO_NOT_ECHO", output.getvalue())

    def test_swift_error_retains_location_but_not_path(self):
        log = "TextEditTests.swift:7:4: error: cannot open private-project/module.swift"
        self.assertEqual(runner.diagnostic(log, compiling=True), "Swift line 7, column 4 — cannot open <path>")


if __name__ == "__main__":
    unittest.main()
