Release: Python wheels, attached to the release and published to PyPI

What:
- The release workflow builds the Python bindings: an abi3 wheel (Python 3.9+) for manylinux x86_64 and aarch64
  (native runners, maturin's manylinux container) and macOS arm64 and x86_64, plus the sdist. They are attached to
  the GitHub release next to the CLI archives, and a `pypi` job publishes them to PyPI as `spruce-vcs` by trusted
  publishing (no token), after the GitHub release exists.
- RELEASING.md: what the workflow now does, and the one-time PyPI setup (a trusted publisher for `spruce-vcs`
  pointing at release.yml with environment `pypi`, and that environment in the repository settings).

Checked:
- The workflow parses (jobs build, wheels, sdist, pypi, release; pypi after wheels, sdist and release).
- `maturin sdist` builds and carries spruce-vcs-core's sources; a wheel built from that sdist in
  ghcr.io/pyo3/maturin (manylinux2014 x86_64) installs on Ubuntu 24.04 / Python 3.12 and runs init, start, commit
  and journal_record(keep=True).
- The workflow itself has not run yet: it runs on the next tag.

Left: the one-time PyPI trusted publisher and the `pypi` environment (the owner's accounts); the first tag.