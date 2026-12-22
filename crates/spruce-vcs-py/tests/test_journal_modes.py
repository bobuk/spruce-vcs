"""Where journals go (`journal.mode`), through the Python bindings: recording, explicit push overrides, reads and
restores from a named source, and that nothing of a private journal gets into the project's repositories.

Run (from the repository root): crates/spruce-vcs-py/test-journal-modes.sh
"""

import os
import re
import subprocess
from pathlib import Path

import pytest

import spruce

SPRUCE = os.environ.get("SPRUCE_BIN", "spruce")
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_CONFIG_COUNT": "1",
    "GIT_CONFIG_KEY_0": "core.fsmonitor",
    "GIT_CONFIG_VALUE_0": "false",
    "GIT_AUTHOR_NAME": "Py Test",
    "GIT_AUTHOR_EMAIL": "py@example.com",
    "GIT_COMMITTER_NAME": "Py Test",
    "GIT_COMMITTER_EMAIL": "py@example.com",
}
PRIVATE = ["local", "remote"]


def git(d, *args):
    return subprocess.run(["git", *args], cwd=d, check=True, capture_output=True).stdout


def objects(d):
    """Every object, reachable or not, and the names of the refs."""
    return git(d, "cat-file", "--batch-all-objects", "--batch") + git(d, "for-each-ref")


class World:
    def __init__(self, tmp):
        self.app, self.origin, self.journal = tmp / "app", tmp / "origin.git", tmp / "journal.git"
        git(tmp, "init", "-q", "--bare", "-b", "main", str(self.journal))
        self.app.mkdir()
        subprocess.run([SPRUCE, "init", "--create-remote", str(self.origin)], cwd=self.app, check=True, capture_output=True)
        (self.app / ".git/spruce").mkdir(exist_ok=True)

    def set(self, mode, extra=""):
        text = f'[journal]\nmode = "{mode}"\n{extra}\n'
        if mode == "remote":
            text += f'remote = "{self.journal}"\n'
        (self.app / ".git/spruce/config.toml").write_text(text)

    def open(self, **kw):
        return spruce.Repo(self.app, name="Py Test", email="py@example.com", **kw)

    def assert_clean(self, *markers):
        for d in (self.app, self.origin):
            data = objects(d)
            assert b"refs/spruce/journal" not in data and b"/journal/" not in git(d, "for-each-ref")
            for m in markers:
                assert m.encode() not in data, f"{m} in {d}"


@pytest.fixture
def world(tmp_path, monkeypatch):
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    monkeypatch.setenv("HOME", str(tmp_path))
    return World(tmp_path)


def record(w, repo, session, text, **files):
    for name, body in files.items():
        (w.app / f"{name}.txt").write_text(body)
    e = repo.journal_record(session, "tool", "a step", data={"output": text}, worktree=w.app)
    for name in files:
        (w.app / f"{name}.txt").unlink()
    return e


@pytest.mark.parametrize("mode", ["normal", *PRIVATE])
def test_record_diff_restore(world, mode):
    world.set(mode)
    repo = world.open()
    record(world, repo, "run-1", "PY-OUTPUT", scratch="PY-SNAPSHOT\n")
    record(world, repo, "run-1", "second")
    source = repo.journal_source("run-1")
    assert re.fullmatch({"remote": r"remote-[0-9a-f]{12}"}.get(mode, mode), source)
    assert [s["id"] for s in repo.journal_sources() if s["active"]] == [source]
    assert repo.journal_sessions() == ["run-1"]
    assert repo.journal_sessions(source=source) == [f"{source}:run-1"]
    assert [e["seq"] for e in repo.journal("run-1")] == [1, 2]
    assert repo.journal("run-1", source=source) == repo.journal(f"{source}:run-1")
    d = repo.journal_diff("run-1", 1, source=source)
    assert "+PY-SNAPSHOT" in d["diff"] and d["source"] == source
    r = repo.restore_step("run-1", 1, source=source)
    assert (world.app / "scratch.txt").read_text() == "PY-SNAPSHOT\n"
    assert (r["source"], r["undo_session"].split(":")[-1]) == (source, "run-1")
    repo.restore_step(r["undo_session"], r["undo_step"])
    assert not (world.app / "scratch.txt").exists()
    r = repo.restore_step("run-1", 1, paths=["scratch.txt"])
    assert r["paths"] == ["scratch.txt"] and (world.app / "scratch.txt").exists()
    if mode == "normal":
        assert b"PY-SNAPSHOT" in objects(world.app)
    else:
        world.assert_clean("PY-OUTPUT", "PY-SNAPSHOT")


@pytest.mark.parametrize("mode", PRIVATE)
def test_explicit_push_never_reaches_the_project(world, mode):
    world.set(mode, 'push = "none"')
    record(world, world.open(), "run-1", "PY-OUTPUT", scratch="PY-SNAPSHOT\n")
    for policy, there in (("none", False), ("metadata", False), ("all", mode == "remote")):
        repo = world.open(journal_push=policy)
        v = repo.journal_push()
        assert v.get("error") is None and v["source"] == repo.journal_source("run-1")
        assert v["pushed"] == (mode == "remote" and policy != "none")
        assert (b"PY-OUTPUT" in objects(world.journal)) == there
        world.assert_clean("PY-OUTPUT", "PY-SNAPSHOT")
    # and with a task that is pushed and merged
    repo.start("A task", name="t1")
    record(world, repo, "run-1", "on the task")
    (world.app / "code.txt").write_text("code\n")
    repo.finish("A task")
    repo.merge("t1")
    world.assert_clean("PY-OUTPUT", "PY-SNAPSHOT", "Spruce-Journal")
    assert b"code.txt" in git(world.origin, "ls-tree", "main")


def test_sources_after_a_change_of_mode(world):
    ids = []
    for n, mode in enumerate(["normal", "local", "remote"]):
        world.set(mode)
        repo = world.open()
        record(world, repo, f"run-{n}", mode, side=f"{mode}\n")
        ids.append(repo.journal_source(f"run-{n}"))
    assert len(set(ids)) == 3
    assert sorted(repo.journal_sessions()) == ["run-0", "run-1", "run-2"]
    # not continued, but read and restored where they are
    for n, source in enumerate(ids[:2]):
        with pytest.raises(spruce.SpruceError) as e:
            repo.journal_record(f"run-{n}", "tool", "more")
        assert e.value.slug == "session_source"
        assert len(repo.journal(f"run-{n}", source=source)) == 1
        r = repo.restore(step=1, session=f"run-{n}", journal_source=source)
        assert (world.app / "side.txt").read_text() == f"{['normal', 'local'][n]}\n"
        assert repo.journal_source(r["undo_session"]) == ids[2]
        repo.restore_step(r["undo_session"], r["undo_step"])
        assert not (world.app / "side.txt").exists()
    with pytest.raises(spruce.SpruceError) as e:
        repo.journal("run-0", source="local")
    assert e.value.kind == "not_found"
    with pytest.raises(spruce.SpruceError) as e:
        repo.journal_sessions(source="elsewhere")
    assert e.value.slug == "unknown_source"


def test_bad_configuration_and_failed_exchange(world, tmp_path):
    f = world.app / ".git/spruce/config.toml"
    for text, slug in (
        ('mode = "somewhere"', "journal_mode"),
        ('mode = "remote"', "journal_remote"),
        (f'mode = "remote"\nremote = "{world.origin}"', "journal_remote_is_project"),
        ('mode = "remote"\nremote = "https://me:hunter2hunter2@example.com/j"', "journal_remote"),
    ):
        f.write_text(f"[journal]\n{text}\n")
        repo = world.open(journal_push="all")
        with pytest.raises(spruce.SpruceError) as e:
            repo.journal_record("run-1", "tool", "PY-REFUSED", worktree=world.app)
        assert e.value.slug == slug and "hunter2" not in str(e.value) + repr(e.value.data)
        v = repo.journal_push()
        assert v["pushed"] is False and v["error"] and "hunter2" not in str(v)
        world.assert_clean("PY-REFUSED")
    world.set("remote")
    repo = world.open()
    record(world, repo, "run-1", "PY-OFFLINE")
    world.journal.rename(tmp_path / "away.git")
    assert repo.journal_push()["error"]
    assert repo.take_journal_warnings() and not repo.take_journal_warnings()
    assert [s["pending"] for s in repo.journal_sources() if s["active"]] == [1]
    (tmp_path / "away.git").rename(world.journal)
    assert repo.journal_push()["pushed"]
    assert [s["pending"] for s in repo.journal_sources() if s["active"]] == [0]
    assert b"PY-OFFLINE" in objects(world.journal)


def test_the_readme_example(world):
    readme = Path(__file__).parents[1] / "README.md"
    code = next(b for b in re.findall(r"```python\n(.*?)```", readme.read_text(), re.S) if "journal_sources" in b)
    world.set("local")
    record(world, world.open(), "run-42", "x", scratch="there\n")
    world.set("normal")
    exec(code, {"repo": world.open(), "print": lambda *a: None})
    assert not (world.app / "scratch.txt").exists()
