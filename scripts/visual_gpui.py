"""Drive real GPUI windows on the private X server created by visual-gpui.sh."""

import json
import os
import subprocess
import sys
import tempfile
from contextlib import contextmanager
from pathlib import Path


def command(*args):
    return subprocess.check_output(args, timeout=18)


def geometry(w, h):
    if (w, h) not in ((1220, 800), (860, 560)):
        raise ValueError(f"unexpected window {w}×{h}")
    return 100, 72


def red(data, width, x, y):
    return data[(y * width + x) * 3]


def verify_overview(data, w, h):
    x, y = geometry(w, h)
    # Sample thin borders away from text and rounded corners.
    for a, b, dx, dy in [
        (16, 242, 1, 0),
        (87, 242, -1, 0),
        (x, 100, 1, 0),
        (130, y, 0, 1),
        (130, y + 79, 0, -1),
    ]:
        if red(data, w, a, b) - red(data, w, a + dx, b + dy) < 13:
            raise ValueError(f"missing rail/card edge at ({a},{b})")
    for a, b, width, height in [
        (23, 88, 58, 56),
        (115, 84, 145, 55),
        (w - 380, 21, 110, 28),
    ]:
        ink = sum(
            red(data, w, i, j) > 110
            for i in range(a, a + width)
            for j in range(b, b + height)
        )
        if ink < 30:
            raise ValueError(f"missing content at ({a},{b}), ink={ink}")


def verify_popup(bounds, center):
    if bounds != (center - 168, 62, 336, 360):
        raise ValueError(f"popup {bounds}, expected 336×360 under x={center} at y=62")


def popup(data, w, center):
    # Detect the first bright border from each side within the dimmed backdrop.
    def edge(start, stop, step, value):
        for pos in range(start, stop, step):
            if value(pos) >= 68 and value(pos + step) < 62:
                return pos
        raise ValueError(f"missing popup edge between {start} and {stop}")

    row = lambda x: red(data, w, x, 242)
    column = lambda y: red(data, w, center, y)
    left = edge(center - 182, center - 145, 1, row)
    right = edge(center + 182, center + 145, -1, row)
    top = edge(54, 85, 1, column)
    bottom = edge(445, 399, -1, column)
    bounds = left, top, right - left + 1, bottom - top + 1
    verify_popup(bounds, center)
    return f"{bounds[2]}×{bounds[3]} at ({left},{top})"


@contextmanager
def window(home):
    env = dict(
        os.environ,
        HOME=str(home),
        XDG_SESSION_TYPE="x11",
        PULSE_SERVER="unix:/nonexistent",
        PIPEWIRE_REMOTE="visual-check-no-audio",
        ALSA_CONFIG_PATH="/dev/null",
        PIPEWIRE_RUNTIME_DIR=str(home),
    )
    for key in [
        "WAYLAND_DISPLAY",
        "DBUS_STARTER_ADDRESS",
        "XDG_STATE_HOME",
        "VOICELESS_CONFIG",
    ]:
        env.pop(key, None)
    for key in ["CONFIG", "DATA", "CACHE", "STATE", "RUNTIME"]:
        folder = home / key.lower()
        folder.mkdir(mode=0o700, exist_ok=True)
        env["XDG_" + key + ("_DIR" if key == "RUNTIME" else "_HOME")] = str(folder)
    config = home / "config/voiceless"
    config.mkdir(exist_ok=True)
    (config / "config.toml").write_text("[console]\nenabled = false\n")
    app = subprocess.Popen(["voiceless-ui/target/debug/voiceless-ui"], env=env)
    try:
        wid = command(
            "xdotool", "search", "--sync", "--onlyvisible", "--name", "Voiceless"
        ).splitlines()[0]
        command("xdotool", "windowfocus", wid)
        yield wid
    finally:
        app.terminate()
        try:
            app.wait(timeout=5)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()


def capture(out, wid, name, w=1220, h=800):
    path = out / f"{name}.png"
    command("magick", "import", "-window", wid, "-pause", "3", path)
    actual = command("magick", "identify", "-format", "%wx%h", path).decode()
    if actual != f"{w}x{h}":
        raise ValueError(f"{name}: got {actual}, expected {w}x{h}")
    return command("magick", path, "-depth", "8", "rgb:-")


def check(out, home, report):
    with window(home) as wid:

        def click(x, y):
            command(
                "xdotool", "mousemove", "--window", wid, str(x), str(y), "click", "1"
            )

        verify_overview(capture(out, wid, "overview"), 1220, 800)
        print(
            "- [Startup](overview.png) 1220×800, rail 72, content (100,72), cards 80.",
            file=report,
        )
        command("xdotool", "key", "ctrl+k")
        print(
            "- [Search](search.png)",
            popup(capture(out, wid, "search"), 1220, 888),
            file=report,
        )
        command("xdotool", "key", "Escape")
        command("xdotool", "windowsize", "--sync", wid, "860", "560")
        verify_overview(capture(out, wid, "small", 860, 560), 860, 560)
        print(
            "- [Escape and resize](small.png) 860×560, rail and toolbar visible.",
            file=report,
        )
        click(528, 35)
        print(
            "- [Small search](small-search.png)",
            popup(capture(out, wid, "small-search", 860, 560), 860, 528),
            file=report,
        )
        click(50, 180)
        command("xdotool", "windowsize", "--sync", wid, "1220", "800")
        verify_overview(capture(out, wid, "restored"), 1220, 800)
        print(
            "- [Outside click and restore](restored.png) returned to overview.",
            file=report,
        )
        click(992, 35)
        print(
            "- [Display](display.png)",
            popup(capture(out, wid, "display"), 1220, 992),
            file=report,
        )
        click(1070, 175)
        capture(out, wid, "lagoon")
        click(990, 256)
        capture(out, wid, "light")
        prefs = json.loads((home / "config/voiceless-ui/display.json").read_text())
        if prefs.get("scheme") != "lagoon" or prefs.get("light") is not True:
            raise ValueError(f"incorrect display preferences {prefs}")
        print(
            "- Selected [Lagoon](lagoon.png) and [light](light.png), preferences saved.",
            file=report,
        )
    with window(home) as wid:
        data = capture(out, wid, "reopened")
        if not (185 < data[0] < 230 and data[2] > data[0] + 15 and data[1] > 220):
            raise ValueError(f"unexpected Lagoon light background {data[:3].hex()}")
        print(
            f"- [Restart](reopened.png) Lagoon light background #{data[:3].hex()}.",
            file=report,
        )


if __name__ == "__main__":
    if os.environ.get("VOICELESS_VISUAL_XVFB") != "1":
        sys.exit("Run through scripts/visual-gpui.sh on the private virtual display")
    destination = Path(sys.argv[1])
    with (
        tempfile.TemporaryDirectory() as folder,
        (destination / "report.md").open("w") as report,
    ):
        print("# GPUI on isolated Xvfb", file=report)
        try:
            check(destination, Path(folder), report)
        except Exception as error:
            print(f"FAIL {error}", file=report)
            raise
