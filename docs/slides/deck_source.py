"""Markdown format shared by the exporter and artifact check."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def pages(source):
    for part in source.strip().split("\n---\n"):
        label, title, body = part.strip().split("\n", 2)
        yield re.fullmatch(r"<!-- (\w+) -->", label)[1], title.removeprefix("# "), body.strip()
