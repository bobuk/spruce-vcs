"""Tests of the Python bindings against a real repository made by the spruce CLI.

Run (from the repository root): crates/spruce-vcs-py/run-tests.sh
"""

import os
import subprocess
from pathlib import Path

import pytest

import spruce

SPRUCE = os.environ.get("SPRUCE_BIN", "spruce")
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "Py Test",
    "GIT_AUTHOR_EMAIL": "py@example.com",
    "GIT_COMMITTER_NAME": "Py Test",
    "GIT_COMMITTER_EMAIL": "py@example.com",
}


def run(cwd, *args):
    env = {**os.environ, **GIT_ENV}
    return subprocess.run([SPRUCE, *args], cwd=cwd, env=env, check=True, capture_output=True, text=True).stdout


@pytest.fixture
def repo_dir(tmp_path, monkeypatch):
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    run(tmp_path, "init", "app", "--local-main")
    d = tmp_path / "app"
    run(d, "start", "--name", "t1", "Add notes")
    (d / "notes.txt").write_text("first line\nsecond line\n")
    run(d, "finish", "--desc", "Add notes")
    run(d, "merge", "t1")
    return d


def open_repo(d):
    return spruce.Repo(d, name="Py Test", email="py@example.com")


def test_branches_and_branch(repo_dir):
    repo = open_repo(repo_dir)
    assert Path(repo.root).resolve() == repo_dir.resolve()
    assert repo.main == "main"
    names = {b["name"]: b["status"] for b in repo.branches()}
    assert names == {"t1": "merged"}
    b = repo.branch("t1")
    assert b["description"].startswith("Add notes") and b["merged_as"] == repo.log(limit=1)[0]["commit"]


def test_journal_record_and_read(repo_dir):
    repo = open_repo(repo_dir)
    run(repo_dir, "start", "--name", "t2", "More notes")
    for n in range(3):
        (repo_dir / "notes.txt").write_text(f"version {n}\n")
        e = repo.journal_record("py-run", "tool", f"step {n}", data={"turn": n}, agent="pytest", worktree=repo_dir)
        assert e["seq"] == n + 1 and e["branch"] == "t2"
    steps = repo.journal("py-run")
    assert [s["summary"] for s in steps] == ["step 0", "step 1", "step 2"]
    assert steps[2]["data"] == {"turn": 2} and steps[2]["agent"] == "pytest"
    assert "py-run" in repo.journal_sessions()
    d = repo.journal_diff("py-run", 3)
    assert "+version 2" in d["diff"]


def test_ready_and_adopt(repo_dir):
    repo = open_repo(repo_dir)
    run(repo_dir, "start", "--name", "t3", "Third")
    (repo_dir / "c.txt").write_text("c\n")
    run(repo_dir, "commit")
    b = repo.branch_ready("t3", description="Third, done")
    assert b["ready_head"] == b["head"] and b["description"] == "Third, done"
    revs = repo.branch_revisions("t3")
    assert [r["n"] for r in revs] == [1] and revs[0]["head"] == b["head"]
    subprocess.run(["git", "branch", "ext", "main"], cwd=repo_dir, check=True, env={**os.environ, **GIT_ENV})
    a = repo.branch_adopt("ext", "Made elsewhere", external_id="job-7")
    assert a["status"] == "open" and a["external_id"] == "job-7"
    assert {b["name"] for b in repo.branches()} == {"t1", "t3", "ext"}
    ops = repo.op_log()
    assert ops[0]["op"] == "adopt" and ops[1]["op"] == "ready", ops
    undone = repo.op_undo()
    assert undone["undid"] == ops[0]["seq"]
    assert {b["name"] for b in repo.branches()} == {"t1", "t3"}


def test_why_log_verify(repo_dir):
    repo = open_repo(repo_dir)
    o = repo.why("notes.txt", 2)
    assert o["text"].strip() == "second line" and o["branch"] == "t1" and o["commit"]
    log = repo.log(limit=5)
    assert log[0]["branch"] == "t1" and log[0]["title"] == "Add notes"
    report = repo.verify()
    assert report["violations"] == 0 and report["checked"], report


def test_errors(repo_dir):
    repo = open_repo(repo_dir)
    with pytest.raises(spruce.SpruceError) as e:
        repo.branch("no-such-branch")
    assert e.value.slug == "unknown_branch" and e.value.code == 2 and e.value.kind == "not_found"
    assert isinstance(e.value.next, list)
    with pytest.raises(spruce.SpruceError) as e:
        repo.journal_record("", "tool", "x")
    assert e.value.slug == "no_session" and e.value.kind == "usage"
    with pytest.raises(spruce.SpruceError):
        spruce.Repo("/")
    with pytest.raises(ValueError):
        spruce.Repo(repo_dir, name="only a name")


def test_branch_split(repo_dir):
    repo = open_repo(repo_dir)
    run(repo_dir, "start", "--name", "t4", "Two things")
    (repo_dir / "d.txt").write_text("d\n")
    (repo_dir / "e.txt").write_text("e\n")
    run(repo_dir, "commit")
    v = repo.branch_split("t4", ["d.txt"], "Just d", new="t4-d")
    assert v["new"] == "t4-d" and v["moved"] == ["d.txt"] and v["kept"] == ["e.txt"]
    assert not (repo_dir / "d.txt").exists()
    assert repo.branch("t4-d")["split_from"] == "t4"
    run(repo_dir, "lock", "e.txt", "--reason", "mine")
    assert [(l["path"], l["branch"], l["reason"]) for l in repo.locks()] == [("e.txt", "t4", "mine")]
