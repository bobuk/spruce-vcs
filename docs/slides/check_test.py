"""Wrong packages that the checks have to refuse. Run directly with python3."""
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
from slide_environment import ensure_render_dependencies

if __name__ == "__main__":
    ensure_render_dependencies()

from PIL import Image, ImageDraw, ImageFont, PngImagePlugin

import check
import clips
from demo import replay
from timeline import narration


class PackageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "slides"
        shutil.copytree(check.ROOT, self.root)

    def change(self, file, old, new):
        path = self.root / file
        text = path.read_text()
        self.assertIn(old, text)
        path.write_text(text.replace(old, new, 1))

    def refused(self, why, mode=check.artifacts):
        with self.assertRaisesRegex(ValueError, why):
            mode(self.root)

    def test_missing_scene(self):
        self.change("evidence/session.json", '"scene": "setup"', '"scene": "missing"')
        self.refused("scene inventory")

    def test_excerpt(self):
        self.change("evidence/session.json", "would conflict in", "would be fine in")
        self.refused("excerpt source")

    def test_excerpt_order(self):
        self.change("deck.md", "also changes shop/pricing.py:\nmerging it with yours would conflict in",
                    "merging it with yours would conflict in\nalso changes shop/pricing.py:")
        self.refused("excerpt source")

    def test_incorrect_timing(self):
        self.change("narration-ru.md", "> 00:00 ·", "> 00:07 ·")
        self.refused("stale times in narration-ru")

    def test_running_time_of_each_language(self):
        for lang in check.LANGUAGES:
            path = self.root / f"narration-{lang}.md"
            text = path.read_text()
            spoken = [p for parts in narration(lang, self.root).values() for p in parts]
            short = text
            for paragraph in spoken:
                short = short.replace(paragraph, "Word.", 1)
            # The other language is as it was, so with a short one the video as a whole still fits.
            for changed in (short, text.replace(spoken[0], spoken[0] + " word" * 100, 1)):
                path.write_text(changed)
                self.refused(f"running time of narration-{lang}")
            path.write_text(text)

    def test_a_beat_without_words(self):
        self.change("narration-ru.md", "Из основной папки — merge.", "\n\nИз основной папки — merge.\n\n")
        self.refused("landing needs 4 paragraph")

    def test_recording_of_another_session(self):
        self.change("casts/undo.cast", "undid", "Undid")
        self.refused("not of this session")

    def test_stale_clip(self):
        # The same words at the same time, in another colour: only the picture is old.
        self.change("casts/why.cast", '{"version": 2', '{"version":  2')
        self.refused("stale why.mp4")

    def test_failed_live_assertion(self):
        self.change("demo/agent.py", "subtotal(cart) - discount(cart)", "subtotal(cart)")
        with patch.object(replay, "HERE", self.root / "demo"):
            self.refused("exit 1|one warning", check.replay)

    def test_changed_behaviour(self):
        self.change("evidence/session.json", "pulled main into delivery", "left delivery alone")
        self.refused("capture mismatch.*spruce merge discount", check.replay)

    def test_secret_in_transcript(self):
        self.change("evidence/session.json", "Tea shop", "token " + "ghp_" + "X" * 30)
        with self.assertRaisesRegex(ValueError, "privacy match in session.json"):
            check.look(self.root / "evidence/session.json")

    def identity(self, size):
        image = Image.new("RGB", size, "white")
        ImageDraw.Draw(image).text((40, 35), "guest" + "@" + "example.org", font=ImageFont.load_default(size=54), fill="black")
        return image

    def test_raster_identity(self):
        path = self.root / "thumbnails/provenance.png"
        self.identity((880, 150)).save(path)
        with self.assertRaisesRegex(ValueError, "privacy match in provenance.png"):
            check.look(path)

    def test_identity_in_a_video(self):
        folder = self.root / "frames"
        folder.mkdir()
        pictures, seconds = clips.write_list(folder, [(self.identity((1280, 720)), 8)])
        clips.encode([pictures], self.root / "clips/why.mp4", seconds)
        with self.assertRaisesRegex(ValueError, "privacy match in why.mp4"):
            check.look(self.root / "clips/why.mp4")

    def test_png_metadata(self):
        path = self.root / "thumbnails/collision.png"
        with Image.open(path) as image:
            meta = PngImagePlugin.PngInfo()
            meta.add_text("author", "unknown" + "@" + "example.org")
            image.save(path, pnginfo=meta)
        with self.assertRaisesRegex(ValueError, "privacy match in collision.png"):
            check.look(path)


if __name__ == "__main__":
    unittest.main()
