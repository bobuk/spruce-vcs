"""One timeline for the slides, the screencasts and both scripts: when each thing is on the screen, and for how long."""
from collections import namedtuple
import json
from pathlib import Path
import re

from demo.scenes import SCENES, VIEWER

ROOT = Path(__file__).resolve().parent
LANGUAGES = {"en": 2.6, "ru": 2.35}  # words per second, read calmly
CHAPTERS = "opening model setup agents collision journal merge why storage commands limits install".split()

Page = namedtuple("Page", "id title body")
Part = namedtuple("Part", "start seconds stage")
Shot = namedtuple("Shot", "id kind page start seconds parts")


def pages(root=ROOT):
    found = []
    for part in (root / "deck.md").read_text().strip().split("\n---\n"):
        label, title, body = part.strip().split("\n", 2)
        found.append(Page(re.fullmatch(r"<!-- (\w+) -->", label)[1], title.removeprefix("# "), body.strip()))
    return found


def narration(lang, root=ROOT):
    """The paragraphs to speak, by slide."""
    spoken = {}
    for section in re.split(r"^## ", (root / f"narration-{lang}.md").read_text(), flags=re.M)[1:]:
        name, *rest = section.strip().split("\n\n")
        spoken[name] = [p for p in ("\n".join(line for line in part.splitlines() if not line.startswith(">")).strip()
                                    for part in rest) if p]
    return spoken


def marks(root, scene):
    """The start and the end of every step in a recording: {(beat, step): (start, end)}."""
    found = {}
    for line in (root / f"casts/{scene}.cast").read_text().splitlines()[1:]:
        at, kind, data = json.loads(line)
        if kind == "m" and data != "end":
            step, which = data.split()
            key = tuple(map(int, step.split(".")))
            found[key] = (found[key][0], at) if which == "end" else (at, at)
    return found


def recorded(root, scene):
    """How long the recording of each beat takes before anything is held on the screen."""
    if scene == "viewer":
        return [4.5] * len(VIEWER)
    times = marks(root, scene)
    return [max(end for (b, _), (_, end) in times.items() if b == i) - times[i, 0][0] + 1.5
            for i in range(len(SCENES[scene]))]


def stages(scene):
    if scene == "viewer":
        return [f"screencast viewer.mp4 · {path}" for path, *_ in VIEWER]
    return [f"screencast {scene}.mp4 · " + " · ".join(f"`{s.command}`" for s in beat.steps) for beat in SCENES[scene]]


def timeline(root=ROOT, languages=tuple(LANGUAGES)):
    """The pictures wait for the slowest of these languages. The clips are made for all of them."""
    scripts = {lang: narration(lang, root) for lang in languages}
    shots, now = [], 0.0
    for number, page in enumerate(pages(root), 1):
        clip = page.id in SCENES or page.id == "viewer"
        stage = stages(page.id) if clip else [f"slide {number}"]
        least = recorded(root, page.id) if clip else [4.0]
        parts, start = [], now
        for lang, script in scripts.items():
            if len(script.get(page.id, ())) != len(stage):
                raise ValueError(f"narration-{lang}.md: {page.id} needs {len(stage)} paragraph(s)")
        for i, what in enumerate(stage):
            spoken = max(len(scripts[lang][page.id][i].split()) / LANGUAGES[lang] for lang in languages)
            seconds = round(max(least[i], spoken + (.7 if clip else 1.4)) * 20) / 20
            parts.append(Part(round(now, 2), seconds, what))
            now += seconds
        shots.append(Shot(page.id, "clip" if clip else "slide", number, round(start, 2), round(now - start, 2), parts))
    return shots


def clock(seconds):
    return f"{int(seconds) // 60:02}:{int(seconds) % 60:02}"


def staged(lang, root=ROOT):
    """The script with a line above each paragraph: when it is, and what is on the screen."""
    text = (root / f"narration-{lang}.md").read_text()
    spoken = narration(lang, root)
    out = [text.split("\n## ")[0].strip()]
    for shot in timeline(root):
        out.append(f"## {shot.id}")
        for part, paragraph in zip(shot.parts, spoken[shot.id], strict=True):
            out.append(f"> {clock(part.start)} · {part.stage}\n\n{paragraph}")
    return "\n\n".join(out) + "\n"


def chaptered(lang, root=ROOT):
    """The YouTube text with the times of the chapters put right. Its lines keep their titles."""
    starts = {shot.id: clock(shot.start) for shot in timeline(root)}
    times = iter([starts[c] for c in CHAPTERS])
    text = (root / f"youtube-{lang}.md").read_text()
    if len(re.findall(r"^\d\d:\d\d ", text, re.M)) != len(CHAPTERS):
        raise ValueError(f"youtube-{lang}.md: {len(CHAPTERS)} chapters expected")
    return re.sub(r"^\d\d:\d\d(?= )", lambda _: next(times), text, flags=re.M)


FENCE = re.compile(r"```(\w+)(?: (\w+))?\n(.*?)\n```", re.S)


def excerpts(root=ROOT):
    """Where every quoted row of the slides comes from: the record of evidence/session.json and its line."""
    records = json.loads((root / "evidence/session.json").read_text())
    found = {}
    for page in pages(root):
        rows = found[page.id] = []
        for kind, scene, body in FENCE.findall(page.body):
            if kind == "columns":
                cells = [line.split("|") for line in body.splitlines()[1:]]
                quoted = [("landing", [c[i].strip() for c in cells if c[i].strip()]) for i in (0, 1)]
            elif scene:
                quoted = [(scene, body.splitlines())]
            else:
                continue
            for scene, lines in quoted:
                rows += locate(records, scene, "command" if kind == "sh" else "output", lines)
    return found


def locate(records, scene, field, rows):
    """Commands may come from several records. Output has to be in one record, in its order; runs of spaces count as one."""
    places = [(i, r) for i, r in enumerate(records) if r["scene"] == scene]
    if field == "command":
        at, found = 0, []
        for row in rows:
            while at < len(places) and not places[at][1]["command"].startswith(row):
                at += 1
            if at == len(places):
                raise ValueError(f"excerpt source: no command {row!r} in {scene}")
            found.append({"record": places[at][0], "field": field, "line": 1, "text": row})
        return found
    for i, record in places:
        text, at, found = "\n".join(" ".join(line.split()) for line in record["output"].splitlines()), 0, []
        for row in rows:
            quoted = " ".join(row.split())
            at = text.find(quoted, at)
            if at < 0:
                break
            found.append({"record": i, "field": field, "line": text.count("\n", 0, at) + 1, "text": row})
            at += len(quoted)
        else:
            return found
    raise ValueError(f"excerpt source: {rows} is not in {scene}, in this order")


def manifest(root=ROOT):
    """Everything above as data, for a video editor or a program."""
    quoted = excerpts(root)
    shots = [dict(id=s.id, kind=s.kind, page=s.page, start=s.start, seconds=s.seconds,
                  file=f"clips/{s.id}.mp4" if s.kind == "clip" else "deck.pdf",
                  parts=[p._asdict() for p in s.parts], excerpts=quoted[s.id]) for s in timeline(root)]
    return {"capture": "evidence/session.json", "seconds": round(sum(s["seconds"] for s in shots), 2), "shots": shots,
            "chapters": CHAPTERS}
