"""Check actual Chromium and WebKitGTK pixels independently of DOM geometry."""
from contextlib import ExitStack, contextmanager
import json
import os
from selectors import DefaultSelector, EVENT_READ
from pathlib import Path
import subprocess as sp
import sys
import time


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def check_frame(red, width, height, *, light=False, menu=False, overview=False):
    # All ten palettes have contrasting text on the red channel. Count strong
    # foreground pixels rather than matching platform-specific font outlines.
    if menu:
        x, y = {1220: (678, 62), 860: (440, 62), 390: (38, 81)}[width]
        require(red[0] < 25, f'backdrop not dimmed ({red[0]})')
        edges = [red[row * width + col] for row in range(y + 24, y + 336) for col in (x, x + 335)]
        edges += [red[row * width + col] for col in range(x + 24, x + 312) for row in (y, y + 359)]
        require(sum(v > 60 for v in edges) > len(edges) * .95, f'missing 336×360 border at ({x}, {y})')
        outside = [red[row * width + col] for row in range(y + 24, y + 336) for col in (x - 1, x + 336)]
        outside += [red[row * width + col] for col in range(x + 24, x + 312) for row in (y - 1, y + 360)]
        require(sum(v < 40 for v in outside) > len(outside) * .9, 'expected 336×360 outside backdrop')
        region = (x, y, x + 336, y + 360)
        label = f'336×360 @ ({x}, {y}), dimmed backdrop'
    else:
        label = 'light' if light else 'dark'
        require(red[0] > 175 if light else red[0] < 70, f'expected {label}, red={red[0]}')
        region = (105 if width > 720 else 12, 78, width - 16, height - 70)
    left, top, right, bottom = region
    table = bytes(int(v < 100 if light else v > 140) for v in range(256))
    ink = red.translate(table)
    count = sum(ink[row * width + left:row * width + right].count(1) for row in range(top, bottom))
    require(count > 1000, f'insufficient content ({count} pixels)')
    if not menu and width > 720:
        rail = sum(ink[row * width + 20:row * width + 84].count(1) for row in range(90, height - 26))
        require(rail > 300, f'missing navigation ({rail} pixels)')
        label += f', rail {rail} px'
    if overview:
        accent = 99 if light else 196
        require(abs(red[118 * width + 24] - accent) < 5, 'expected selected overview in the navigation rail')
        label += ', overview selected'
    return f'{label}, content {count} px'


def check_image(path, width, height, **options):
    if not path.is_file():
        raise FileNotFoundError(path)
    data = sp.check_output(['magick', path, '-channel', 'R', '-separate', '+channel', '-depth', '8', 'pgm:-'])
    magic, dimensions, depth, red = data.split(b'\n', 3)
    require((magic, dimensions, depth, len(red)) == (b'P5', f'{width} {height}'.encode(), b'255', width * height),
            f'{path.name} expected {width}×{height}, got {dimensions!r}')
    result = check_frame(red, width, height, **options)
    with (path.parent / 'report.md').open('a') as report:
        print(f'- [{path.name}]({path.name}) · {width}×{height} · {result}', file=report)
    return red[0]


def check_web(out):
    stats = json.loads((out / "tests.json").read_text())["stats"]
    require(stats["expected"] >= 8 and not any(stats[key] for key in ("unexpected", "skipped", "flaky")),
            f"missing or unsuccessful browser tests: {stats}")
    for width, height in [(1220, 800), (860, 560), (390, 844)]:
        check_image(out / f'overview-{width}.png', width, height)
        check_image(out / f'menu-{width}.png', width, height, menu=True)
    for mode in ('light', 'dark'):
        samples = {check_image(out / f'{scheme}-{mode}.png', 1220, 800, light=mode == 'light')
                   for scheme in ('default', 'anthracite', 'lagoon', 'amber', 'cyberpunk')}
        require(len(samples) == 5, f'expected five distinct {mode} palettes, got {samples}')
    with (out / 'report.md').open('a') as report:
        print('\n13 routes · Chinese / English · focus and outside click · 5 persisted schemes × 2 modes', file=report)


@contextmanager
def launch(*command, **kwargs):
    with sp.Popen(command, **kwargs) as process:
        try:
            yield process
        finally:
            process.terminate()
            try:
                process.wait(timeout=4)
            except sp.TimeoutExpired:
                process.kill()


def check_tauri(out):
    require(os.environ.get('XDG_RUNTIME_DIR') == str(Path.home()) and os.environ.get('ALSA_CONFIG_PATH') == '/dev/null',
            'use scripts/visual-tauri.sh to start an isolated session')
    config = Path.home() / 'config.toml'
    with config.open('x') as stream:
        stream.write('[console]\nport = 0\n[audio]\npause_media = false\n')
    with ExitStack() as stack:
        server = stack.enter_context(launch('rust/target/debug/voiceless', '--config', config,
                                            'daemon', '--no-inject', stdout=sp.PIPE))
        # Wait for this daemon to advertise its ephemeral console before Tauri
        # can try to start another daemon via the desktop session.
        with DefaultSelector() as selector:
            selector.register(server.stdout, EVENT_READ)
            deadline = time.monotonic() + 20
            startup = b''
            while b'Voiceless console: http://127.0.0.1:' not in startup:
                require(selector.select(max(0, deadline - time.monotonic())), f'daemon timeout: {startup!r}')
                chunk = os.read(server.stdout.fileno(), 4096)
                require(chunk, f'daemon exited: {startup!r}')
                startup += chunk
        stack.enter_context(launch('desktop/target/debug/voiceless-desktop'))

        def xdo(*args):
            return sp.check_output(['xdotool', *args], text=True, timeout=30).strip()

        window = xdo('search', '--sync', '--onlyvisible', '--name', '^Voiceless$').splitlines()[0]
        hints = sp.check_output(['xprop', '-id', window, 'WM_NORMAL_HINTS'], text=True)
        xdo('windowfocus', window)

        def capture(name, width=1220, height=800, **options):
            path = out / f'{name}.png'
            deadline = time.monotonic() + 15
            while True:
                # The window is mapped before WebKit paints. Keep the last frame
                # if a required state never appears, including startup errors.
                sp.run(['magick', 'import', '-window', window, path], check=True, timeout=10)
                try:
                    check_image(path, width, height, **options)
                    return
                except ValueError as exc:
                    if time.monotonic() >= deadline:
                        raise ValueError(f'{name}: {exc}') from exc

        capture('startup')
        xdo('mousemove', '--window', window, '48', '110', 'click', '1')
        xdo('mousemove', '--window', window, '950', '120')
        capture('overview', overview=True)
        require('minimum size: 860 by 560' in hints, f'minimum size mismatch: {hints}')
        xdo('key', 'ctrl+k')
        capture('menu', menu=True)
        xdo('mousemove', '--window', window, '961', '213', 'click', '1')
        xdo('key', 'Escape')
        capture('light', light=True, overview=True)
        xdo('windowsize', '--sync', window, '860', '560')
        capture('small', 860, 560, light=True, overview=True)
        with (out / 'report.md').open('a') as report:
            print('\nXvfb 96 DPI · WM minimum 860×560 · Overview → Ctrl+K → Light → Escape → resize', file=report)


def main():
    suite, folder = sys.argv[1:]
    out = Path(folder)
    try:
        if suite == 'web':
            check_web(out)
        elif suite == 'tauri':
            check_tauri(out)
        else:
            raise ValueError(suite)
    except Exception as exc:
        with (out / 'report.md').open('a') as report:
            print(f'\n**FAIL** {exc}', file=report)
        raise


if __name__ == '__main__':
    main()
