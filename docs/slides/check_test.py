"""Fault injection for the presentation contract. Run directly with python3."""
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

from slide_environment import ensure_render_dependencies

if __name__ == "__main__":
    ensure_render_dependencies()

from PIL import Image, ImageDraw, ImageFont, PngImagePlugin

import check
from demo import replay


class PackageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "slides"
        shutil.copytree(check.ROOT, self.root)

    def change(self, file, old, new):
        path = self.root/file
        text = path.read_text()
        self.assertIn(old, text)
        path.write_text(text.replace(old, new, 1))

    def test_missing_scene(self):
        self.change("manifest.json", '"collision",', '"missing",')
        with self.assertRaisesRegex(ValueError, "scene inventory"):
            check.artifacts(self.root)

    def test_excerpt(self):
        self.change("evidence/session.json", "conflict in def add_one", "conflict in another declaration")
        with self.assertRaisesRegex(ValueError, "excerpt source"):
            check.artifacts(self.root)

    def test_excerpt_order(self):
        # Line 5 closes "merged", line 10 closes "structural"; the row "]" is a part of both.
        self.change("manifest.json", '"line": 10,\n          "text": "]"', '"line": 5,\n          "text": "]"')
        with self.assertRaisesRegex(ValueError, "excerpt order"):
            check.artifacts(self.root)

    def test_incorrect_timing(self):
        self.change("narration-ru.md", "| 39s", "| 93s")
        with self.assertRaisesRegex(ValueError, "timing/order"):
            check.artifacts(self.root)

    def test_failed_live_assertion(self):
        self.change("demo/agent.py", "1 + number", "number + 1")
        with patch.object(replay, "HERE", self.root/"demo"), self.assertRaisesRegex(ValueError, "post-write warning"):
            check.replay(self.root)

    def test_secret_in_transcript(self):
        self.change("evidence/session.json", "Teaching fixture", "token " + "ghp_" + "X"*30)
        with self.assertRaisesRegex(ValueError, "privacy"):
            check.scan((self.root/"evidence/session.json").read_text(), "session.json")

    def test_raster_identity(self):
        path = self.root/"thumbnails/provenance.png"
        img = Image.new("RGB", (880, 150), "white")
        ImageDraw.Draw(img).text((40, 35), "guest" + "@" + "example.org",
                                 font=ImageFont.load_default(size=54), fill="black")
        img.save(path)
        with self.assertRaisesRegex(ValueError, "privacy match in provenance.png"):
            check.privacy(self.root)

    def test_png_metadata(self):
        path = self.root/"thumbnails/collision.png"
        with Image.open(path) as img:
            meta = PngImagePlugin.PngInfo()
            meta.add_text("author", "unknown"+"@"+"example.org")
            img.save(path, pnginfo=meta)
        with self.assertRaisesRegex(ValueError, "privacy match in collision.png"):
            check.privacy(self.root)


if __name__ == "__main__":
    unittest.main()
