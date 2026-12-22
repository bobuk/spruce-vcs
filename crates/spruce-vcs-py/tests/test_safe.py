"""Safe mode through the Python bindings.

Run (from the repository root): crates/spruce-vcs-py/run-tests.sh --debug crates/spruce-vcs-py/tests/test_safe.py
"""

import hashlib
import json
import os
import subprocess

import pytest

import spruce

SPRUCE = os.environ.get("SPRUCE_BIN", "spruce")
ID = {"name": "Py Test", "email": "py@example.com"}
# fake, and put together here: this file itself must pass a check
TOKEN = "ghp" + "_" + "Zt8Qw2" * 6
GIT_ENV = {
    "GIT_CONFIG_GLOBAL": "/dev/null",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "Py Test",
    "GIT_AUTHOR_EMAIL": "py@example.com",
    "GIT_COMMITTER_NAME": "Py Test",
    "GIT_COMMITTER_EMAIL": "py@example.com",
}


@pytest.fixture(autouse=True)
def isolated(tmp_path, monkeypatch):
    for k, v in {**GIT_ENV, "HOME": str(tmp_path)}.items():
        monkeypatch.setenv(k, v)
    monkeypatch.delenv("SPRUCE_SAFE", raising=False)


@pytest.fixture
def app(tmp_path):
    spruce.init(tmp_path / "app", create_remote=tmp_path / "remote.git", **ID)
    d = tmp_path / "app"
    spruce.Repo(d, **ID).start("Add things", name="t1")
    (d / ".git/spruce").mkdir(exist_ok=True)
    return d


def git(d, *args):
    return subprocess.run(["git", *args], cwd=d, check=True, capture_output=True, text=True).stdout


def state(d):
    """Every object there is (unreachable ones too) and every ref."""
    objects = git(d, "cat-file", "--batch-all-objects", "--unordered", "--batch-check=%(objectname)")
    return sorted(objects.split()), git(d, "for-each-ref")


def refused(call, *args, slug="safe_blocked", **kw):
    with pytest.raises(spruce.SpruceError) as e:
        call(*args, **kw)
    assert e.value.slug == slug, e.value.message
    said = "\n".join([str(e.value), e.value.message, repr(e.value.next), json.dumps(e.value.data)])
    assert TOKEN not in said and TOKEN[4:20] not in said
    return e.value


@pytest.mark.parametrize("how", ["argument", "environment", "project config", "personal config"])
def test_activation(app, monkeypatch, how):
    kw = {}
    if how == "argument":
        kw["safe"] = True
    elif how == "environment":
        monkeypatch.setenv("SPRUCE_SAFE", "1")
    elif how == "project config":
        with (app / ".spruce/config.toml").open("r+") as f:
            old = f.read()
            f.seek(0)
            f.write("safe = true\n" + old)
        (app / ".git/spruce/config.toml").write_text("safe = false\n")
    else:
        (app / ".git/spruce/config.toml").write_text("safe = true\n")
    repo = spruce.Repo(app, **ID, **kw)
    assert repo.safe is True
    (app / "a.txt").write_text("clean\n")
    (app / "b.txt").write_text(f"token = {TOKEN}\n")
    before = state(app)
    e = refused(repo.commit, no_verify=True)
    found = e.data["safe"]
    assert found["status"] == "findings" and e.code == 1
    assert [(f["path"], f["line"], f["rule"]) for f in found["findings"]] == [("b.txt", 1, "secret/github-token")]
    assert state(app) == before
    (app / "b.txt").write_text("token = os.environ['TOKEN']\n")
    assert repo.commit()["ok"] is True


def test_off_by_default(app):
    repo = spruce.Repo(app, **ID, safe=False)
    assert repo.safe is False
    (app / "b.txt").write_text(f"token = {TOKEN}\n")
    assert repo.commit()["ok"] is True


def test_init(tmp_path):
    d = tmp_path / "new"
    d.mkdir()
    (d / "id_rsa").write_text("x\n")
    e = refused(spruce.init, d, local_main=True, safe=True, **ID)
    assert e.data["safe"]["findings"][0]["rule"] == "path/secret-file"
    assert state(d)[0] == []
    (d / "id_rsa").unlink()
    assert spruce.init(d, local_main=True, safe=True, **ID)["ok"] is True


def test_records(app):
    repo = spruce.Repo(app, **ID, safe=True, journal_push="all")
    before = state(app)
    refused(repo.journal_record, "s1", "tool", "run", data={"input": {"command": f"login {TOKEN}"}})
    refused(repo.journal_record, "s1", "tool", "run", worktree=app, data={"note": TOKEN})
    refused(repo.desc, f"uses {TOKEN}")
    refused(repo.start, f"task {TOKEN}")
    refused(repo.close, ["t1"], reason=TOKEN)
    refused(repo.mark_create, "prod", paths=[TOKEN])
    assert state(app) == before
    assert repo.journal_record("s1", "tool", "run", data={"note": "clean"})["seq"] == 1
    # the journal of someone who does not use safe mode, then its publication with it
    off = spruce.Repo(app, **ID)
    (app / "b.txt").write_text(TOKEN + "\n")
    off.journal_record("s2", "tool", "a secret in the snapshot", worktree=app)
    remote = git(app, "ls-remote", "origin")
    refused(repo.journal_push)
    assert git(app, "ls-remote", "origin") == remote


def test_history_blocks_landing(app):
    off = spruce.Repo(app, **ID)
    (app / "b.txt").write_text(TOKEN + "\n")
    off.commit()
    (app / "b.txt").unlink()
    (app / "c.txt").write_text("clean\n")
    off.commit()
    repo = spruce.Repo(app, **ID, safe=True)
    remote = git(app, "ls-remote", "origin")
    for call in (repo.push, repo.finish):
        e = refused(call)
        assert e.data["safe"]["findings"][0]["revision"]
    assert git(app, "ls-remote", "origin") == remote


def test_check(app):
    repo = spruce.Repo(app, **ID)
    assert repo.safe_check()["status"] == "clean"
    (app / "b.txt").write_text(f"token = {TOKEN}\n")
    before = state(app)
    found = repo.safe_check()
    assert found["status"] == "findings" and found["findings"][0]["path"] == "b.txt"
    assert TOKEN not in json.dumps(found)
    assert repo.safe_check(history=True)["status"] == "clean"
    assert state(app) == before
    repo.commit()
    found = repo.safe_check(history=True)
    assert found["status"] == "findings" and found["findings"][0]["revision"] == git(app, "rev-parse", "HEAD").strip()


@pytest.mark.parametrize("mode", ["local", "remote"])
def test_journals_beside_the_project(app, mode):
    """`journal.mode`: a journal store of its own takes no more than the project's, and so does its repository."""
    journal = app.parent / "journal.git"
    git(app.parent, "init", "-q", "--bare", str(journal))

    def config(first=""):
        to = f'remote = "{journal}"\n' if mode == "remote" else ""
        text = f'{first}[journal]\nmode = "{mode}"\npush = "all"\n{to}'
        (app / ".git/spruce/config.toml").write_text(text)

    def kept():
        """Every step, object and snapshot index there is (not the marks of who writes)."""
        base = app / ".git/spruce"
        files = [p for top in base.glob("journal-*") for p in top.rglob("*") if p.is_file() and "writers" not in p.parts]
        return {p: p.read_bytes() for p in files + list(base.glob("snapshot-*"))}, state(journal)

    config()
    repo = spruce.Repo(app, safe=True, **ID)
    repo.journal_record("s1", "note", "clean", worktree=app)
    before = state(app), kept()
    (app / "c.txt").write_text(TOKEN)
    refused(repo.journal_record, "s1", "note", "a file", worktree=app)
    refused(repo.journal_record, "s1", "note", f"use {TOKEN}")
    refused(repo.journal_record, "s1", "tool", "x", data={"out": [TOKEN]})
    assert (state(app), kept()) == before
    (app / "c.txt").unlink()
    # recorded before there was a rule: the check finds it and says where, a push does not send it
    spruce.Repo(app, **ID).journal_record("s1", "note", "about zebra-7")
    config("safe = true\n[[safe_rules.contents]]\nid = 'codename'\npattern = 'zebra-\\d'\n")
    repo = spruce.Repo(app, **ID)
    [active] = [s["id"] for s in repo.journal_sources() if s["active"]]
    found = repo.safe_check(history=True)["findings"]
    assert {(f["source"], f["rule"]) for f in found} == {(active, "custom/codename")}
    if mode == "local":
        assert repo.journal_push()["pushed"] is False
        return
    sent = state(journal)
    e = refused(repo.journal_push)
    assert "zebra-7" not in str(e) + json.dumps(e.data) + json.dumps(repo.journal_sources())
    assert state(journal) == sent


def test_exception_and_bad_policy(app):
    text = f"token = {TOKEN}\n"
    (app / "b.txt").write_text(text)
    config = app / ".git/spruce/config.toml"
    config.write_text(
        "safe = true\n[[safe_exceptions]]\npath = 'b.txt'\nrule = 'secret/github-token'\n"
        f"sha256 = '{hashlib.sha256(text.encode()).hexdigest()}'\nreason = 'a fake'\n"
    )
    assert spruce.Repo(app, **ID).commit()["ok"] is True
    (app / "b.txt").write_text(text + "\n")
    refused(spruce.Repo(app, **ID).commit)
    config.write_text(f"safe = true\n[[safe_exceptions]]\npath = '{TOKEN}'\n")
    refused(spruce.Repo, app, slug="bad_safe_policy", **ID)


def test_child_processes_follow(app, monkeypatch):
    """An agent started by `spruce --safe agent run` that uses the bindings is in safe mode."""
    out = app.parent / "agent.json"
    agent = app.parent / "agent.py"
    agent.write_text(
        "import json, os, sys\n"
        f"json.dump({{'env': os.environ.get('SPRUCE_SAFE'), 'dir': os.getcwd()}}, open({str(out)!r}, 'w'))\n"
    )
    config = app / ".git/spruce/config.toml"
    config.write_text(f"[agent]\ncommand = ['python3', {str(agent)!r}]\n")
    subprocess.run([SPRUCE, "--safe", "agent", "run", "Mock work"], cwd=app, check=True, capture_output=True)
    ran = json.loads(out.read_text())
    assert ran["env"] == "1"
    monkeypatch.setenv("SPRUCE_SAFE", ran["env"])
    assert spruce.Repo(ran["dir"], **ID).safe is True
