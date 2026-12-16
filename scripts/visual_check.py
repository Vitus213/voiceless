"""Serial visual acceptance with one immutable directory per run."""

import html
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import quote

MIN_IMAGES = {"gpui": 9, "web": 16, "tauri": 5, "eww": 9}
SUITES = {
    "gpui": ["bash", "scripts/visual-gpui.sh"],
    "web": ["bash", "scripts/visual-web.sh"],
    "tauri": ["bash", "scripts/visual-tauri.sh"],
    "eww": ["bash", "contrib/eww-overlay/visual-check.sh"],
}


def prepare(out):
    if out.is_symlink() or (out.exists() and (not out.is_dir() or any(out.iterdir()))):
        raise ValueError(
            f"Refusing to reuse nonempty output directory or symlink {out}"
        )
    out.mkdir(parents=True, exist_ok=True)
    return out.resolve()


def validate_png(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected a local PNG file at {path}")
    result = subprocess.run(
        [
            "magick",
            "-regard-warnings",
            path,
            "-alpha",
            "remove",
            "-format",
            "%m %w %h %k",
            "info:",
        ],
        check=False,
        capture_output=True,
        text=True,
        timeout=30,
    )
    fields = result.stdout.split()
    if (
        result.returncode
        or len(fields) != 4
        or fields[0] != "PNG"
        or min(map(int, fields[1:3])) < 16
        or int(fields[3]) < 8
    ):
        raise ValueError(
            f"Blank or invalid PNG {path.name} {result.stdout} {result.stderr[:300]}"
        )


def publish(out, checks):
    ok = all(item["ok"] for item in checks)
    title = "Voiceless visual acceptance — " + ("PASS" if ok else "FAIL")
    document = [
        '<!doctype html><meta charset="utf-8"><title>' + title + "</title>",
        (
            "<style>body{font:16px system-ui;max-width:1050px;margin:auto;padding:24px}"
            "img{max-width:100%;max-height:230px}figure{display:inline-block;margin:8px}"
            "pre{white-space:pre-wrap;overflow-wrap:anywhere}a{color:#175680}</style>"
        ),
        f"<h1>{title}</h1>",
    ]
    markdown = [f"# {title}\n"]
    for item in checks:
        heading = item["name"] + (" PASS" if item["ok"] else " FAIL")
        document.append(f"<h2>{heading}</h2><p>{html.escape(item['detail'])}</p>")
        markdown.append(f"## {heading}\n\n{item['detail']}\n")
        for label in ["log", "report"]:
            link = item[label]
            if link:
                document.append(f'<a href="{link}">{label}</a> ')
                markdown.append(f"[{label}]({link})\n")
        if item["report"]:
            text = (out / item["report"]).read_text(errors="replace")
            document.append(f"<pre>{html.escape(text)}</pre>")
        document.append("<div>")
        for file in item["images"]:
            src = quote(file)
            document.append(
                f'<figure><a href="{src}"><img src="{src}" alt="{src}"></a>'
                f"<figcaption>{html.escape(file)}</figcaption></figure>"
            )
            markdown.append(f"[{file}]({src})\n")
        document.append("</div>")
    (out / "index.html").write_text("\n".join(document))
    (out / "report.md").write_text("\n".join(markdown))
    (out / "result.json").write_text(
        json.dumps({"ok": ok, "checks": checks}, indent=2, ensure_ascii=False)
    )
    return ok


def collect(out, suites):
    checks = []
    for name, args in suites.items():
        print(f"Running {name} in {out}", flush=True)
        folder = out / name
        folder.mkdir()
        started = folder.stat().st_mtime_ns
        log = out / f"{name}.log"
        report = folder / "report.md"
        errors = []
        with log.open("w") as stream:
            try:
                process = subprocess.run(
                    args + [str(folder)],
                    check=False,
                    stdout=stream,
                    stderr=subprocess.STDOUT,
                )
                if process.returncode:
                    errors.append(f"exit {process.returncode}, see {log.name}")
            except OSError as exc:
                errors.append(str(exc))
        files = sorted(folder.glob("*.png"))
        required = MIN_IMAGES.get(name, 1)
        if len(files) < required:
            errors.append(f"expected at least {required} captures, got {len(files)}")
        for file in files:
            try:
                validate_png(file)
                if file.stat().st_mtime_ns < started:
                    raise ValueError(f"stale capture {file.name}")
            except (ValueError, OSError, subprocess.SubprocessError) as exc:
                errors.append(str(exc))
        has_report = (
            report.is_file()
            and not report.is_symlink()
            and report.read_text(errors="replace").strip()
        )
        if not has_report:
            errors.append("missing report.md")
        detail = ", ".join(errors) if errors else f"{len(files)} captures verified"
        print(f"{name} {detail}", flush=True)
        checks.append(
            {
                "name": name,
                "ok": not errors,
                "detail": detail,
                "images": [
                    str(file.relative_to(out))
                    for file in files
                    if not file.is_symlink()
                ],
                "report": str(report.relative_to(out)) if has_report else None,
                "log": log.name,
            }
        )
    return publish(out, checks)


if __name__ == "__main__":
    os.umask(0o077)
    if len(sys.argv) > 1 and sys.argv[1]:
        output = Path(sys.argv[1])
    else:
        parent = Path("target/visual-check")
        parent.mkdir(parents=True, exist_ok=True)
        output = Path(tempfile.mkdtemp(dir=parent, prefix="run-"))
    try:
        output = prepare(output)
    except (OSError, ValueError) as exc:
        sys.exit(str(exc))
    success = collect(output, SUITES)
    print((output / "index.html").as_uri())
    sys.exit(0 if success else 1)
