#!/usr/bin/env python3
"""The screencasts. `--record` plays the scenes again at human speed; without it the kept recordings are rendered."""
import argparse
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from functools import lru_cache
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from slide_environment import ensure_render_dependencies

if __name__ == "__main__":
    ensure_render_dependencies()

import imageio_ffmpeg
from PIL import Image, ImageDraw, ImageFont
import pymupdf
import pymupdf_fonts
import pyte

from demo.replay import COLS, ROWS, session
from demo.scenes import SCENES, VIEWER
from timeline import ROOT, marks, narration, pages, timeline

W, H, TOP, BOTTOM = 1920, 1080, 62, 116
INK, PANEL, PAPER, LIME = "#102C27", "#21584D", "#F5F2E8", "#BDEB84"
COLORS = dict(default="#E9EEE6", black="#5E7A72", red="#F39B78", green=LIME, brown="#F2CE6B", yellow="#F2CE6B",
              blue="#8FB8E8", magenta="#D9A7E0", cyan="#8FD6C8", white="#E9EEE6")
CELL, LINE, LEFT, FPS = 23.5, 46, 44, 20


def font(name, size):
    return ImageFont.truetype(io.BytesIO(pymupdf_fonts.myfont(name)), size)


MONO, BOLD = font("cascadia", 40), font("cascadiab", 40)
CAPTION, SMALL, SUBTITLE = font("figbo", 54), font("figo", 30), font("figo", 46)


def mix(color, amount):
    pairs = zip(bytes.fromhex(color[1:]), bytes.fromhex(INK[1:]))
    return tuple(round(a * amount + b * (1 - amount)) for a, b in pairs)


def frame(caption, label):
    image = Image.new("RGB", (W, H), INK)
    draw = ImageDraw.Draw(image)
    draw.text((LEFT, 12), "spruce", LIME, SMALL)
    draw.text((W - LEFT - draw.textlength(label, SMALL), 12), label, mix(PAPER, .6), SMALL)
    draw.rectangle((0, H - BOTTOM, W, H), PANEL)
    draw.text((LEFT, H - BOTTOM + 22), caption, PAPER, CAPTION)
    return image, draw


@lru_cache(maxsize=None)
def glyph(char, color, bold):
    """One character in its cell, drawn once."""
    cell = Image.new("RGB", (round(CELL) + 1, LINE), INK)
    ImageDraw.Draw(cell).text((0, 0), char, color, BOLD if bold else MONO)
    return cell


def terminal(screen, caption, label, focus):
    image, draw = frame(caption, label)
    # A long line goes on in the next row, and is one line for the focus. What was typed stays bright too.
    lines = [[]]
    for i, row in enumerate(screen.display):
        lines[-1].append(i)
        if row[-1] == " ":
            lines.append([])
    lit = set()
    for line in lines if focus else ():
        text = "".join(screen.display[i] for i in line)
        if any(re.search(p, text) for p in (*focus, r"^tea\S* \$ \S")):
            lit.update(line)
    for y in range(ROWS):
        bright = 1 if not lit or y in lit else .38
        for x in range(COLS):
            cell = screen.buffer[y][x]
            if cell.data == " ":
                continue
            color = COLORS.get(cell.fg, COLORS["default"])
            image.paste(glyph(cell.data, mix(color, bright), cell.bold), (round(LEFT + x * CELL), TOP + y * LINE))
    if not lit:
        x, y = LEFT + screen.cursor.x * CELL, TOP + screen.cursor.y * LINE
        draw.rectangle((x, y + 4, x + CELL - 2, y + LINE - 2), mix(PAPER, .7))
    return image


def terminal_frames(shot, root):
    """(image, seconds) of a recording, held after each step so that it lasts as long as its paragraph."""
    scene, times = SCENES[shot.id], marks(root, shot.id)
    events = [json.loads(line) for line in (root / f"casts/{shot.id}.cast").read_text().splitlines()[1:]]
    screen = pyte.Screen(COLS, ROWS)
    stream = pyte.ByteStream(screen)
    label = "real spruce, real shell · the agent is a script"
    feed = [e for e in events if e[1] == "o"]
    at = 0
    for i, beat in enumerate(scene):
        ends = [times[i, j][1] for j in range(len(beat.steps))]
        begin = times[i, 0][0]
        last = times[i + 1, 0][0] if i + 1 < len(scene) else events[-1][0]
        spare = shot.parts[i].seconds - (last - begin)
        total = 0.0
        for j, step in enumerate(beat.steps):
            until = times[i, j + 1][0] if j + 1 < len(beat.steps) else last
            now = times[i, j][0]
            focus = ()
            hold = max(spare, 0) / len(beat.steps)
            while at < len(feed) and feed[at][0] <= ends[j] + .001:
                # Output that comes within one frame is one picture.
                moment = max(feed[at][0], now)
                if moment - now >= 1 / FPS:
                    yield terminal(screen, beat.caption, label, ()), moment - now
                    total += moment - now
                    now = moment
                stream.feed(feed[at][2].encode())
                at += 1
            yield terminal(screen, beat.caption, label, ()), .4
            focus = step.focus
            rest = max(until - now + hold - .4, .1)
            yield terminal(screen, beat.caption, label, focus), rest
            total += .4 + rest
            while at < len(feed) and feed[at][0] < until:
                stream.feed(feed[at][2].encode())
                at += 1


def viewer_frames(shot, root):
    for number, ((path, _, scroll, caption), part) in enumerate(zip(VIEWER, shot.parts, strict=True), 1):
        page = Image.open(root / f"casts/viewer-{number}.png").convert("RGB")
        room = H - TOP - BOTTOM
        far = min(scroll * 2, max(page.height - room, 0))

        def look(y):
            image, _ = frame(caption, "the viewer, read from the same repository")
            image.paste(page.crop((0, y, W, y + room)), (0, TOP))
            return image

        moving = 30 if far else 0
        still = part.seconds - moving / FPS
        yield look(0), still * .45
        for step in range(1, moving + 1):
            t = step / moving
            yield look(round(far * t * t * (3 - 2 * t))), 1 / FPS
        yield look(far), still * .55


def fingerprint(root, shot, cut=""):
    """What a video was made from. It is kept in the file, so that the check can tell an old one."""
    known = hashlib.sha256()
    for each in [shot] if shot else timeline(root):
        known.update(repr((each, SCENES.get(each.id, VIEWER))).encode())
        if each.kind == "clip":
            for path in sorted((root / "casts").glob(f"{each.id}[.-]*")):
                known.update(path.read_bytes())
    if cut:
        known.update(repr((pages(root), narration(cut, root))).encode())
    return known.hexdigest()[:16]


def facts(path):
    """What ffmpeg says of a video: seconds, size, and what it was made from."""
    said = subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-hide_banner", "-i", str(path)], capture_output=True, text=True).stderr
    h, m, s = re.search(r"Duration: (\d+):(\d+):([\d.]+)", said).groups()
    size = re.search(r"Video: .*? (\d{3,4}x\d{3,4})", said)[1]
    mark = re.search(r"comment +: (\w+)", said)
    return int(h) * 3600 + int(m) * 60 + float(s), size, mark and mark[1], said


def slide(root, number):
    with pymupdf.open(root / "deck.pdf") as pdf:
        return pdf[number - 1].get_pixmap(matrix=pymupdf.Matrix(2, 2)).pil_image()


def write_list(folder, frames):
    """The pictures as files and a list for ffmpeg. Whole frames only, so that pictures and text stay together."""
    lines, clock, shown = ["ffconcat version 1.0"], 0.0, 0
    with ThreadPoolExecutor() as pool:
        for i, (image, seconds) in enumerate(frames):
            clock += seconds
            count = round(clock * FPS) - shown
            if count <= 0:
                continue
            shown += count
            name = folder / f"{i:05}.png"
            pool.submit(image.save, name, compress_level=1)
            lines += [f"file '{name}'", f"duration {count / FPS}"]
    lines += [f"file '{name}'"]
    path = folder / "list.txt"
    path.write_text("\n".join(lines))
    return path, shown / FPS


# The last picture stays until -t ends the file: the list alone would give it one frame.
STEADY = f"tpad=stop_mode=clone:stop_duration=60,fps={FPS}"


def encode(lists, target, seconds, graph=f"[0]{STEADY}", mark=""):
    inputs = [a for path in lists for a in ("-f", "concat", "-safe", "0", "-i", str(path))]
    subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-y", "-v", "error", *inputs, "-filter_complex", graph, "-r", str(FPS), "-t", f"{seconds:.3f}",
                    "-c:v", "libx264", "-threads", "4", "-preset", "medium", "-tune", "animation", "-crf", "26", "-pix_fmt", "yuv420p",
                    "-g", "200", "-map_metadata", "-1", "-metadata", f"comment={mark}", "-fflags", "+bitexact", "-flags:v", "+bitexact",
                    "-movflags", "+faststart", str(target)], check=True)


def subtitles(shot, lang, root):
    """The spoken text of a shot, two rows at a time."""
    draw = ImageDraw.Draw(Image.new("RGB", (1, 1)))
    for part, text in zip(shot.parts, narration(lang, root)[shot.id], strict=True):
        rows = [""]
        for word in text.split():
            if draw.textlength(rows[-1] + " " + word, SUBTITLE) > W - 160:
                rows.append("")
            rows[-1] = (rows[-1] + " " + word).strip()
        cards = ["\n".join(rows[i:i + 2]) for i in range(0, len(rows), 2)]
        words = [len(card.split()) for card in cards]
        for card, count in zip(cards, words):
            strip = Image.new("RGB", (W, 180), "#0A1D1A")
            pen = ImageDraw.Draw(strip)
            pen.multiline_text((W // 2, 90), card, PAPER, SUBTITLE, anchor="mm", align="center", spacing=18)
            yield strip, part.seconds * count / sum(words)


def one(shot, root, folder, cut):
    """The screencast of a shot, and its piece of the whole video."""
    folder.mkdir()
    if shot.kind == "slide":
        frames = [(slide(root, shot.page), shot.seconds)]
    else:
        frames = viewer_frames(shot, root) if shot.id == "viewer" else terminal_frames(shot, root)
    pictures, seconds = write_list(folder, frames)
    if abs(seconds - shot.seconds) > .15:
        raise ValueError(f"{shot.id}: {seconds} s of pictures for {shot.seconds} s")
    if shot.kind == "clip":
        encode([pictures], root / f"clips/{shot.id}.mp4", shot.seconds, mark=fingerprint(root, shot))
    if cut:
        (folder / "text").mkdir()
        strips, _ = write_list(folder / "text", subtitles(shot, cut, root))
        encode([pictures, strips], folder / "cut.mp4", shot.seconds,
               f"[0]scale=1066:600,pad=1280:720:107:0:0x0A1D1A,{STEADY}[a];[1]scale=1280:120,{STEADY}[b];[a][b]overlay=0:600")
    return folder / "cut.mp4"


def render(root, cut):
    with tempfile.TemporaryDirectory(prefix="spruce-clips-") as tmp:
        with ProcessPoolExecutor(min((os.cpu_count() or 2) // 2, 15)) as pool:
            jobs = [pool.submit(one, shot, root, Path(tmp) / shot.id, cut) for shot in timeline(root)]
            pieces = [job.result() for job in jobs]
        if cut:
            joined = Path(tmp) / "all.txt"
            joined.write_text("".join(f"file '{piece}'\n" for piece in pieces))
            subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-y", "-v", "error", "-f", "concat", "-safe", "0", "-i", str(joined),
                            "-c", "copy", "-map_metadata", "-1", "-metadata", f"comment={fingerprint(root, None, cut)}", "-fflags", "+bitexact", "-movflags", "+faststart",
                            str(root / f"clips/rough-cut-{cut}.mp4")], check=True)


def photograph(viewer, root):
    """The pages of the viewer as pictures, twice as dense as the page."""
    chrome = os.environ.get("CHROME") or next(iter(sorted(
        Path.home().glob(".cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell"))), None)
    if not chrome:
        raise SystemExit("Set CHROME to a Chrome or Chromium that can run headless.")
    for number, (path, *_) in enumerate(VIEWER, 1):
        with tempfile.TemporaryDirectory(prefix="spruce-chrome-") as tmp:
            shot = Path(tmp) / "page.png"
            subprocess.run([str(chrome), "--headless", "--no-sandbox", "--hide-scrollbars", f"--user-data-dir={tmp}/profile",
                            "--force-device-scale-factor=2", "--window-size=960,1120", f"--screenshot={shot}",
                            viewer.url + path], check=True, capture_output=True, timeout=60)
            Image.open(shot).convert("RGB").quantize(96).save(root / f"casts/viewer-{number}.png", optimize=True)


def record(root):
    (root / "casts").mkdir(exist_ok=True)
    records, casts = session(typing=.034, pace=.55, after=lambda viewer: photograph(viewer, root))
    for scene, events in casts.items():
        head = {"version": 2, "width": COLS, "height": ROWS, "title": scene, "env": {"TERM": "xterm-256color", "SHELL": "bash"}}
        rows, left = [json.dumps(head)], b""
        for at, kind, data in events:
            if kind == "o" and isinstance(data, bytes):
                # A character may come in two pieces.
                data, left = left + data, b""
                for cut in range(4):
                    try:
                        text = data[:len(data) - cut].decode()
                        left = data[len(data) - cut:]
                        break
                    except UnicodeDecodeError:
                        continue
                data = text
            rows.append(json.dumps([at, kind, data], ensure_ascii=False))
        (root / f"casts/{scene}.cast").write_text("\n".join(rows) + "\n")
    (root / "evidence/session.json").write_text(json.dumps(records, indent=1, ensure_ascii=False) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--record", action="store_true")
    parser.add_argument("--cut", choices=("en", "ru"), help="also the whole video with the script of this language under it")
    args = parser.parse_args()
    (ROOT / "clips").mkdir(exist_ok=True)
    if args.record:
        record(ROOT)
    else:
        render(ROOT, args.cut)
