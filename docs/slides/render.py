#!/usr/bin/env python3
"""deck.md as a PDF, the covers, the contact sheet, and the times in the scripts, the YouTube texts and the manifest."""
import io
import json
import re
import sys

sys.dont_write_bytecode = True
from slide_environment import ensure_render_dependencies

if __name__ == "__main__":
    ensure_render_dependencies()

import pymupdf
import pymupdf_fonts
from PIL import Image, ImageOps
from reportlab.lib.colors import HexColor
from reportlab.lib.utils import ImageReader, simpleSplit
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen.canvas import Canvas

from timeline import FENCE, LANGUAGES, ROOT, chaptered, manifest, pages, staged

W, H, EDGE = 960, 540, 48
INK, PAPER, GREEN, LIME, RED, WHITE, SAGE = "#102C27", "#F5F2E8", "#21584D", "#BDEB84", "#F39B78", "#FFFFFF", "#DCE5D3"
TEXT, HEAD, CODE = "Text", "Head", "Code"
for name, font in ((TEXT, "figo"), (HEAD, "figbo"), (CODE, "cascadiab")):
    pdfmetrics.registerFont(TTFont(name, io.BytesIO(pymupdf_fonts.myfont(font))))
WIDE = W - 2 * EDGE


class Slide:
    """Draws from the top down. Refuses text that does not fit, and never shrinks it below what a phone shows."""

    def __init__(self, c, dark):
        self.c, self.dark, self.y, self.gap, self.big = c, dark, 0, 0, 30
        self.fg = PAPER if dark else INK
        self.box(0, 0, W, H, INK if dark else PAPER, 0)

    def box(self, x, y, w, h, tint, radius=12):
        self.c.setFillColor(HexColor(tint))
        self.c.roundRect(x, y, w, h, radius, fill=1, stroke=0)

    def text(self, x, y, string, size, face, tint, room=None, middle=False):
        width = self.c.stringWidth(string, face, size)
        if width > (room or W - x - EDGE) + 1:
            raise ValueError(f"Text exceeds slide width: {string}")
        self.c.setFillColor(HexColor(tint))
        self.c.setFont(face, size)
        self.c.drawString(x - width / 2 if middle else x, y, string)

    def fit(self, strings, face, size, room, least=17):
        while any(self.c.stringWidth(s, face, size) > room for s in strings):
            size -= .5
            if size < least:
                raise ValueError(f"Text exceeds slide width: {max(strings, key=len)}")
        return size

    def arrow(self, x1, y1, x2, y2, tint=None):
        c = self.c
        c.setStrokeColor(HexColor(tint or GREEN))
        c.setLineWidth(4)
        c.line(x1, y1, x2, y2)
        length = ((x2 - x1) ** 2 + (y2 - y1) ** 2) ** .5
        ux, uy = (x2 - x1) / length, (y2 - y1) / length
        for side in (1, -1):
            c.line(x2, y2, x2 - 11 * ux + side * 8 * uy, y2 - 11 * uy - side * 8 * ux)

    # What a block of deck.md becomes. Each starts at self.y and leaves it below itself.

    def prose(self, line, size=27):
        for row in simpleSplit(line, TEXT, size, WIDE):
            self.y -= size + 8
            self.text(EDGE, self.y, row, size, TEXT, self.fg)
        self.y -= 14

    def code(self, rows, kind):
        shown = ["$ " + r for r in rows] if kind == "sh" else rows
        size = self.fit(shown, CODE, self.big, WIDE - 36)
        step = size * 1.42
        height = step * len(rows) + 20
        self.y -= height
        self.box(EDGE, self.y, WIDE, height, GREEN if self.dark or kind == "sh" else INK)
        for i, row in enumerate(shown):
            tint = LIME
            if kind == "diff":
                tint = LIME if row.startswith("+") else RED
            elif kind == "sh":
                tint = WHITE
            self.text(EDGE + 18, self.y + height - 10 - step * (i + .76), row, size, CODE, tint)
        self.y -= 13

    def pairs(self, rows):
        """Something in code, and what it is."""
        left = self.fit([a for a, _ in rows], CODE, 23, 430)
        column = EDGE + 18 + max(self.c.stringWidth(a, CODE, left) for a, _ in rows) + 26
        right = self.fit([b for _, b in rows], TEXT, 23, W - EDGE - 12 - column)
        step = min(54, (self.y - 40) / len(rows))
        for i, (a, b) in enumerate(rows):
            self.y -= step
            self.box(EDGE, self.y + 3, WIDE, step - 6, INK, 8)
            self.text(EDGE + 18, self.y + step / 2 - 7, a, left, CODE, LIME)
            self.text(column, self.y + step / 2 - 7, b, right, TEXT, PAPER)
        self.y -= 14

    def flow(self, rows):
        gap, height = 34, 176
        w = (WIDE - gap * (len(rows) - 1)) / len(rows)
        self.y -= height + 10
        for i, (a, b) in enumerate(rows):
            x, last = EDGE + i * (w + gap), i == len(rows) - 1
            self.box(x, self.y, w, height, LIME if last else INK)
            fg = INK if last else PAPER
            for j, row in enumerate(simpleSplit(a, HEAD, 25, w - 24)):
                self.text(x + 14, self.y + height - 38 - 28 * j, row, 25, HEAD, fg)
            for j, row in enumerate(reversed(simpleSplit(b, TEXT, 20, w - 24))):
                self.text(x + 14, self.y + 18 + 24 * j, row, 20, TEXT, fg)
            if not last:
                self.arrow(x + w + 4, self.y + height / 2, x + w + gap - 5, self.y + height / 2)
        self.y -= 26

    def trial(self, rows):
        versions, middle, results = rows[:3], rows[3], rows[4:]
        height, top = 74, self.y - 6
        bottom = top - 3 * height - 24
        center = (top + bottom) / 2
        for i, (a, b) in enumerate(versions):
            y = top - height * (i + 1) - 12 * i
            self.box(EDGE, y, 300, height, INK)
            self.text(EDGE + 16, y + 42, a, 24, CODE, LIME)
            self.text(EDGE + 16, y + 16, b, 20, TEXT, PAPER, 280)
            self.arrow(354, y + height / 2, 392, center + (1 - i) * 22)
        self.box(400, center - 56, 200, 112, LIME)
        self.text(500, center + 8, middle[0], 27, HEAD, INK, middle=True)
        self.text(500, center - 24, middle[1], 20, TEXT, INK, middle=True)
        for i, (a, b) in enumerate(results):
            y = center + 18 if i == 0 else center - 112
            self.box(656, y, W - EDGE - 656, 94, SAGE if i == 0 else RED)
            self.text(672, y + 56, a, 25, HEAD, INK)
            for j, row in enumerate(simpleSplit(b, TEXT, 20, 228)):
                self.text(672, y + 32 - 22 * j, row, 20, TEXT, INK)
            self.arrow(606, center + (12 if i == 0 else -12), 648, y + 47)
        self.y = bottom - 12

    def steps(self, rows):
        w = WIDE / len(rows)
        self.y -= 64
        self.c.setStrokeColor(HexColor(GREEN))
        self.c.setLineWidth(5)
        self.c.line(EDGE + w / 2, self.y, W - EDGE - w / 2, self.y)
        for i, (number, name) in enumerate(rows):
            x, bad = EDGE + w * (i + .5), number == "3"
            self.c.setFillColor(HexColor(RED if bad else INK))
            self.c.circle(x, self.y, 27, fill=1, stroke=0)
            self.text(x, self.y - 9, number, 25, HEAD, INK if bad else LIME, middle=True)
            self.text(x, self.y - 56, name, 19, CODE, INK, w, middle=True)
        self.y -= 84

    def columns(self, rows):
        (left, right), body = rows[0], rows[1:]
        w = (WIDE - 24) / 2
        size = self.fit([c for row in body for c in row], CODE, 23, w - 32)
        height = 56 + 37 * len(body)
        self.y -= height
        for x, name, tint, fg, cells in ((EDGE, left, INK, RED, [r[0] for r in body]),
                                         (EDGE + w + 24, right, GREEN, LIME, [r[1] for r in body])):
            self.box(x, self.y, w, height, tint)
            self.text(x + 16, self.y + height - 34, name, 25, HEAD, PAPER)
            for i, cell in enumerate(cells):
                self.text(x + 16, self.y + height - 74 - 37 * i, cell, size, CODE, fg if cell[:1] in "<=>d" else PAPER)
        self.y -= 14

    def bullets(self, rows):
        for row in rows:
            self.y -= 48
            self.box(EDGE, self.y + 3, 12, 26, RED, 3)
            self.text(EDGE + 30, self.y + 6, row, 28, TEXT, self.fg)
        self.y -= 18

    def picture(self, path):
        path, _, top = path.partition("#")
        top = int(top or 0)
        with Image.open(ROOT / path) as image:
            image = image.convert("RGB")
            room_w, room_h = WIDE, self.y - 36
            crop = image.crop((0, top, image.width, top + round(image.width * room_h / room_w)))
            data = io.BytesIO()
            crop.quantize(64).save(data, "PNG")
        self.c.drawImage(ImageReader(data), EDGE, 30, room_w, room_h)
        self.y = 40


def split(body):
    return [tuple(cell.strip() for cell in line.split("|", 1)) for line in body.splitlines()]


def draw(slide, body):
    at = 0
    first = slide.y
    body = re.sub(r"\n\n+", "\n", body)
    while at < len(body):
        if slide.y != first:
            slide.y -= slide.gap
        if fence := FENCE.match(body, at):
            kind, _, text = fence.groups()
            shape = {"flow": slide.flow, "trial": slide.trial, "steps": slide.steps, "columns": slide.columns,
                     "commands": slide.pairs, "refs": slide.pairs}.get(kind)
            if shape:
                shape(split(text))
            else:
                slide.code(text.splitlines(), kind)
            at = fence.end() + 1
            continue
        line, _, _ = body[at:].partition("\n")
        at += len(line) + 1
        if line.startswith("- "):
            rows = [line[2:]]
            while body.startswith("- ", at):
                line, _, _ = body[at:].partition("\n")
                at += len(line) + 1
                rows.append(line[2:])
            slide.bullets(rows)
        elif picture := re.fullmatch(r"!\[.*?\]\((.*?)\)", line):
            slide.picture(picture[1])
        elif link := re.fullmatch(r"\[(.*?)\]\((.*?)\)", line):
            slide.y -= 38
            slide.text(EDGE, slide.y, link[1] + " →", 26, HEAD, LIME if slide.dark else GREEN)
            slide.c.linkURL(link[2], (EDGE, slide.y - 6, W - EDGE, slide.y + 26))
        else:
            slide.prose(line)


def deck():
    c = Canvas(str(ROOT / "deck.pdf"), pagesize=(W, H), invariant=1)
    c.setTitle("spruce: two agents, one price")
    c.setAuthor("spruce")
    everything = pages()
    for number, page in enumerate(everything, 1):
        slide = Slide(c, page.id in ("opening", "install"))
        slide.text(EDGE, 500, "spruce", 20, HEAD, LIME if slide.dark else GREEN)
        slide.text(EDGE, 446, page.title, slide.fit([page.title], HEAD, 46, WIDE, 40), HEAD, slide.fg)
        slide.y = 424
        # Once off the paper, to see how much room is left; then for good, with that room between the blocks.
        for slide.big in (30, 28, 26, 24, 22):
            blank = Slide(Canvas(io.BytesIO(), pagesize=(W, H)), slide.dark)
            blank.y, blank.big = slide.y, slide.big
            draw(blank, page.body)
            if blank.y >= 24:
                break
        slide.gap = max(0, min(26, (blank.y - 40) / 4))
        draw(slide, page.body)
        if page.id == "opening":
            branches(c, 62, 70, .6)
            slide.text(190, 58, "shop/pricing.py", 34, CODE, LIME)
        if slide.y < 14:
            raise ValueError(f"{page.id}: {14 - slide.y:.0f} points too much on the slide")
        slide.box(0, 0, W * number / len(everything), 7, GREEN if not slide.dark else LIME, 0)
        c.showPage()
    c.save()


def branches(c, x, y, scale=1):
    c.saveState()
    c.translate(x, y)
    c.scale(scale, scale)
    for start, tint in [(65, LIME), (-65, RED)]:
        c.setStrokeColor(HexColor(tint))
        c.setLineWidth(7)
        path = c.beginPath()
        path.moveTo(0, start)
        path.curveTo(80, start, 82, 0, 157, 0)
        c.drawPath(path)
        c.setFillColor(HexColor(tint))
        c.circle(0, start, 9, fill=1, stroke=0)
    c.setFillColor(HexColor(PAPER))
    c.circle(157, 0, 11, fill=1, stroke=0)
    c.restoreState()


def thumb(key):
    buffer = io.BytesIO()
    c = Canvas(buffer, pagesize=(W, H), invariant=1)
    a, b, sub = (ROOT / f"thumbnails/{key}.md").read_text().splitlines()
    dark = key == "collision"
    slide = Slide(c, dark)
    if not dark:
        slide.box(0, 0, W, H, LIME, 0)
    slide.text(55, 460, "spruce", 34, HEAD, slide.fg)
    for y, line in ((315, a), (204, b)):
        slide.text(48, y, line[2:], 98, HEAD, slide.fg)
    slide.text(55, 78, sub, 47, CODE, LIME if dark else GREEN)
    if dark:
        branches(c, 720, 250, 1.1)
    else:
        slide.box(730, 110, 30, 304, GREEN)
        slide.box(730, 110, 150, 30, GREEN)
    c.save()
    with pymupdf.open(stream=buffer.getvalue(), filetype="pdf") as doc:
        doc[0].get_pixmap(matrix=pymupdf.Matrix(4 / 3, 4 / 3)).save(ROOT / f"thumbnails/{key}.png")


if __name__ == "__main__":
    deck()
    for name in ("collision", "provenance"):
        thumb(name)
    for lang in LANGUAGES:
        for name, text in ((f"narration-{lang}.md", staged(lang)), (f"youtube-{lang}.md", chaptered(lang))):
            (ROOT / name).write_text(text)
    (ROOT / "manifest.json").write_text(json.dumps(manifest(), indent=1, ensure_ascii=False) + "\n")
    with pymupdf.open(ROOT / "deck.pdf") as doc:
        rows = -(-len(doc) // 3)
        sheet = Image.new("RGB", (1440, rows * 272), "white")
        for i, page in enumerate(doc):
            image = page.get_pixmap().pil_image()
            sheet.paste(ImageOps.contain(image, (474, 266)), (480 * (i % 3), 272 * (i // 3)))
        sheet.quantize(128).save(ROOT / "evidence/overview.png", optimize=True)
