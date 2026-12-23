"""Use the pinned rendering environment when invoked from plain python3."""
from importlib.metadata import PackageNotFoundError, version
import os
from pathlib import Path
import shutil
import sys


def ensure_render_dependencies():
    requirements = Path(__file__).with_name("requirements.txt")
    pins = (line.split("==") for line in requirements.read_text().splitlines())
    try:
        if all(version(package) == pin for package, pin in pins):
            return
    except PackageNotFoundError:
        pass

    uv = shutil.which("uv")
    if uv is None:
        raise SystemExit("Install uv or install the packages in docs/slides/requirements.txt in a virtual environment.")
    os.execv(uv, [uv, "run", "--isolated", "--no-project", "--python", "3.12",
                  "--with-requirements", str(requirements), "python", *sys.argv])
