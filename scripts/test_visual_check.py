import tempfile
import unittest
from pathlib import Path
from subprocess import run

import visual_check as check
import visual_gpui as gpui


class VisualChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_reject_previous_run(self):
        (self.root / "old.png").touch()
        with self.assertRaises(ValueError):
            check.prepare(self.root)

    def test_bad_suite_keeps_evidence_and_runs_next(self):
        suites = {"bad": ["bash", "-c", "echo broken; exit 3"], "empty": ["true"]}
        self.assertFalse(check.collect(self.root, suites))
        self.assertIn("broken", (self.root / "bad.log").read_text())
        self.assertIn("empty", (self.root / "index.html").read_text())
        self.assertIn("FAIL", (self.root / "report.md").read_text())

    def test_copied_old_captures_are_not_accepted(self):
        stale = [
            "bash",
            "-c",
            'echo ok > "$0/report.md"; magick -size 80x80 gradient: "$0/old.png"; touch -t 200101010100 "$0/old.png"',
        ]
        self.assertFalse(check.collect(self.root, {"old": stale}))
        self.assertIn("stale", (self.root / "report.md").read_text())

    def test_empty_and_corrupt_images(self):
        path = self.root / "blank.png"
        for data in (b"", b"not png"):
            path.write_bytes(data)
            with self.assertRaises(ValueError):
                check.validate_png(path)
        run(["magick", "-size", "1220x800", "xc:black", str(path)], check=True)
        with self.assertRaises(ValueError):
            check.validate_png(path)

    def test_geometry_rejects_missing_rail_and_shifted_popup(self):
        self.assertEqual(gpui.geometry(1220, 800), (100, 72))
        with self.assertRaises(ValueError):
            gpui.geometry(1180, 780)
        for bounds in [(708, 62, 336, 360), (720, 62, 320, 360)]:
            with self.assertRaises(ValueError):
                gpui.verify_popup(bounds, 888)
        gpui.verify_popup((720, 62, 336, 360), 888)
        with self.assertRaises(ValueError):
            gpui.verify_overview(bytes(1220 * 800 * 3), 1220, 800)

    def test_partial_capture_is_a_failure_even_if_script_exits_zero(self):
        partial = [
            "bash",
            "-c",
            'echo ok > "$0/report.md"; magick -size 80x80 gradient: "$0/overview.png"',
        ]
        self.assertFalse(check.collect(self.root, {"gpui": partial}))


if __name__ == "__main__":
    unittest.main()
