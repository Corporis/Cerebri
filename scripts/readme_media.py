#!/usr/bin/env python3
"""Draws the pictures in README.md again, from the running service.

    python3 scripts/readme_media.py            # needs Pillow and Google Chrome

Makes sample files (a chart, a terminal, a whiteboard, a PDF, a note), starts
`cerebri` on a free port with a library and data folder in a temporary place,
adds them with `cerebri add` so that text is really read from them, and takes
each view with headless Chrome through a sign-in link that lands on it
(`#key=…&to=/view`). Your own library, data and browser profile are never
touched. Writes docs/media/.
"""

import json
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
MEDIA = ROOT / "docs" / "media"
CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
SANS = "/System/Library/Fonts/Supplemental/Arial.ttf"
MONO = "/System/Library/Fonts/Menlo.ttc"
SIZE = (1440, 900)


def font(path: str, size: int) -> ImageFont.FreeTypeFont:
    return ImageFont.truetype(path, size)


def chart(path: Path) -> None:
    image = Image.new("RGB", (1200, 760), "white")
    draw = ImageDraw.Draw(image)
    draw.text((60, 40), "Validation loss, run 14", font=font(SANS, 40), fill=(30, 34, 40))
    draw.line([(80, 140), (80, 680), (1140, 680)], fill=(180, 186, 196), width=3)
    points = [(80 + i * 53, 680 - 520 * (0.92 ** i) - 20 * ((i % 3) - 1)) for i in range(21)]
    draw.line(points, fill=(241, 123, 180), width=6, joint="curve")
    draw.text((900, 600), "epoch 20: 0.18", font=font(SANS, 30), fill=(90, 96, 110))
    image.save(path)


def terminal(path: Path) -> None:
    image = Image.new("RGB", (1200, 700), (24, 26, 31))
    draw = ImageDraw.Draw(image)
    lines = [
        "$ cargo test -p cerebri-core",
        "   Compiling cerebri-core v0.1.0",
        "    Finished test profile in 41.2s",
        "running 42 tests",
        "test search::finds_words_in_images ... ok",
        "test items::a_source_is_kept_as_it_came ... ok",
        "test result: ok. 42 passed; 0 failed",
    ]
    for i, line in enumerate(lines):
        colour = (126, 214, 145) if "ok" in line else (220, 224, 230)
        draw.text((48, 48 + i * 64), line, font=font(MONO, 34), fill=colour)
    image.save(path)


def whiteboard(path: Path) -> None:
    image = Image.new("RGB", (1200, 800), (248, 247, 242))
    draw = ImageDraw.Draw(image)
    draw.text((70, 60), "Group meeting, Thursday", font=font(SANS, 54), fill=(36, 72, 160))
    for i, line in enumerate(["1. Ions hop between chains", "2. Which salt loosens contacts?", "3. Rerun MD at 298 K"]):
        draw.text((90, 210 + i * 120), line, font=font(SANS, 46), fill=(40, 40, 46))
    image.save(path)


def pdf(path: Path) -> None:
    pages = []
    for title, body in [
        ("Ion transport in polymer electrolytes", "Lithium ions move through poly(ethylene oxide) mostly by short hops between neighbouring chains."),
        ("Methods", "Molecular dynamics at 298 K, 200 ns, with four salts at three concentrations."),
    ]:
        page = Image.new("RGB", (1240, 1754), "white")
        draw = ImageDraw.Draw(page)
        draw.text((120, 140), title, font=font(SANS, 56), fill=(20, 22, 26))
        words, line, y = body.split(), "", 280
        for word in words:
            if draw.textlength(f"{line} {word}", font=font(SANS, 34)) > 1000:
                draw.text((120, y), line, font=font(SANS, 34), fill=(50, 54, 62))
                line, y = word, y + 52
            else:
                line = f"{line} {word}".strip()
        draw.text((120, y), line, font=font(SANS, 34), fill=(50, 54, 62))
        pages.append(page)
    pages[0].save(path, save_all=True, append_images=pages[1:])


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def cerebri(binary: Path, library: Path, data: Path, port: int, *args: str) -> str:
    command = [str(binary), "--library", str(library), "--data", str(data), "--port", str(port), *args]
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def shot(data: Path, profile: Path, view: str, out: Path) -> None:
    link = (data / "sign-in-link").read_text().strip()
    subprocess.run(
        [
            CHROME, "--headless=new", f"--user-data-dir={profile}", "--no-first-run",
            "--hide-scrollbars", f"--window-size={SIZE[0]},{SIZE[1]}", "--force-device-scale-factor=2",
            "--virtual-time-budget=8000", f"--screenshot={out}", f"{link}&to={view}",
        ],
        check=True,
        capture_output=True,
    )
    # The link works once; the service writes the next one.
    for _ in range(50):
        if (data / "sign-in-link").read_text().strip() != link:
            return
        time.sleep(0.1)


def main() -> int:
    MEDIA.mkdir(parents=True, exist_ok=True)
    subprocess.run(["npm", "run", "build"], cwd=ROOT / "web", check=True, capture_output=True)
    subprocess.run(["cargo", "build", "--release", "-q", "-p", "cerebri-server"], cwd=ROOT, check=True)
    binary = ROOT / "target" / "release" / "cerebri"
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        library, data, seed, profile, drawn = (tmp / n for n in ("files", "data", "seed", "profile", "drawn"))
        for folder in (seed, drawn):
            folder.mkdir()
        chart(seed / "Validation loss.png")
        terminal(seed / "cargo test.png")
        whiteboard(seed / "Whiteboard.png")
        pdf(seed / "Polymer electrolytes.pdf")
        port = free_port()
        command = [str(binary), "--library", str(library), "--data", str(data), "--port", str(port), "serve"]
        service = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for _ in range(100):
                if (data / "sign-in-link").exists():
                    break
                time.sleep(0.1)
            note = "Ideas for Thursday: show the hop rate per salt, and ask Lin for the 298 K runs."
            things = [str(seed / n) for n in ("Polymer electrolytes.pdf", "Whiteboard.png", "cargo test.png", "Validation loss.png")]
            ids = cerebri(binary, library, data, port, "add", note, *things).split()
            for _ in range(300):
                states = [
                    s["state"]
                    for i in ids
                    for s in json.loads(cerebri(binary, library, data, port, "status", i))["stages"]
                ]
                if all(state not in ("waiting", "running") for state in states):
                    break
                time.sleep(0.2)
            views = {
                "library": "/library",
                "search": "/library?q=chains",
                "item": f"/library?item={ids[1]}",
                "settings": "/settings",
            }
            for name, view in views.items():
                shot(data, profile, view, drawn / f"{name}.png")
        finally:
            service.terminate()
            service.wait(timeout=10)
        for name in ("library", "search", "item", "settings"):
            image = Image.open(drawn / f"{name}.png").convert("RGB")
            image.resize((1600, 1000), Image.LANCZOS).save(MEDIA / f"{name}.png", optimize=True)
        frames = [Image.open(drawn / f"{n}.png").convert("RGB").resize((1000, 625), Image.LANCZOS) for n in ("library", "search", "item")]
        frames[0].save(MEDIA / "cerebri.gif", save_all=True, append_images=frames[1:], duration=1800, loop=0, optimize=True)
    print(f"README pictures in {MEDIA.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
