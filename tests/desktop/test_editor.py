"""Offline checks for the editor host and its redacted stage summary."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import plistlib
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

import editor_ime

from editor import STAGES, report


class ReportTests(unittest.TestCase):
    def summarize(self, observed, status=0, fim=False):
        out = io.StringIO()
        with redirect_stdout(out):
            ok = report(observed, status, 0, fim)
        self.assertNotIn("private", out.getvalue())
        return ok, json.loads(out.getvalue())

    def setUp(self):
        self.stages = STAGES + ["symbols-ready", "symbols", "revised-ready", "revised",
                                "word-revised-ready", "word-revised", "race-ready", "race",
                                "history-ready", "history"]

    def test_exact(self):
        self.assertTrue(self.summarize(self.stages)[0])
        self.assertTrue(self.summarize(STAGES + ["continued-ready", "continued"], fim=True)[0])
        self.assertFalse(self.summarize(self.stages, 1)[0])
        self.assertFalse(self.summarize(self.stages + ["private"])[0])

    def test_mixed(self):
        self.stages[12] = self.stages[14] = "failed-suffix-stale"
        for status in [0, 1, None]:
            ok, out = self.summarize(self.stages, status)
            self.assertFalse(ok)
            self.assertEqual(out["editor_stages_passed"], 17)
            self.assertEqual(out["failed_stages"], {"revised": "suffix-stale", "word-revised": "suffix-stale"})
            self.assertEqual(out["unassessed"], 0)
            self.assertEqual(out["failure"], "timeout" if status is None else "suffix-stale")

    def test_abort(self):
        ok, out = self.summarize(self.stages[:12] + ["failed-focus"], 1)
        self.assertFalse(ok)
        self.assertEqual(out["failed_stages"], {"revised": "focus"})
        self.assertEqual(out["unassessed"], 6)

    def test_invalid(self):
        ok, out = self.summarize(self.stages[:12] + ["failed-private"] + self.stages[13:])
        self.assertFalse(ok)
        self.assertEqual(out["failure"], "incomplete")
        self.assertEqual(out["unassessed"], 7)


class EditorPreparationTests(unittest.TestCase):
    def test_build_overlaps_staging_but_never_launches_before_both_succeed(self):
        expected = {None: "launch", "build": "build", "ditto": "Cursor staging.",
                    "codesign": "App signature.", "xcrun": "Cursor registration."}
        for failure, message in expected.items():
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as tmp:
                work = Path(tmp)
                cursor = work / "original" / "Cursor.app"
                staged = work / "staged" / "Cursor.app"
                app = staged / "Contents"
                binary = app / "MacOS" / "Cursor"
                stage = threading.Barrier(2, timeout=5)
                built = threading.Event()
                actions = []

                def build(command, action, timeout):
                    self.assertEqual(action, "build-for-testing")
                    stage.wait()
                    if failure == "build":
                        raise SystemExit("build")
                    built.set()

                def prepare(command, **kwargs):
                    action = command[0]
                    actions.append(action)
                    if action == "ditto":
                        stage.wait()
                        self.assertEqual(command[1:], [cursor, staged])
                        binary.parent.mkdir(parents=True)
                        binary.touch()
                        (app / "Info.plist").write_bytes(plistlib.dumps({
                            "CFBundleIdentifier": editor_ime.CURSOR, "CFBundleExecutable": "Cursor"}))
                    else:
                        self.assertIn(action, ("codesign", "xcrun"))
                        self.assertEqual(command[-1], staged)
                    return subprocess.CompletedProcess(command, int(action == failure))

                def launch(command, **kwargs):
                    self.assertIsNone(failure)
                    self.assertTrue(built.is_set())
                    self.assertEqual(actions, ["ditto", "codesign", "xcrun"])
                    self.assertEqual(command[0], str(binary))
                    raise SystemExit("launch")

                with patch.object(editor_ime, "run_xcode", build), patch.object(subprocess, "run", prepare), \
                     patch.object(subprocess, "Popen", launch), self.assertRaises(SystemExit) as result:
                    with redirect_stdout(io.StringIO()):
                        editor_ime.trial(work, True, cursor, staged)
                self.assertTrue(str(result.exception).endswith(message))
                if failure in actions:
                    self.assertEqual(actions[-1], failure)


if __name__ == "__main__":
    unittest.main()
