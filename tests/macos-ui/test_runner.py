"""Portable result-path tests. All external processes are simulated.

Run with python3 tests/macos-ui/test_runner.py on any supported CI host.
"""
from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
from subprocess import CompletedProcess, TimeoutExpired
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import runner


TRUSTED = dict(GITHUB_REPOSITORY="mkusaka/tsugu", GITHUB_REF="refs/heads/main",
               GITHUB_EVENT_NAME="push", TSUGU_CONFIRM_SOURCE="org.tsugu.inputmethod.Tsugu")


class HostedUIResults(unittest.TestCase):
    def exercise(self, summary=None, *, host="TextEdit", probe=False, test_error=None, tool_status=0,
                 prime=b"TSUGU_PRIME literal\n", stop_early=False, stubborn=False, trigger_error=None, pending_after=0,
                 recheck=b"TSUGU_RECHECK literal\n"):
        """Execute the actual runner with a disposable fixture and no desktop access."""
        self.output = StringIO()
        self.commands = []

        def start(argv, **options):
            self.assertEqual(host, "FirstUse")
            self.assertTrue(argv[0].endswith("/InputHost"))
            self.assertEqual(len(argv), 3)
            self.assertEqual(argv[1], "--prime")
            self.assertRegex(argv[2], r"^TsuguTrial[0-9a-f]{12}$")
            source = next(Path(os.environ["RUNNER_TEMP"]).glob("tsugu-ui-*/TextEditTests.swift"))
            self.assertIn('let marker = "' + argv[2] + '"', source.read_text())
            self.assertEqual(options["stdin"], runner.subprocess.PIPE)
            self.assertEqual(options["stderr"], runner.subprocess.DEVNULL)
            self.commands.append("prime")
            read, write = os.pipe()
            writer = os.fdopen(write, "wb", buffering=0)
            self.addCleanup(writer.close)
            attempt = self.commands.count("prime")
            writer.write(prime if attempt <= 1 + pending_after else b"TSUGU_PRIME delivered\n")
            if not prime:
                writer.close()
            self.child = Mock(stdout=os.fdopen(read, "rb"), stdin=Mock())
            def respond(command):
                self.assertEqual(command, b"\x01")
                self.assertEqual(self.commands[-1], "xcrun")
                writer.write(recheck)
            self.child.stdin.write.side_effect = respond
            self.child.poll.return_value = None
            if stubborn:
                self.child.wait.side_effect = [TimeoutExpired(argv, 3), 0]
            return self.child

        def simulate(argv, **options):
            self.commands.append(argv[0])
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
                    self.assertEqual(argv[2], "com.apple." + ("TextEdit" if host == "FirstUse" else host))
                    self.assertTrue(Path(argv[3]).is_file())
                return CompletedProcess(argv, 0)
            if argv[0] == "xcodebuild":
                if "SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_TRIGGER_ONLY" in argv:
                    self.assertEqual(host, "FirstUse")
                    self.assertFalse(any("TSUGU_HOSTED_FIRST_USE" in arg for arg in argv))
                    if trigger_error and argv[-1] == "test-without-building":
                        return CompletedProcess(argv, 65, stdout=trigger_error)
                    return CompletedProcess(argv, 0)
                self.assertEqual("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOSTED_FIRST_USE" in argv,
                                 host == "FirstUse")
                option = "SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE"
                self.assertEqual(option in argv, probe)
                self.assertEqual("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOSTED_KEYBOARD" in argv,
                                 host == "Keyboard")
                if host == "FirstUse" and argv[-1] == "test-without-building":
                    self.child.terminate.assert_not_called()
                    self.assertFalse(self.child.stdout.closed)
                    if stop_early:
                        self.child.poll.return_value = 1
                    if isinstance(test_error, TimeoutExpired):
                        raise test_error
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
            with patch.object(runner.subprocess, "Popen", side_effect=start), \
                    patch.object(runner.subprocess, "run", side_effect=simulate), \
                    patch.object(runner, "sys", system), patch.dict(os.environ, env), \
                    redirect_stdout(self.output):
                runner.run()

    def test_first_use_is_main_only_and_not_acceptance(self):
        trusted = TRUSTED
        for key in trusted:
            with self.subTest(key=key), patch.dict(os.environ, {**trusted, key: "untrusted"}):
                with self.assertRaises(SystemExit):
                    self.exercise(host="FirstUse")
                self.assertEqual(self.commands, [])
        with patch.dict(os.environ, trusted):
            self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0), host="FirstUse")
            self.assertIn("Verify input independently", self.output.getvalue())
            self.assertEqual(self.commands, ["xcodebuild", "prime", "xcodebuild", "open", "xcodebuild", "xcodebuild", "xcrun", "prime"])
            self.child.terminate.assert_called_once()
            self.child.wait.assert_called_once_with(timeout=3)
            self.assertTrue(self.child.stdout.closed)
            self.assertNotIn("SKK verified", self.output.getvalue())
            with self.assertRaises(SystemExit):
                self.exercise(host="FirstUse", probe=True)
            self.assertEqual(self.commands, [])

    @patch.dict(os.environ, TRUSTED)
    def test_delivery_failures_do_not_reopen_settings(self):
        for stage in ("dirty", "reading", "candidate", "commit"):
            with self.subTest(stage=stage), self.assertRaisesRegex(SystemExit, "failed at " + stage):
                self.exercise(host="FirstUse", prime=f"TSUGU_PRIME {stage}\n".encode())
            self.assertEqual(self.commands, ["xcodebuild", "prime"])
            self.child.terminate.assert_called_once()
        for stage in ("literal", "unmarked", "interrupted", "background"):
            self.exercise(dict(passedTests=1, failedTests=0, skippedTests=0),
                          host="FirstUse", prime=f"TSUGU_PRIME {stage}\n".encode())
            self.assertIn("stage=" + stage, self.output.getvalue())
            self.assertEqual(self.commands.count("open"), 1)

    @patch.dict(os.environ, TRUSTED)
    def test_same_context_cannot_replace_fresh_delivery(self):
        success = dict(passedTests=1, failedTests=0, skippedTests=0)
        with self.assertRaisesRegex(SystemExit, "still pending"):
            self.exercise(success, host="FirstUse", pending_after=2, recheck=b"TSUGU_RECHECK delivered\n")
        self.assertEqual(self.output.getvalue().count("after activation stage=delivered"), 2)
        for malformed in (b"TSUGU_RECHECK delivered\nPRIVATE", b"TSUGU_PRIME delivered\n"):
            with self.assertRaisesRegex(SystemExit, "Invalid same-context"):
                self.exercise(success, host="FirstUse", recheck=malformed)
            self.assertNotIn("PRIVATE", self.output.getvalue())
        with self.assertRaisesRegex(SystemExit, "failed conversion"):
            self.exercise(success, host="FirstUse", recheck=b"TSUGU_RECHECK candidate\n")

    @patch.dict(os.environ, TRUSTED)
    def test_new_client_must_prove_delivery_before_restoration(self):
        success = dict(passedTests=1, failedTests=0, skippedTests=0)
        self.exercise(success, host="FirstUse", pending_after=1)
        self.assertEqual(self.commands[-7:], ["prime", "xcodebuild", "open", "xcodebuild",
                                               "xcodebuild", "xcrun", "prime"])
        self.assertEqual(self.commands.count("open"), 2)
        with self.assertRaisesRegex(SystemExit, "still pending"):
            self.exercise(success, host="FirstUse", pending_after=2)
        self.assertEqual(self.commands.count("xcrun"), 2)
        self.assertEqual(self.commands.count("prime"), 3)
        with self.assertRaisesRegex(SystemExit, "first-use-product"):
            self.exercise(success, host="FirstUse", test_error="TSUGU_UI first-use-product")
        self.assertEqual(self.commands.count("prime"), 1)

    @patch.dict(os.environ, TRUSTED)
    def test_trigger_never_confirms_an_interruption(self):
        for marker in ["host-interruption", runner.FIRST_USE]:
            with self.subTest(marker=marker), self.assertRaisesRegex(SystemExit, "first-use-product"):
                self.exercise(host="FirstUse", trigger_error=f"TSUGU_UI {marker}".encode(),
                              test_error="TSUGU_UI first-use-product")
            self.child.terminate.assert_called_once()
        for error in [b"TSUGU_UI modal", b"TSUGU_UI host-interruption\nTSUGU_UI modal", b"DO_NOT_ECHO"]:
            with self.subTest(error=error), self.assertRaisesRegex(SystemExit, "trigger failed"):
                self.exercise(host="FirstUse", trigger_error=error)
            self.assertEqual(self.commands[-2:], ["open", "xcodebuild"])
            self.child.terminate.assert_called_once()

    def test_trigger_document_must_be_unique_synthetic_and_local(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            document = runner.text_document(root, "TsuguTrial0123456789ab", create=True)
            self.assertEqual(document, runner.text_document(root, "", create=False))
            for size in range(1, 8):
                document.write_bytes(b"nihongo"[:size])
                self.assertEqual(document, runner.text_document(root, "", create=False))
            document.write_text("changed")
            with patch.object(Path, "read_bytes", side_effect=AssertionError("must not read old document")):
                self.assertEqual(document, runner.text_document(root, "", create=False))
            extra = document.with_name("other.txt")
            extra.touch()
            with self.assertRaises(SystemExit):
                runner.text_document(root, "", create=False)
            extra.unlink()
            with self.assertRaises(ValueError):
                runner.generate(root, "TsuguTrial123456789abc", "TextEdit", "bad-marker")
            document.unlink()
            other = root / "other"
            other.touch()
            document.symlink_to(other)
            with self.assertRaises(SystemExit):
                runner.text_document(root, "", create=False)

    @patch.dict(os.environ, TRUSTED)
    def test_already_active_requires_exact_delivery_and_live_client(self):
        self.exercise(host="FirstUse", prime=b"TSUGU_PRIME delivered\n")
        self.assertEqual(self.commands, ["xcodebuild", "prime"])
        self.assertIn("No Settings interaction", self.output.getvalue())
        self.child.terminate.assert_called_once()
        for stage in (b"", b"TSUGU_PRIME deliver", b"TSUGU_PRIME delivered\nDO_NOT_ECHO",
                      b"DO_NOT_ECHO\n", b"TSUGU_PRIME ready\n"):
            with self.subTest(stage=stage), self.assertRaises(SystemExit) as err:
                self.exercise(host="FirstUse", prime=stage)
            self.assertNotIn("DO_NOT_ECHO", str(err.exception) + self.output.getvalue())
            self.assertEqual(self.commands, ["xcodebuild", "prime"])
            self.child.terminate.assert_called_once()

    @patch.dict(os.environ, TRUSTED)
    def test_pending_client_lifetime_and_failure_cleanup(self):
        with self.assertRaisesRegex(SystemExit, "stopped during"):
            self.exercise(host="FirstUse", stop_early=True)
        self.assertNotIn("xcrun", self.commands)
        with self.assertRaisesRegex(SystemExit, "first-use-unverified"):
            self.exercise(host="FirstUse", test_error="TSUGU_UI first-use-unverified")
        self.child.terminate.assert_called_once()
        with self.assertRaises(TimeoutExpired):
            self.exercise(host="FirstUse", test_error=TimeoutExpired("xcodebuild", 300), stubborn=True)
        self.child.kill.assert_called_once()
        self.assertEqual(self.child.wait.call_count, 2)
        with patch.object(runner.select, "select", return_value=([], [], [])):
            with self.assertRaisesRegex(SystemExit, "readiness"):
                self.exercise(host="FirstUse")
        self.child.terminate.assert_called_once()
        self.assertEqual(self.commands, ["xcodebuild", "prime"])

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

    def test_ambiguous_summary_is_not_a_pass(self):
        success = dict(passedTests=1, failedTests=0, skippedTests=0)
        self.exercise(dict(success, result="Passed", totalTestCount=1, expectedFailures=0))
        for change in [dict(passedTests=True), dict(failedTests=False),
                       dict(skippedTests=0.0), dict(totalTestCount=2),
                       dict(expectedFailures=1), dict(result="Failed")]:
            with self.subTest(change=change), self.assertRaises(SystemExit):
                self.exercise({**success, **change})
        with self.assertRaises(SystemExit):
            self.exercise([success])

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
