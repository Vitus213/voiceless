"""Regression tests for screenshot acceptance, with no display or application."""
import unittest
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from visual_console import check_frame, check_web


class ConsoleEvidence(unittest.TestCase):
    def test_uniform_frame_is_not_an_overview(self):
        with self.assertRaisesRegex(ValueError, 'content'):
            check_frame(bytes([35]) * (1220 * 800), 1220, 800)

    def test_unselected_overview(self):
        pixels = bytearray([35]) * (1220 * 800)
        pixels[1220 * 200:1220 * 240] = bytes([230]) * (40 * 1220)
        with self.assertRaisesRegex(ValueError, 'overview'):
            check_frame(pixels, 1220, 800, overview=True)

    def test_wrong_theme(self):
        with self.assertRaisesRegex(ValueError, 'light'):
            check_frame(bytes([35]) * (1220 * 800), 1220, 800, light=True)

    def test_shifted_dialog(self):
        for x in (678, 692):
            pixels = bytearray([17]) * (1220 * 800)
            for y in range(62, 422):
                pixels[y * 1220 + x:y * 1220 + x + 336] = bytes([77]) * 336
            pixels[1220 * 120 + 730:1220 * 120 + 840] = bytes([255]) * 110
            for y in range(130, 170):
                pixels[y * 1220 + 745:y * 1220 + 900] = bytes([255]) * 155
            if x == 678:
                check_frame(pixels, 1220, 800, menu=True)
            else:
                with self.assertRaisesRegex(ValueError, '336'):
                    check_frame(pixels, 1220, 800, menu=True)

    def test_missing_browser_evidence(self):
        with TemporaryDirectory() as root:
            stats = dict(expected=8, skipped=1, unexpected=0, flaky=0)
            report = Path(root) / 'tests.json'
            report.write_text(json.dumps({'stats': stats}))
            with self.assertRaisesRegex(ValueError, 'unsuccessful'):
                check_web(Path(root))
            stats['skipped'] = 0
            report.write_text(json.dumps({'stats': stats}))
            with self.assertRaisesRegex(FileNotFoundError, 'overview-1220'):
                check_web(Path(root))

    def test_scripts_refuse_stale_evidence(self):
        with TemporaryDirectory() as root:
            image = Path(root) / 'overview.png'
            image.write_bytes(b'prior')
            for suite in ('tauri', 'web'):
                result = subprocess.run(['bash', f'scripts/visual-{suite}.sh', root],
                                        cwd=Path(__file__).resolve().parents[1],
                                        capture_output=True, timeout=5)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b'empty directory', result.stderr)
                self.assertEqual(image.read_bytes(), b'prior')


if __name__ == '__main__':
    unittest.main()
