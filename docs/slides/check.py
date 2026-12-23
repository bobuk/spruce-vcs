#!/usr/bin/env python3
"""Focused checks for the recording package. All three modes fail closed."""
import argparse
import getpass
import json
from pathlib import Path
import re
import shlex
import socket
import subprocess
import sys
import tempfile
from urllib.parse import urlparse

sys.dont_write_bytecode = True
from demo.replay import fresh, require
from deck_source import ROOT, pages
from slide_environment import ensure_render_dependencies

SCENES = "opening prepare assign collision revise merge why undo land install".split()
SLIDES = "opening assign collision revise plain merge why undo land install".split()
PUBLIC = "https://github.com/bobuk/spruce-vcs"
REQUIRED = """README.md deck.md deck.pdf export.sh render.py deck_source.py slide_environment.py requirements.txt manifest.json check.py check_test.py
narration-en.md narration-ru.md youtube-en.md youtube-ru.md thumbnails/collision.md thumbnails/collision.png
thumbnails/provenance.md thumbnails/provenance.png demo/replay.py demo/agent.py demo/fixture/LICENSE.txt
demo/fixture/simple.py evidence/detail.png evidence/overview.png evidence/review.md evidence/session.json""".split()


def read(root, name):
    return (root / name).read_text()


def capture(root):
    return json.loads(read(root, "evidence/session.json"))


def narration(root, manifest, lang):
    name = f"narration-{lang}.md"
    segments = re.split(r"^## ", read(root, name), flags=re.M)[1:]
    elapsed = 0
    chapters = []
    previous_scene = None
    for i, (segment, slide) in enumerate(zip(segments, manifest["slides"], strict=True), 1):
        header, cue, speech = segment.strip().split("\n", 2)
        ref = slide["narration"][lang]
        require(ref["file"] == name and ref["entry"] == i and ref["seconds"] > 0, name)
        require(header == f"{i} | {slide['id']} | {ref['seconds']}s", f"timing/order in {name}")
        require(cue.startswith("Cue: ") and len(speech.split()) > 20, f"missing speech/cue in {name}")
        if slide["scene"] != previous_scene:
            chapters.append((slide["id"], f"{elapsed//60:02}:{elapsed%60:02}"))
        previous_scene = slide["scene"]
        elapsed += ref["seconds"]
    require(360 <= elapsed <= 480, f"running time of {name}")
    entries = manifest["chapters"][lang]
    require([(e["slide"], e["start"]) for e in entries] == chapters, f"{lang} chapter boundary")
    kit = read(root, f"youtube-{lang}.md")
    require(re.findall(r"^\d\d:\d\d .+$", kit, re.M) == [e["start"]+" "+e["title"] for e in entries], "kit chapters")
    for link in (PUBLIC+"#install", PUBLIC+"#five-minutes", "thumbnails/collision.png", "thumbnails/provenance.png"):
        require(f"]({link})" in kit, "missing kit link " + link)


def artifacts(root):
    import pymupdf

    for name in REQUIRED:
        require((root/name).stat().st_size > 0, name)
    manifest = json.loads(read(root, "manifest.json"))
    records = capture(root)
    require(manifest["capture"] == "evidence/session.json" and manifest["scenes"] == SCENES, "scene inventory")
    require(list(dict.fromkeys(r["scene"] for r in records)) == SCENES[1:-1], "capture scenes")
    require([s["id"] for s in manifest["slides"]] == SLIDES, "slide inventory")
    with pymupdf.open(root / "deck.pdf") as pdf:
        for page, (key, title, body), slide in zip(pdf, pages(read(root, "deck.md")), manifest["slides"], strict=True):
            require(key == slide["id"] and slide["scene"] == ("merge" if key == "plain" else key), "scene mapping")
            require(page.rect.width*9 == page.rect.height*16 and title in page.get_text(), f"PDF {key}")
            prose = body.partition("```")[0].strip()
            require(" ".join(prose.split()) in " ".join(page.get_text().split()), f"stale PDF body on {key}")
            blocks = re.findall(r"```\w*\n(.*?)\n```", body, re.S)
            rows = [line for block in blocks for line in block.splitlines()]
            reached = {}
            for row, loc in zip(rows, slide["excerpts"], strict=True):
                require(row == loc["text"] and row.strip() in page.get_text(), "excerpt " + row)
                if "record" in loc:
                    record = records[loc["record"]]
                    require(key == "opening" or record["scene"] == slide["scene"], "wrong capture scene")
                    # A short row such as "]" is a part of many lines: the order catches a wrong one.
                    # Two rows may share a line.
                    output = (loc["record"], loc["field"])
                    require(loc["line"] >= reached.get(output, 1), "excerpt order " + row)
                    reached[output] = loc["line"]
                    original = record[loc["field"]].splitlines()[loc["line"]-1]
                else:
                    require(key == "install" and loc["source"] == "../../README.md", "installation source")
                    original = read(ROOT, "../../README.md").split("## Install\n")[1].split("## Five minutes")[0]
                require(row in original, "excerpt source " + row)
            if key == "install":
                require([x.get("uri") for x in page.get_links()] == [PUBLIC+"#five-minutes"], "PDF link")
    for lang in ("en", "ru"):
        narration(root, manifest, lang)
    for md in root.rglob("*.md"):
        for link in re.findall(r"\[[^\]]+\]\(([^ )]+)\)", md.read_text()):
            if link.startswith("https://"):
                require(urlparse(link).hostname == "github.com", "unexpected public link")
            else:
                require((md.parent / link.split("#")[0]).exists(), "broken link " + link)


def stable(record):
    """Mask only named variable fields, never an arbitrary number found in prose or source."""
    command, out = record["command"], record["output"]
    if command == "spruce --json why simple.py:5":
        data = json.loads(out)
        for obj in (data["step"], data["step"]["prompt"]):
            require(re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", obj["time"]), "why timestamp")
            obj["time"] = "<TIME>"
        out = json.dumps(data)
    if command == "spruce why simple.py:5":
        out = re.sub(r"(?<=session sample-d, )\d{4}-\d\d-\d\d \d\d:\d\d(?=\))", "<TIME>", out)
    if command.startswith("spruce undo --step"):
        out = re.sub(r"(?<=sample-square )\([a-f0-9]{10} → [a-f0-9]{10}\)(?=:)", "(<BEFORE> → <AFTER>)", out, count=1)
    return dict(record, output=out)


def replay(root):
    expected = capture(root)
    actual = fresh()
    for i, (left, right) in enumerate(zip(expected, actual, strict=True)):
        require(stable(left) == stable(right), f"capture mismatch at record {i}: {left['command']}")


def scan(text, label):
    # The login may also be the public GitHub namespace. Exempt only the documented public paths.
    public_repos = [PUBLIC, PUBLIC.rsplit("/", 1)[0] + "/lorebook", "https://github.com/pypa/sampleproject"]
    for url in re.findall(r"https?://[^\s)\"'<>]+", text):
        require(any(url == repo or url.startswith((repo+"/", repo+"#")) for repo in public_repos),
                "unlisted URL in "+label)
    for repo in public_repos:
        text = text.replace(repo, "")
    text = text.replace("bobuk-io/tap/spruce", "").replace("guide@example.invalid", "")
    patterns = [r"[\w.+-]+@[\w.-]+", r"/(?:home|Users)/[\w.-]+", r"\b(?:10|127|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d+\.\d+",
                r"\b(?:gh[pousr]_|github_pat_|sk-|AKIA|AIza)[A-Za-z0-9_-]{12,}", r"-----BEGIN [A-Z ]*PRIVATE KEY",
                r"\b(?:password|secret|access_token|api_key)\s*[:=]\s*['\"]?[\w/+.-]{5,}",
                r"\b[\w-]+\.(?:internal|lan|corp)\b", r"\b(?:ssh|git)://", r"\bBearer\s+[A-Za-z0-9._-]{8,}"]
    for local in (getpass.getuser(), socket.gethostname()):
        if len(local) > 2 and local not in ("root", "runner", "user"):
            patterns.append(r"(?<![\w-])"+re.escape(local)+r"(?![\w-])")
    for pattern in patterns:
        require(not re.search(pattern, text, re.I), "privacy match in "+label)


def ocr(path):
    out = subprocess.run(["tesseract", str(path), "stdout", "-l", "eng", "--psm", "11"],
                         capture_output=True, check=True, text=True).stdout
    require(bool(out.strip()), "unreadable image " + path.name)
    return out


def privacy(root):
    import pymupdf
    from PIL import Image

    for name in REQUIRED:
        require((root/name).is_file(), name)
    for row in capture(root):
        args = shlex.split(row["command"])
        for key, expected in (("user.name", "Demo Guide"), ("user.email", "guide@example.invalid")):
            if key in args:
                require(args[-1] == expected, "unexpected Git identity")
    for path in sorted(root.rglob("*")):
        if path.is_dir() or "__pycache__" in path.parts:
            continue
        name = path.name
        if path.suffix == ".png":
            with Image.open(path) as img:
                img.load()
                scan(str(img.info) + str(dict(img.getexif())), name)
                require(not img.getexif() and set(img.info) <= {"dpi"}, "unexpected PNG metadata in "+name)
            scan(ocr(path), name)
        elif path.suffix == ".pdf":
            with pymupdf.open(path) as pdf, tempfile.TemporaryDirectory() as td:
                require(pdf.page_count and not pdf.embfile_count(), "empty PDF or attachment")
                require(pdf.metadata["author"] == "spruce", "unexpected PDF author")
                require(pdf.metadata["title"] == "Two agents, one file" and
                        pdf.metadata["creator"] == pdf.metadata["producer"] == "ReportLab PDF Library - www.reportlab.com"
                        and pdf.metadata["subject"] == "unspecified" and not pdf.metadata["keywords"]
                        and not pdf.get_xml_metadata(), "unexpected PDF metadata")
                scan(str(pdf.metadata), name)
                for page in pdf:
                    scan(page.get_text() + str(page.get_links()), name)
                    image = Path(td)/"slide.png"
                    page.get_pixmap(matrix=pymupdf.Matrix(1.5, 1.5)).save(image)
                    scan(ocr(image), name)
        else:
            scan(path.read_text(), name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = {"artifacts": artifacts, "replay": replay, "privacy": privacy}
    parser.add_argument("mode", choices=modes)
    mode = parser.parse_args().mode
    if mode != "replay":
        ensure_render_dependencies()
    modes[mode](ROOT)
    print(mode, "passed")
