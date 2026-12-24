#!/usr/bin/env python3
"""Checks of the video package: artifacts (everything is there and fits together), replay (spruce still does what the
video shows) and privacy (no names, addresses, machines or secrets). Each fails when a tool or a file is missing."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import getpass
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
from urllib.parse import urlparse

sys.dont_write_bytecode = True
from slide_environment import ensure_render_dependencies

if __name__ == "__main__":
    ensure_render_dependencies()

from demo.replay import CODES, fresh, require
from demo.scenes import SCENES
from timeline import FENCE, LANGUAGES, ROOT, chaptered, manifest, pages, staged, timeline

PUBLIC = "https://github.com/bobuk/spruce-vcs"
REPOSITORY = ROOT.parents[1]
REQUIRED = """README.md deck.md deck.pdf export.sh render.py clips.py timeline.py slide_environment.py requirements.txt
manifest.json check.py check_test.py narration-en.md narration-ru.md youtube-en.md youtube-ru.md clips/rough-cut-ru.mp4
thumbnails/collision.md thumbnails/collision.png thumbnails/provenance.md thumbnails/provenance.png demo/replay.py
demo/scenes.py demo/agent.py demo/project/shop/pricing.py demo/project/shop/receipt.py demo/project/tests.py
evidence/overview.png evidence/review.md evidence/session.json""".split()


def records(root):
    return json.loads((root / "evidence/session.json").read_text())


def artifacts(root):
    for name in REQUIRED:
        require((root / name).stat().st_size > 0, name)
    scenes = list(dict.fromkeys(r["scene"] for r in records(root)))
    require(scenes == list(SCENES), "scene inventory")
    shots = timeline(root)
    require([s.id for s in shots if s.kind == "clip"] == [*SCENES, "viewer"], "scene inventory of the slides")
    # Each language alone, with its pauses, and then the video, which waits for the slower one in every beat.
    for name, length in (*((f"narration-{lang}.md", timeline(root, (lang,))) for lang in LANGUAGES), ("the video", shots)):
        seconds = sum(s.seconds for s in length)
        require(360 <= seconds <= 480, f"running time of {name}: {seconds:.0f} s, not 360 to 480")
    # The excerpts are looked up here: a row that no command printed stops it.
    require(json.loads((root / "manifest.json").read_text()) == manifest(root), "stale manifest.json: run export.sh")
    for lang in LANGUAGES:
        for name, text in ((f"narration-{lang}.md", staged(lang, root)), (f"youtube-{lang}.md", chaptered(lang, root))):
            require((root / name).read_text() == text, f"stale times in {name}: run export.sh")
    recordings(root)
    slides(root)
    videos(root, shots)
    links(root)


def recordings(root):
    """The recordings show the very output that evidence/session.json has."""
    for scene in SCENES:
        events = [json.loads(line) for line in (root / f"casts/{scene}.cast").read_text().splitlines()[1:]]
        shown = [r for r in records(root) if r["scene"] == scene and r.get("shown", True)]
        parts, open_ = [], False
        for _, kind, data in events:
            if kind == "m" and data != "end":
                open_ = data.endswith("start")
                if open_:
                    parts.append("")
            elif kind == "o" and open_:
                parts[-1] += data
        for record, text in zip(shown, parts, strict=True):
            text = re.sub(r"/tmp/[a-z]{3}(?=/|\b)", "<DEMO>", CODES.sub("", text))
            require(record["output"].strip() in text, f"{scene}.cast is not of this session: {record['command']}")


def slides(root):
    import pymupdf

    commands = (REPOSITORY / "docs/commands.md").read_text()
    layout = (REPOSITORY / "docs/teamwork.md").read_text()
    with pymupdf.open(root / "deck.pdf") as pdf:
        for sheet, page in zip(pdf, pages(root), strict=True):
            text = " ".join(sheet.get_text().split())
            require(sheet.rect.width * 9 == sheet.rect.height * 16 and page.title in text, f"stale PDF: {page.id}")
            for kind, _, body in FENCE.findall(page.body):
                for cell in re.split(r"[|\n]", body):
                    # Long labels are broken into rows, so only words are compared.
                    require(all(word in text for word in cell.split()), f"stale PDF: {page.id}: {cell.strip()}")
                if kind == "commands":
                    for name in re.findall(r"^spruce ([a-z]+)", body, re.M):
                        require(f"`spruce {name}" in commands, f"no such command: {name}")
                if kind == "refs":
                    for ref in re.findall(r"^refs/[\w/]+", body, re.M):
                        require(ref in layout, f"no such ref: {ref}")
            prose = [line for line in FENCE.sub("", page.body).splitlines() if line and line[0] not in "![-"]
            require(all(" ".join(line.split()) in text for line in prose), f"stale PDF: {page.id}")
        found = [x["uri"] for x in pdf[-1].get_links()]
        require(found == [PUBLIC + "#five-minutes", PUBLIC + "/tree/main/docs/slides"], "PDF links")
    install = (REPOSITORY / "README.md").read_text().split("## Install\n")[1].split("## Five minutes")[0]
    require("brew install bobuk-io/tap/spruce" in install, "installation source")


def videos(root, shots):
    from clips import facts, fingerprint

    for shot in shots:
        if shot.kind == "clip":
            seconds, size, mark, _ = facts(root / f"clips/{shot.id}.mp4")
            require(size == "1920x1080" and abs(seconds - shot.seconds) < .3, f"{shot.id}.mp4: {seconds} s, {size}")
            require(mark == fingerprint(root, shot), f"stale {shot.id}.mp4: run export.sh")
    seconds, _, mark, _ = facts(root / "clips/rough-cut-ru.mp4")
    require(abs(seconds - sum(s.seconds for s in shots)) < 1, f"rough-cut-ru.mp4: {seconds} s")
    require(mark == fingerprint(root, None, "ru"), "stale rough-cut-ru.mp4: run export.sh")


def links(root):
    for lang in LANGUAGES:
        kit = (root / f"youtube-{lang}.md").read_text()
        for link in (PUBLIC + "#install", PUBLIC + "#five-minutes", "thumbnails/collision.png", "thumbnails/provenance.png"):
            require(f"]({link})" in kit, "missing kit link " + link)
    for md in root.rglob("*.md"):
        for link in re.findall(r"\[[^\]]+\]\(([^ )]+)\)", md.read_text()):
            if link.startswith("https://"):
                require(urlparse(link).hostname == "github.com", "unexpected public link")
            else:
                require((md.parent / link.split("#")[0]).exists(), "broken link " + link)


def stable(record):
    """Only what differs between two honest runs: object ids, the clock, and how long the tests took."""
    out = record["output"]
    for pattern, name in ((r"\b[0-9a-f]{7,40}\b", "<ID>"), (r"\b\d{4}-\d\d-\d\d \d\d:\d\d\b", "<TIME>"),
                          (r"\b\d\d:\d\d:\d\d\b", "<TIME>"), (r"(?<=tests in )\d+\.\d+s", "<SECONDS>")):
        out = re.sub(pattern, name, out)
    return dict(record, output=out)


def replay(root):
    for i, (left, right) in enumerate(zip(records(root), fresh(), strict=True)):
        require(stable(left) == stable(right), f"capture mismatch at record {i}: {left['command']}\n{right['output']}")


def scan(text, label):
    text = text.replace("http://127.0.0.1", "").replace("127.0.0.1", "")
    # Ann is the person of the demo. A terminal may break the address at its edge.
    text = re.sub(r"\bann@exam[\w.]*", "", text)
    # The login may also be the public GitHub namespace. Exempt only the documented public paths.
    public_repos = [PUBLIC, PUBLIC.rsplit("/", 1)[0] + "/lorebook"]
    for url in re.findall(r"https?://[^\s)\"'<>]+", text):
        require(any(url == repo or url.startswith((repo + "/", repo + "#")) for repo in public_repos),
                "unlisted URL in " + label)
    for repo in public_repos:
        text = text.replace(repo, "")
    text = text.replace("bobuk-io/tap/spruce", "")
    patterns = [r"[\w.+-]+@[\w-]+\.[\w.-]+", r"/(?:home|Users)/[\w.-]+",
                r"\b(?:10|127|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d+\.\d+",
                r"\b(?:gh[pousr]_|github_pat_|sk-|AKIA|AIza)[A-Za-z0-9_-]{12,}", r"-----BEGIN [A-Z ]*PRIVATE KEY",
                r"\b(?:password|secret|access_token|api_key)\s*[:=]\s*['\"]?[\w/+.-]{5,}",
                r"\b[\w-]+\.(?:internal|lan|corp)\b", r"\b(?:ssh|git)://", r"\bBearer\s+[A-Za-z0-9._-]{8,}"]
    for local in (getpass.getuser(), socket.gethostname()):
        if len(local) > 2 and local not in ("root", "runner", "user"):
            patterns.append(r"(?<![\w-])" + re.escape(local) + r"(?![\w-])")
    for pattern in patterns:
        require(not re.search(pattern, text, re.I), "privacy match in " + label)


def ocr(path):
    return subprocess.run(["tesseract", str(path), "stdout", "-l", "eng", "--psm", "11"], capture_output=True, check=True,
                          text=True, env=dict(os.environ, OMP_THREAD_LIMIT="1")).stdout


def readable(path, label):
    text = ocr(path)
    require(bool(text.strip()), "unreadable image " + label)
    scan(text, label)


def look_png(path):
    from PIL import Image

    with Image.open(path) as image:
        image.load()
        scan(str(image.info) + str(dict(image.getexif())), path.name)
        require(not image.getexif() and set(image.info) <= {"dpi"}, "unexpected PNG metadata in " + path.name)
    readable(path, path.name)


def look_pdf(path):
    import pymupdf

    with pymupdf.open(path) as pdf, tempfile.TemporaryDirectory() as tmp:
        require(pdf.page_count and not pdf.embfile_count(), "empty PDF or attachment")
        meta = pdf.metadata
        require(meta["author"] == "spruce" and meta["title"] == "spruce: two agents, one price"
                and meta["creator"] == meta["producer"] == "ReportLab PDF Library - www.reportlab.com"
                and meta["subject"] == "unspecified" and not meta["keywords"] and not pdf.get_xml_metadata(),
                "unexpected PDF metadata")
        for page in pdf:
            scan(page.get_text() + str(page.get_links()), path.name)
            image = Path(tmp) / "slide.png"
            page.get_pixmap(matrix=pymupdf.Matrix(1.5, 1.5)).save(image)
            readable(image, path.name)


def look_mp4(path):
    """A picture every few seconds. The rough cut has the same pictures as the clips, so fewer of it."""
    import imageio_ffmpeg
    from clips import facts

    scan(facts(path)[3].replace(str(path), ""), path.name)
    every = 20 if path.name.startswith("rough-cut") else 4
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-v", "error", "-threads", "4", "-i", str(path), "-vf", f"fps=1/{every}",
                        f"{tmp}/%04d.png"], check=True)
        frames = sorted(Path(tmp).iterdir())
        require(bool(frames), "no pictures in " + path.name)
        for frame in frames:
            readable(frame, path.name)


LOOK = {".png": look_png, ".pdf": look_pdf, ".mp4": look_mp4}


def look(path):
    LOOK.get(path.suffix, lambda p: scan(CODES.sub("", p.read_text()), p.name))(path)


def privacy(root):
    for name in REQUIRED:
        require((root / name).is_file(), name)
    paths = [p for p in sorted(root.rglob("*")) if p.is_file() and "__pycache__" not in p.parts]
    with ThreadPoolExecutor(min(os.cpu_count() or 2, 12)) as pool:
        list(pool.map(look, paths))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = {"artifacts": artifacts, "replay": replay, "privacy": privacy}
    parser.add_argument("mode", choices=modes)
    mode = parser.parse_args().mode
    modes[mode](ROOT)
    print(mode, "passed")
