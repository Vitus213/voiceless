"""Check the first frame and subsequent FIFO updates without starting Eww."""
import ast
import unittest
from pathlib import Path


class OverlayMaterials(unittest.TestCase):
    def test_stream_frames(self):
        root = Path(__file__).parent
        source = ast.parse((root / 'voiceless-overlay.py').read_text())
        colors = next(ast.literal_eval(node.value) for node in source.body
                      if isinstance(node, ast.Assign)
                      and getattr(node.targets[0], 'id', '') == 'STATE_COLORS')
        initial = (root / 'eww.yuck').read_text()
        for color in colors['live']:
            self.assertIn(color, initial)
            self.assertIn(color, (root / 'voiceless-overlay-listen.sh').read_text())
        self.assertEqual(colors['live'][1], '#c4b5fd')
        self.assertEqual(len({border for _, border in colors.values()}), 4)
        self.assertIn('#131320', (root / 'eww.scss').read_text())


class OverlayLayout(unittest.TestCase):
    root = Path(__file__).parent

    def setUp(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location('overlay', self.root / 'voiceless-overlay.py')
        self.overlay = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.overlay)

    def test_compact_geometry(self):
        css = (self.root / 'eww.scss').read_text()
        for prop in ('border-radius: 12px', 'min-height: 32px', 'padding: 0 12px', 'font-size: 14px'):
            self.assertIn(prop, css)
        widget = (self.root / 'eww.yuck').read_text()
        self.assertIn(':width "336px" :height "34px" :anchor "bottom center"', widget)
        self.assertIn(':hexpand true', widget)
        self.assertIn(':truncate-left true', widget)
        for name in ('eww.yuck', 'voiceless-overlay-listen.sh'):
            self.assertIn(r'\"width\":116', (self.root / name).read_text())

    def test_status_and_transcript_fit(self):
        o = self.overlay
        for source in ('defaults', 'installed'):
            with self.subTest(source=source):
                if source == 'installed':
                    o.load_conf()
                for text in (o.LISTENING, '整理中···', 'Cancelled', 'Done'):
                    self.assertEqual(o.pill_width(text), 116)
                self.assertEqual(o.visible('abc\r\n中文\t测试'), 'abc 中文 测试')
                self.assertEqual(o.visible('全文' * 30 + '末尾'), '全文' * 9 + '末尾')
                self.assertLess(o.pill_width('a' * 20), o.pill_width('字' * 20))
                self.assertGreaterEqual(o.pill_width('字' * 20), 14 * 20 + 26)
                self.assertEqual(o.pill_width('字' * 60), 336)

    def test_saved_scheme_applies_to_start_and_updates(self):
        import json
        from tempfile import TemporaryDirectory
        from unittest.mock import patch

        o = self.overlay
        session = {'runtime': None, 'pill': o.CLOSED}
        colors = set()
        with TemporaryDirectory() as tmp, patch.object(o, 'eww'), patch.dict(o.os.environ, XDG_CONFIG_HOME=tmp):
            prefs = Path(tmp) / 'voiceless-ui' / 'display.json'
            prefs.parent.mkdir()
            o.FRESH = Path(tmp) / 'fresh'
            for scheme in ('default', 'anthracite', 'cyberpunk', 'lagoon', 'amber'):
                for light in (False, True):
                    prefs.write_text(json.dumps({'scheme': scheme, 'light': light}))
                    o.handle({'type': 'state', 'state': 'recording'}, session)
                    first = json.loads(o.FRESH.read_text())
                    self.assertEqual(first, o.frame_data('live', o.LISTENING, 116))
                    colors.add(first['pillbg'])
                    borders = set()
                    for state in ('live', 'final', 'processing', 'idle'):
                        frame = o.frame_data(state, '测试', 116)
                        self.assertEqual(first['pillfg'], frame['pillfg'])
                        borders.add(frame['pillborder'])
                    self.assertEqual(len(borders), 4)
            self.assertEqual(len(colors), 10)
            for invalid in ('', '[]', '{"scheme":[]}', '{"scheme":"bad"}'):
                prefs.write_text(invalid)
                o.handle({'type': 'state', 'state': 'recording'}, session)
                self.assertEqual(json.loads(o.FRESH.read_text())['pillborder'], '#c4b5fd')

    def test_processing_and_close_events(self):
        o = self.overlay
        session = {'pill': o.LIVE, 'runtime': None, 'last_frame': 0}
        o.current_mode = 'prompt-optimize'
        o.handle({'type': 'transcript', 'transcript': {'is_final': True,
                  'authoritative_text': '第一行\n第二行'}}, session)
        self.assertEqual(o.pending.get_nowait(), ('processing', '整理中', 116))
        o.handle({'type': 'finalized'}, session)
        self.assertEqual(o.pending.get_nowait(), ('final', '第一行 第二行', 125))
        o.handle({'type': 'cancelled'}, session)
        self.assertEqual(o.pending.get_nowait(), ('final', 'Cancelled', 116))
        o.handle({'type': 'error', 'message': 'x' * 100 + '失败'}, session)
        self.assertEqual(o.pending.get_nowait()[:2], ('final', 'x' * 18 + '失败'))
        o.handle({'type': 'state', 'state': 'idle'}, session)
        self.assertEqual(session['pill'], o.CLOSING)
