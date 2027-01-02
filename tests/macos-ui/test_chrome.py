"""Run with python3 tests/macos-ui/test_chrome.py. No live desktop needed."""
from contextlib import redirect_stdout
from io import StringIO
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import chrome


class ChromeTrial(unittest.TestCase):
    def test_preflight_is_offline(self):
        with patch.object(chrome.subprocess, "run") as run, patch.object(chrome.subprocess, "Popen") as popen:
            chrome.main(["--preflight"])
            with patch.dict(os.environ, {"RUNNER_ENVIRONMENT": "self-hosted"}):
                with self.assertRaises(SystemExit):
                    chrome.main([])
            run.assert_not_called()
            popen.assert_not_called()

    def test_editable_has_one_label_and_retains_composition_checks(self):
        with tempfile.TemporaryDirectory() as directory:
            _, page = chrome.generate(Path(directory), editable=True)
            html = page.read_text()
            self.assertEqual(html.count('contenteditable="true"'), 1)
            self.assertEqual(html.count(f'aria-label="{page.stem}"'), 1)
            self.assertNotIn("<textarea", html)
            self.assertNotIn("field.value", html)
            for fragment in ["field.innerText", "document.activeElement === field",
                             "compositionstart", "compositionend", "日本語書く", "default-src 'none'"]:
                self.assertIn(fragment, html)

    @unittest.skipUnless(os.environ.get("TSUGU_TEST_CHROMIUM"), "Provide a local Chromium and Playwright")
    def test_differentiate_layout_break_from_user_newline(self):
        from playwright.sync_api import sync_playwright
        with sync_playwright() as api, tempfile.TemporaryDirectory() as root:
            browser = api.chromium.launch(executable_path=os.environ["TSUGU_TEST_CHROMIUM"],
                                          args=["--disable-background-networking"])
            try:
                page = browser.new_page()
                page.set_default_timeout(5000)
                for editable in (False, True):
                    work = Path(root) / str(editable)
                    work.mkdir()
                    _, document = chrome.generate(work, editable)
                    page.goto(document.as_uri())
                    field = page.get_by_role("textbox")
                    field.click()
                    self.assertEqual(page.title(), document.stem + "-ready")
                    page.keyboard.press("7")
                    self.assertEqual(page.title(), document.stem + "-digit")
                    page.keyboard.press("Backspace")
                    placeholder = editable and field.inner_html() == "<br>"
                    self.assertEqual(page.title(), document.stem + ("-cleared" if placeholder else "-ready"))
                    page.keyboard.press("Enter")
                    self.assertEqual(page.title(), document.stem + "-editing")
                    for key in ("Backspace", "x", "Backspace"):
                        page.keyboard.press(key)
                        self.assertNotEqual(page.title(), document.stem + "-cleared")
            finally:
                browser.close()

    def exercise(self, *, editable=False, probe=False, existing=False, failed=False, skipped=False):
        self.output = StringIO()
        self.profile = None
        self.actions = []

        def simulate(argv, **kwargs):
            self.actions.append(argv[0])
            if argv[0] == "pgrep":
                return subprocess.CompletedProcess(argv, 0 if existing else 1)
            if argv[0] == "xcodebuild":
                self.assertEqual("SWIFT_ACTIVE_COMPILATION_CONDITIONS=TSUGU_HOST_PROBE" in argv, probe)
                source = Path(argv[2]).parent / "TextEditTests.swift"
                code = source.read_text()
                self.assertNotIn("CGEvent", code)
                self.assertNotIn("com.apple.Safari", code)
                self.assertIn("com.google.Chrome", code)
                self.assertEqual(code.count("editor.typeKey("), 4)
                if failed and argv[-1] == "test-without-building":
                    return subprocess.CompletedProcess(argv, 65, stdout=b"PRIVATE_DATA TSUGU_UI chrome-mismatch")
                return subprocess.CompletedProcess(argv, 0)
            self.assertEqual(argv[:5], ["xcrun", "xcresulttool", "get", "test-results", "summary"])
            data = dict(passedTests=1, failedTests=0, skippedTests=int(skipped))
            return subprocess.CompletedProcess(argv, 0, stdout=json.dumps(data).encode())

        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            binary = work / "Google Chrome"
            binary.touch()
            with patch.object(chrome, "CHROME", binary), patch.object(chrome.time, "sleep"), \
                    patch.object(chrome.subprocess, "run", side_effect=simulate), \
                    patch.object(chrome.subprocess, "Popen") as popen, redirect_stdout(self.output):
                child = popen.return_value.__enter__.return_value
                child.poll.return_value = None
                try:
                    chrome.trial(work, probe, editable)
                finally:
                    if existing:
                        popen.assert_not_called()
                    else:
                        child.terminate.assert_called_once_with()
                        argv = popen.call_args.args[0]
                        self.assertEqual(argv[0], str(binary))
                        self.assertIn(f"--user-data-dir={work / 'profile'}", argv)
                        self.assertEqual(argv[-1], next(work.glob("*.html")).as_uri())
                        self.assertNotIn("--no-sandbox", argv)
                        self.assertFalse(any(x.startswith("--remote-debugging") for x in argv))
                        self.assertIs(popen.call_args.kwargs["stdin"], subprocess.DEVNULL)

    def test_contenteditable_probe_and_conversion(self):
        for probe in (True, False):
            self.exercise(probe=probe, editable=True)
            self.assertIn("contenteditable", self.output.getvalue())
            self.assertEqual("IME untested" in self.output.getvalue(), probe)

    def test_probe_and_real_scenarios(self):
        for probe in (True, False):
            with self.subTest(probe=probe):
                self.exercise(probe=probe)
                self.assertEqual("IME untested" in self.output.getvalue(), probe)
                self.assertEqual(self.actions, ["xcodebuild", "pgrep", "xcodebuild", "xcrun"])

    def test_existing_process_stops_before_launch(self):
        with self.assertRaisesRegex(SystemExit, "clean Chrome"):
            self.exercise(existing=True)

    def test_failure_is_sanitized_and_stops_child(self):
        with self.assertRaisesRegex(SystemExit, "chrome-mismatch") as failure:
            self.exercise(failed=True)
        self.assertNotIn("PRIVATE_DATA", self.output.getvalue() + str(failure.exception))

    def test_skipped_verification_is_failure(self):
        with self.assertRaisesRegex(SystemExit, "exactly one passing"):
            self.exercise(skipped=True)


if __name__ == "__main__":
    unittest.main()
