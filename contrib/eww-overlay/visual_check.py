"""Exercise the real overlay watcher and Eww on a private Wayland output."""
import json
import os
import subprocess
import time
from pathlib import Path

LIVE = (196, 181, 253)
FINAL = (135, 227, 202)
# Width and composited border RGB, independent of the watcher's frame data.
EXPECTED = {
    'listen': (116, LIVE), 'chinese': (326, LIVE), 'wide': (320, LIVE),
    'final': (206, FINAL), 'cancel': (116, FINAL), 'error': (206, FINAL),
    'processing': (116, (216, 181, 97)), 'done': (116, FINAL),
    'lagoon-light': (116, (2, 96, 117)),
}


def check_pixels(state, bounds, rgb, listening=None):
    w, h, x, y = bounds
    width, border = EXPECTED[state]
    if (w, h, x, y) != (width, 34, (1220 - width) // 2, 738) or len(rgb) != w*h*3:
        raise ValueError(f'geometry {bounds}, expected centered {width}×34, bottom 28')
    top = tuple(rgb[3*(w//2):3*(w//2)+3])
    if any(abs(a-b) > 6 for a, b in zip(top, border, strict=True)):
        raise ValueError(f'{bounds} border {top}, expected {border}')
    light = state == 'lagoon-light'
    bg = rgb[3*(3*w+w//2)+1]
    if abs(bg - (227 if light else 35)) > 18:
        raise ValueError(f'{bounds} background green {bg}')
    # Exclude the rim and sample glyphs by contrast against the fill.
    mask = {j*w+i for j in range(4, h-4) for i in range(4, w-4)
           if abs(rgb[3*(j*w+i)+1] - bg) > 110}
    if state == 'processing' and listening is not None and len(mask ^ listening) < 100:
        raise ValueError('unchanged listening text during processing')
    ink = [pos % w for pos in mask]
    if len(ink) < 70 or max(ink)-min(ink) < max(28, w-85) or min(ink) < 10 or max(ink) >= w-10:
        raise ValueError(f'{bounds} ink missing, too narrow or clipped ({len(ink)} pixels)')
    summary = f'{w}×{h} +{x}+{y}, border {top}, ink {len(ink)} px, span {max(ink)-min(ink)+1} px'
    return summary, mask


def measure(state, path, listening):
    subprocess.run(['grim', str(path)], check=True)
    size = subprocess.check_output(['magick', str(path), '-format', '%w %h ', '-write', 'info:',
                                    '-trim', '-format', '%w %h %X %Y', 'info:'])
    sw, sh, *bounds = map(int, size.split())
    if (sw, sh) != (1220, 800):
        raise ValueError(f'unexpected output {sw}×{sh}')
    rgb = subprocess.check_output(['magick', str(path), '-trim', '-depth', '8', 'rgb:-'])
    return check_pixels(state, tuple(bounds), rgb, listening)


def run(stream, report):
    def send(**event):
        print(json.dumps(event), file=stream, flush=True)

    listening = None

    def capture(state, /, **event):
        send(**event)
        path = report.parent / f'{state}.png'
        deadline = time.monotonic() + 4
        while True:
            try:
                result, mask = measure(state, path, listening)
                break
            except ValueError as error:
                if time.monotonic() >= deadline:
                    raise ValueError(f'[{state}]({path.name}) {error}') from error
        with report.open('a') as log:
            print(f'- PASS [{state}]({path.name}) {result}', file=log)
        return mask

    def transcript(text, final=False):
        return {'type': 'transcript', 'transcript': {'authoritative_text': text, 'is_final': final}}

    recording = {'type': 'state', 'state': 'recording'}
    listening = capture('listen', **recording)
    capture('chinese', **transcript('这是一段较长的中文识别文字测试确保最后二十个汉字都能够完整显示'))
    capture('wide', **transcript('W'*19 + 'X'))
    capture('final', **transcript('Voiceless 语音识别完成', True))
    capture('cancel', type='cancelled')
    capture('error', type='error', message='Error:\nrecording failed')
    send(**recording, mode='prompt-optimize')
    capture('processing', **transcript('中文整理', True))
    capture('done', type='finalized')
    prefs = Path.home() / '.config/voiceless-ui/display.json'
    prefs.write_text(json.dumps({'scheme': 'lagoon', 'light': True}))
    capture('lagoon-light', **recording)


def main():
    report = Path(os.environ['CHECK_OUTPUT']) / 'report.md'
    config = Path(os.environ['EWW_CONFIG'])
    eww = ['eww', '--config', str(config)]
    report.write_text('# Eww Wayland · 1220×800\n\nSynthetic watch events, bottom center, 28 px.\n\n')
    try:
        subprocess.run([*eww, 'daemon', '--force-wayland'], check=True)
        with subprocess.Popen(['python3', str(config / 'voiceless-overlay.py')],
                              stdin=subprocess.PIPE, text=True) as watcher:
            try:
                run(watcher.stdin, report)
            finally:
                watcher.terminate()
        Path.home().joinpath('passed').touch()
    except Exception as error:
        with report.open('a') as log:
            print(f'- FAIL {error} · [log](eww.log)', file=log)
        raise
    finally:
        subprocess.run([*eww, 'kill'], check=False)
        subprocess.run(['swaymsg', '-q', 'exit'], check=False)


if __name__ == '__main__':
    main()
