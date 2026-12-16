"""Negative contracts for the isolated Eww screenshot suite."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from visual_check import check_pixels


class VisualCheck(unittest.TestCase):
    def setUp(self):
        self.bounds = (116, 34, 552, 738)
        self.pixels = [bytes.fromhex('242333')] * (116 * 34)
        self.pixels[:116] = [bytes.fromhex('c4b5fd')] * 116
        for y in range(12, 22):
            self.pixels[y*116+38:y*116+78] = [bytes.fromhex('f6f3ff')] * 40

    def check(self, bounds=None, state='listen'):
        return check_pixels(state, bounds or self.bounds, b''.join(self.pixels))

    def test_geometry(self):
        self.check()
        for bounds in [(0, 0, 0, 0), (116, 34, 552, 766), (116, 34, 560, 738), (116, 60, 552, 712)]:
            with self.subTest(bounds=bounds), self.assertRaisesRegex(ValueError, 'geometry'):
                self.check(bounds)

    def test_wrong_state(self):
        with self.assertRaisesRegex(ValueError, 'border'):
            self.check(state='processing')
        with self.assertRaises(ValueError):
            self.check(state='lagoon-light')

    def test_processing_requires_new_text(self):
        _, listening = self.check()
        self.pixels[:116] = [bytes.fromhex('d8b561')] * 116
        with self.assertRaisesRegex(ValueError, 'unchanged'):
            check_pixels('processing', self.bounds, b''.join(self.pixels), listening)

    def test_missing_text(self):
        self.pixels[116:] = [self.pixels[116]] * (116 * 33)
        with self.assertRaisesRegex(ValueError, 'ink'):
            self.check()

    def test_no_session_service_activation(self):
        script = Path(__file__).with_name('visual-check.sh').read_text()
        self.assertIn('dbus-run-session --config-file=frontend/e2e/fixtures/session.conf --', script)
        self.assertIn('GIO_USE_VFS=local', script)

    def test_stale(self):
        with tempfile.TemporaryDirectory() as out:
            old = Path(out) / 'listen.png'
            old.write_bytes(b'stale')
            script = Path(__file__).with_name('visual-check.sh')
            result = subprocess.run([script, out], check=False, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b'empty', result.stderr)
            self.assertEqual(old.read_bytes(), b'stale')
