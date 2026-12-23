"""Small fixed-layout Markdown exporter. Keep screen text selectable."""
from deck_source import ROOT, pages
from slide_environment import ensure_render_dependencies
import re

if __name__ == "__main__":
    ensure_render_dependencies()

import pymupdf
from PIL import Image, ImageOps
from reportlab.pdfgen.canvas import Canvas
from reportlab.lib.colors import HexColor
from reportlab.lib.utils import simpleSplit

W, H = 960, 540
INK, PAPER, GREEN, LIME, RED = "#102C27", "#F5F2E8", "#21584D", "#BDEB84", "#F39B78"


def color(c, value):
    c.setFillColor(HexColor(value))


def words(c, x, y, string, size, face, tint):
    if c.stringWidth(string, face, size) > W - x - 40:
        raise ValueError(f"Text exceeds slide width: {string}")
    color(c, tint)
    c.setFont(face, size)
    c.drawString(x, y, string)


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
        color(c, tint)
        c.circle(0, start, 9, fill=1, stroke=0)
    color(c, PAPER)
    c.circle(157, 0, 11, fill=1, stroke=0)
    c.restoreState()


def background(c, tint):
    color(c, tint)
    c.rect(0, 0, W, H, fill=1, stroke=0)


def deck():
    c = Canvas(str(ROOT / "deck.pdf"), pagesize=(W, H), invariant=1)
    c.setTitle("Two agents, one file")
    c.setAuthor("spruce")
    for number, (key, title, body) in enumerate(pages((ROOT / "deck.md").read_text()), 1):
        dark = key in ("opening", "install")
        background(c, INK if dark else PAPER)
        fg = PAPER if dark else INK
        words(c, 48, 480, "spruce", 26, "Helvetica-Bold", LIME if dark else GREEN)
        words(c, 48, 378, title, 53 if len(title) < 30 else 49, "Helvetica-Bold", fg)
        y = 321
        for line in body.split("```")[0].strip().splitlines():
            for row in simpleSplit(line, "Helvetica", 26, 860):
                words(c, 49, y, row, 26, "Helvetica", fg)
                y -= 34
        blocks = re.findall(r"```\w*\n(.*?)\n```", body, re.S)
        if blocks:
            rows = "\n\n".join(blocks).splitlines()
            size = min(32, 830 / (.6 * max(map(len, rows))))
            leading = min(36, 174 / len(rows))
            top = y - 2
            color(c, GREEN if dark else INK)
            c.roundRect(48, top - leading * len(rows) - 25, 864, leading * len(rows) + 25, 10, fill=1, stroke=0)
            for i, row in enumerate(rows):
                words(c, 66, top - leading * (i+1), row, min(size, leading-2), "Courier-Bold", LIME)
        if key == "opening":
            branches(c, 62, 70, .52)
            words(c, 185, 57, "simple.py", 42, "Courier-Bold", LIME)
        if key == "install":
            label, url = re.search(r"\[(.*?)\]\((.*?)\)", body).groups()
            words(c, 50, 100, label, 30, "Helvetica-Bold", LIME)
            c.linkURL(url, (48, 96, 330, 130))
        color(c, GREEN)
        c.rect(0, 0, W*number/10, 7, fill=1, stroke=0)
        c.showPage()
    c.save()


def thumb(key):
    import io
    buf = io.BytesIO()
    c = Canvas(buf, pagesize=(W, H), invariant=1)
    a, b, sub = (ROOT / f"thumbnails/{key}.md").read_text().splitlines()
    dark = key == "collision"
    background(c, INK if dark else LIME)
    fg = PAPER if dark else INK
    words(c, 55, 460, "spruce", 34, "Helvetica-Bold", fg)
    for y, line in ((315, a), (204, b)):
        words(c, 48, y, line[2:], 102, "Helvetica-Bold", fg)
    words(c, 55, 78, sub, 47, "Courier-Bold", LIME if dark else GREEN)
    if dark:
        branches(c, 690, 250, 1.15)
    else:
        color(c, GREEN)
        c.roundRect(700, 110, 30, 304, 12, fill=1, stroke=0)
        c.roundRect(700, 110, 150, 30, 12, fill=1, stroke=0)
    c.save()
    with pymupdf.open(stream=buf.getvalue(), filetype="pdf") as doc:
        doc[0].get_pixmap(matrix=pymupdf.Matrix(4/3, 4/3)).save(ROOT / f"thumbnails/{key}.png")


if __name__ == "__main__":
    deck()
    for name in ("collision", "provenance"):
        thumb(name)
    with pymupdf.open(ROOT / "deck.pdf") as doc:
        sheet = Image.new("RGB", (640, 5*180), "white")
        for i, page in enumerate(doc):
            img = page.get_pixmap().pil_image()
            sheet.paste(ImageOps.contain(img, (316, 176)), (320*(i%2), 180*(i//2)))
        sheet.save(ROOT / "evidence/overview.png")
        doc[6].get_pixmap().save(ROOT / "evidence/detail.png")
