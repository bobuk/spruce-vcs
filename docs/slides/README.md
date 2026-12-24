# The spruce video: slides, screencasts and scripts

**Начните отсюда:**

1. [clips/rough-cut-ru.mp4](clips/rough-cut-ru.mp4): весь ролик начерно, 7:57. Слайды и записи терминала идут подряд, текст рассказа внизу кадра. Звука нет.
2. [narration-ru.md](narration-ru.md): текст рассказа целиком. Над каждым абзацем время и то, что сейчас на экране.
3. [Скринкасты](clips): шесть записей терминала и браузера для монтажа.
4. [deck.pdf](deck.pdf): слайды. [youtube-ru.md](youtube-ru.md): название, описание и главы.

In English: [narration-en.md](narration-en.md) and [youtube-en.md](youtube-en.md) belong to the same slides, clips and times.

## The story

A tea shop in Python and two agents. One adds a discount, the other a delivery fee, and both change `total()`.

| Clip | Commands | What the slides around it explain |
|---|---|---|
| [setup](clips/setup.mp4) | `init`, `start`, `agent install`, `finish`, `merge` | One task, one folder, one commit |
| [agents](clips/agents.mp4) | `agent run` twice, `worktree`, `branch` | The trial merge behind the warning |
| [undo](clips/undo.mp4) | `journal`, `journal diff`, `undo --step`, `commit` | Each step is a commit |
| [landing](clips/landing.mp4) | `finish`, `merge`, the main that arrives by itself | Merging by declaration, not by line |
| [why](clips/why.mp4) | `why FILE:LINE`, `search`, `log` | Where it is all kept in git |
| [viewer](clips/viewer.mp4) | `serve` | Everyday commands, and what spruce does not do |

The clips are 1920 × 1080 without sound, and last as long as their paragraphs take to read. Freeze a picture for a slower voice.

**What is real.** The commands are typed into a real bash and answered by spruce 0.10.0; the hooks are those of `spruce agent install claude`. The agent is a [script](demo/agent.py) without a model, and the clips say so on every picture. The keystrokes and pauses are timed for the video. The viewer clip is made of screenshots of its pages. The project's settings say that people land; a new project of `spruce init` lets registered agents land too.

## Change something

| To change | Edit | Then |
|---|---|---|
| Slides | [deck.md](deck.md) | `docs/slides/export.sh` |
| Spoken text | the plain paragraphs of the narration files | `docs/slides/export.sh`: it sets all times again |
| What is typed, captions, bright rows | [demo/scenes.py](demo/scenes.py) | `docs/slides/export.sh --record` |
| What the agent does | [demo/agent.py](demo/agent.py) | `docs/slides/export.sh --record` |

A clip is cut into beats. Each beat has one paragraph in each language, and lasts as long as the slower of them. The scripts, each alone and the video as a whole, have to stay between 6 and 8 minutes. A quoted row on a slide has to be in [what the commands printed](evidence/session.json), or the export stops. [manifest.json](manifest.json) has the timeline and the source of every quoted row.

Run from the repository root, with Git 2.38+ and `uv` (or the versions of [requirements.txt](requirements.txt) in a virtual environment):

```sh
cargo build --locked -p spruce-vcs             # or set SPRUCE_BIN
docs/slides/export.sh                          # about a minute
python3 docs/slides/check.py artifacts         # everything is there, fits together and is up to date
python3 docs/slides/check.py replay            # spruce still prints what the video shows
python3 docs/slides/check.py privacy           # needs tesseract
python3 docs/slides/check_test.py
python3 docs/slides/demo/replay.py             # read the whole session in your terminal
```

`--record` also needs a headless Chrome for the viewer: set `CHROME`, or have the one Playwright installs. The demo lives in a new folder under `/tmp`, with a home of its own, a folder as the server and `journal.push = "none"`; it uses no account and no network, and is removed afterwards. The [recordings](casts) are asciicast files: `asciinema play docs/slides/casts/undo.cast`. The replay check ignores object ids, the clock and how long the tests took, and nothing else.

## Before you publish

Watch the rough cut on a phone, and look through the clips and texts for anything personal: the automatic scan can miss what a person would notice. [What was looked at so far](evidence/review.md). Two covers: [collision](thumbnails/collision.png), [provenance](thumbnails/provenance.png).
