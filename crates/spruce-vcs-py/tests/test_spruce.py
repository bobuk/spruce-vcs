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


def test_journal_record_tree(repo_dir):
    repo = open_repo(repo_dir)
    run(repo_dir, "start", "--name", "t5", "From a tree")
    (repo_dir / "tree.txt").write_text("in the commit\n")
    run(repo_dir, "commit")
    git = lambda *a: subprocess.run(
        ["git", *a], cwd=repo_dir, check=True, capture_output=True, text=True, env={**os.environ, **GIT_ENV}
    ).stdout.strip()
    commit = git("rev-parse", "HEAD")
    e = repo.journal_record("py-tree", "checkpoint", "from a commit", tree=commit)
    assert e["seq"] == 1 and e["branch"] is None and e["changed"]
    assert git("rev-parse", e["snapshot"] + "^{tree}") == git("rev-parse", "HEAD^{tree}") == e["tree"]
    assert git("rev-parse", e["snapshot"] + "^") == git("rev-parse", "HEAD^")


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
    # a squash landing: the task comes from the commit's own trailers, no merge commit
    assert o["branch_from"] == "commit"
    assert "merge_commit" in o and o["merge_commit"] is None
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


IDENT = {"name": "Py Test", "email": "py@example.com"}


@pytest.fixture
def local_repo(tmp_path, monkeypatch):
    """A repository made from Python only: local main, no remote, no CLI."""
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    out = spruce.init(tmp_path / "m", local_main=True, **IDENT)
    assert out["ok"] and out["main_mode"] == "local" and out["remote"] is None
    return spruce.Repo(tmp_path / "m", agent="pytest", **IDENT)


def test_task_lifecycle(local_repo):
    repo = local_repo
    root = Path(repo.root)
    s = repo.start("Threaded lid", name="lid")
    assert s["ok"] and s["branch"] == "lid" and s["recommended_next_commands"]
    (root / "lid.txt").write_text("M60 thread\n")
    c = repo.commit()
    assert c["committed"] and c["files"] == 1
    assert repo.commit()["committed"] is False
    assert repo.desc()["description"] == "Threaded lid"
    assert repo.desc("Threaded lid", append=False)["description"] == "Threaded lid"
    assert repo.desc("- M60 thread", append=True)["description"] == "Threaded lid\n\n- M60 thread"
    st = repo.status()
    assert st["branch"] == "lid" and st["status"] == "open" and st["changes"] == []
    f = repo.finish()
    assert f["ready"] and f["head"] == c["commit"]
    dry = repo.merge("lid", dry_run=True)
    assert dry["ok"]
    m = repo.merge("lid")
    assert m["merged"] == "lid" and repo.branch("lid")["status"] == "merged"
    assert repo.log(limit=1)[0]["title"] == "Threaded lid"
    ops = [o["op"] for o in repo.op_log()]
    assert ops[:5] == ["merge", "finish", "desc", "desc", "commit"], ops
    assert repo.op_log()[0]["args"] == ["merge", "lid"]


def test_switch_pull_conflict(local_repo):
    repo = local_repo
    root = Path(repo.root)
    repo.start("Lid A", name="a")
    (root / "lid.txt").write_text("A\n")
    repo.commit()
    repo.switch(detach=True)
    repo.start("Lid B", name="b")
    (root / "lid.txt").write_text("B\n")
    repo.commit()
    assert repo.switch("a")["ok"] and (root / "lid.txt").read_text() == "A\n"
    repo.ready()
    repo.merge("a")
    repo.switch("b")
    p = repo.pull()
    assert [c["path"] for c in p["conflicts"]] == ["lid.txt"] and "<<<<<<<" in (root / "lid.txt").read_text()
    assert repo.status()["unresolved_conflicts"]
    with pytest.raises(spruce.SpruceError):  # markers still there
        repo.resolve()
    (root / "lid.txt").write_text("A and B\n")
    assert repo.resolve()["resolved"] == ["lid.txt"]
    assert not repo.status()["unresolved_conflicts"]
    repo.finish("Lid B on top of A")
    repo.merge("b")
    repo.switch(detach=True)
    assert (root / "lid.txt").read_text() == "A and B\n"


def test_close_reopen_restore(local_repo):
    repo = local_repo
    root = Path(repo.root)
    repo.start("Try", name="t")
    (root / "x.txt").write_text("one\n")
    first = repo.commit()["commit"]
    (root / "x.txt").write_text("two\n")
    repo.commit()
    r = repo.restore(["x.txt"], source=first)
    assert r["source"] == first and (root / "x.txt").read_text() == "one\n"
    e1 = repo.journal_record("s", "tool", "three", worktree=root)
    (root / "x.txt").write_text("four\n")
    repo.journal_record("s", "tool", "four", worktree=root)
    back = repo.restore(step=e1["seq"], session="s")
    assert back["step"] == e1["seq"] and (root / "x.txt").read_text() == "one\n"
    assert repo.journal("s")[-1]["agent"] == "pytest"
    repo.commit()
    assert repo.close(["t"], reason="not needed")["ok"] and repo.branch("t")["status"] == "closed"
    assert repo.reopen("t")["ok"] and repo.branch("t")["status"] == "open"


def test_command_errors(local_repo):
    repo = local_repo
    with pytest.raises(ValueError):
        repo.start("x", on="a", from_step=1)
    with pytest.raises(spruce.SpruceError) as e:
        repo.desc("no branch here")
    assert e.value.kind == "usage", e.value.slug
    with pytest.raises(spruce.SpruceError) as e:
        repo.switch("no-such")
    assert e.value.code == 2


def test_journal_keep(local_repo):
    repo = local_repo
    first = repo.journal_record("versions", "version", "v1", data={"n": 1}, keep=True)
    later = repo.journal_record("versions", "version", "v2", data={"n": 2})
    assert first["keep"] and later["keep"]
    assert not repo.journal_record("other", "prompt", "hi").get("keep")  # absent when not kept


def test_restore_step_paths(local_repo):
    repo = local_repo
    root = Path(repo.root)
    repo.start("Models", name="m")
    (root / "lid").mkdir()
    (root / "jar").mkdir()
    (root / "lid" / "model.py").write_text("lid = 1\n")
    (root / "jar" / "model.py").write_text("jar = 1\n")
    v1 = repo.journal_record("models", "version", "v1", worktree=root)
    (root / "lid" / "model.py").write_text("lid = 2\n")
    (root / "lid" / "extra.py").write_text("x\n")
    (root / "jar" / "model.py").write_text("jar = 2\n")
    r = repo.restore_step("models", v1["seq"], paths=["lid"])
    assert r["paths"] == ["lid"]
    assert (root / "lid" / "model.py").read_text() == "lid = 1\n" and not (root / "lid" / "extra.py").exists()
    assert (root / "jar" / "model.py").read_text() == "jar = 2\n"
    r = repo.restore(step=r["undo_step"], session="models", paths=["lid"])
    assert (root / "lid" / "extra.py").exists() and r["paths"] == ["lid"]
    with pytest.raises(ValueError):
        repo.restore(["lid"], source="HEAD", step=1, session="models")


def land(repo, name):
    """Land a one-file task on main; return the commit."""
    repo.start(name, name=name)
    (Path(repo.root) / f"{name}.txt").write_text(name + "\n")
    repo.finish(f"Task {name}")
    return repo.merge(name)["commit"]


def test_marks(local_repo):
    repo = local_repo
    first = land(repo, "one")
    second = land(repo, "two")
    none = {"ok": True, "marks": [], "fetched_secs_ago": None}
    assert repo.mark_list() == {**none, "recommended_next_commands": ["spruce mark create <name>"]}

    c = repo.mark_create("prod", at="main~1", paths=["api", "web/"])
    assert c["ok"] and c["mark"]["target"] == first and c["mark"]["paths"] == ["api", "web"]
    assert c["mark"]["behind"] == 1 and c["mark"]["title"] == "Task one"
    assert repo.op_log()[0]["op"] == "mark create"
    assert repo.op_log()[0]["args"] == ["mark", "create", "--at", "main~1", "prod", "--paths", "api", "web/"]
    assert [m["name"] for m in repo.mark_list()["marks"]] == ["prod"]

    m = repo.mark_move("prod")
    assert (m["from"], m["to"], m["changed"]) == (first, second, True) and m["mark"]["behind"] == 0
    assert repo.mark_move("prod", "main")["changed"] is False

    p = repo.mark_pause("prod", reason="freeze")
    assert p["changed"] and p["mark"]["paused"] and p["mark"]["paused_reason"] == "freeze"
    assert repo.mark_pause("prod")["changed"] is False
    r = repo.mark_rollback("prod", first, reason="broke login")
    assert (r["from"], r["to"]) == (second, first)
    with pytest.raises(spruce.SpruceError) as e:
        repo.mark_move("prod")
    assert e.value.slug == "mark_paused" and e.value.kind == "conflict" and e.value.code == 5
    assert repo.mark_resume("prod")["changed"]
    lg = repo.mark_log("prod", "deployed to eu-1")
    assert lg["text"] == "deployed to eu-1" and lg["to"] == first

    s = repo.mark_show("prod")
    assert s["mark"]["name"] == "prod" and s["mark"]["target"] == first
    kinds = [(e["kind"], e["text"]) for e in s["events"]]
    assert kinds == [
        ("log", "deployed to eu-1"),
        ("resume", None),
        ("rollback", "broke login"),
        ("pause", "freeze"),
        ("move", None),
        ("create", None),
    ], kinds
    ops = [o["op"] for o in repo.op_log(limit=6)]
    assert ops == ["mark log", "mark resume", "mark rollback", "mark pause", "mark move", "mark create"], ops
    assert repo.op_log()[0]["args"] == ["mark", "log", "prod", "deployed to eu-1"]
    assert all(m["violations"] == [] for m in repo.verify()["marks"])

    d = repo.mark_delete("prod")
    assert d["deleted"] == "prod" and d["target"] == first and repo.mark_list()["marks"] == []
    repo.op_undo()
    assert repo.mark_show("prod")["mark"]["target"] == first


def test_mark_errors(local_repo):
    repo = local_repo
    first = land(repo, "one")
    land(repo, "two")
    repo.mark_create("prod", at=first)
    for call, slug, kind in [
        (lambda: repo.mark_create("prod"), "mark_exists", "usage"),
        (lambda: repo.mark_create("bad name"), "bad_mark_name", "usage"),
        (lambda: repo.mark_create("staging", at="nosuchrev"), "unknown_commit", "not_found"),
        (lambda: repo.mark_show("nope"), "unknown_mark", "not_found"),
        (lambda: repo.mark_rollback("prod", "main"), "not_backward", "conflict"),
        (lambda: repo.mark_log("prod", "  "), "no_text", "usage"),
    ]:
        with pytest.raises(spruce.SpruceError) as e:
            call()
        assert (e.value.slug, e.value.kind) == (slug, kind), e.value.message
    repo.mark_move("prod")
    with pytest.raises(spruce.SpruceError) as e:
        repo.mark_move("prod", first)
    assert e.value.slug == "not_forward" and e.value.data["requested"] == first
