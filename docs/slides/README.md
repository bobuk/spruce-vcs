# Two agents, one file

Open [deck.pdf](deck.pdf) in a PDF viewer in landscape presentation mode. The English cut runs **6:36** and the Russian cut **6:40**, including the marked holds. Choose one voice track and its corresponding chapter sheet. Both use the same ten slides.

| Language | Read aloud | Title, description, chapters and cover choices |
| --- | --- | --- |
| English | [Narration](narration-en.md) | [YouTube kit](youtube-en.md) |
| Русский | [Дикторский текст](narration-ru.md) | [Материалы для YouTube](youtube-ru.md) |

## Edit and export

Edit [deck.md](deck.md) in any text editor. Each horizontal rule begins a page. Keep the comment ID, heading, body, fenced excerpts and final quickstart link. The narrow Markdown dialect is rendered by [render.py](render.py). The editable [collision](thumbnails/collision.md) and [provenance](thumbnails/provenance.md) covers share its vector drawing code. Export recreates the PDF, both 1280 × 720 covers, a contact sheet and a full-size detail. The exporter uses built-in PDF fonts and a fixed PDF creation date.

Run the commands below from the repository root with Python 3.10+ and Git 2.38+. Export, artifact inspection, privacy inspection and their negative tests use the versions in [requirements.txt](requirements.txt). If the current interpreter lacks the pins, the entry points use uv to provision an isolated Python 3.12 environment. The first setup needs the wheels and interpreter available locally or a network connection. Alternatively, activate a virtual environment and run `python -m pip install -r docs/slides/requirements.txt`. Privacy inspection also requires Tesseract with English trained data.

Replay uses the Python standard library, sh, cat, system python3 and a locally built spruce with Python structural merges enabled. It finds the debug binary under the workspace Cargo target directory. Set `SPRUCE_BIN` to select a different build. Once built, replay runs offline without uv or rendering dependencies.

```sh
cargo build --locked -p spruce-vcs
docs/slides/export.sh
python3 docs/slides/check.py artifacts
python3 docs/slides/check.py replay
python3 docs/slides/check.py privacy
python3 docs/slides/check_test.py
```

## Replay the terminal scenes

Use the binary built from spruce-vcs revision `d250cdcd7dc83ac736182370006b5bcc3131b348`, version 0.9.2. The retained capture used Git 2.53.0 on Linux. For a readable full transcript run `python demo/replay.py` from docs/slides. Each run allocates a fresh temporary directory, local seed clone, bare server, disposable home, synthetic Git identity, fixed commit dates and file-only Git transport. No login or model is involved. Both agents run through spruce agent run and the actual installed hooks. The demo selects manual landing and disables automatic pulls so that the structural result is visible at an explicit pull. The personal config sets journal.push to "none" before initialization. All demo writes and local deliveries happen under the temporary root.

The educational fixture consists of two unmodified upstream files: src/sample/simple.py (copied as simple.py) and LICENSE.txt (MIT, copyright PyPA). This is an extract for the arithmetic lesson. It omits the package scaffolding and upstream history. [Immutable source tree](https://github.com/pypa/sampleproject/tree/621e4974ca25ce531773def586ba3ed8e736b3fc) · [Retained license](demo/fixture/LICENSE.txt).

[Preparation and commands](demo/replay.py) and the [scripted agent](demo/agent.py) are the complete scenario. The first run finished before excerpt selection. [Session capture](evidence/session.json) contains the ordered working directory, command, status and combined output. The bare server read at the end checks the exact file. All commands exit zero except the deliberate git merge-file probe (one). [Manifest](manifest.json) maps every displayed excerpt row to a zero-based record and one-based source line or the installation reference. The opening uses a flash-forward to the two writes. The installation command comes from the README and is an instruction for viewers.

Replay compares the entire capture, with only these substitutions:

- The freshly allocated absolute path becomes `<DEMO>`. All relative filenames are retained.
- The two JSON why event times and the displayed why session minute are volatile.
- The before/after snapshot object IDs in the undo status are volatile.

Fixed commit dates keep other commit IDs stable. Warnings, tasks, prompts, steps, exit codes and file contents must match. See the [merge policy](../configuration.md#code-merges-by-declarations), [post-write event handler](../../crates/spruce-vcs/src/agent.rs), [collision probe](../../crates/spruce-vcs/src/collide.rs) and [undo tests](../../crates/spruce-vcs/tests/undo.rs).

## Before recording

Read the [editorial and visual review](evidence/review.md). On a phone, check the deck and covers without zooming, including the long prompt and undo command. Confirm the style suits the intended channel. Inspect the final PDF, covers, scripts, captures and metadata for personal details, machine names, private addresses and secrets. OCR and pattern checks can miss identifying details a person would recognize. Record the voice and screen, edit and publish only after that review.
