"""Offline checks for the editor host's bounded, redacted stage summary."""
from contextlib import redirect_stdout
import io
import json
import unittest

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


if __name__ == "__main__":
    unittest.main()
