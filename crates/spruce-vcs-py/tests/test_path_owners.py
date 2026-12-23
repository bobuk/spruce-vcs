"""Path owners (`.spruce/owners`) from Python: a refusal with what is missing, a landing once an owner approves.

Run (from the repository root): crates/spruce-vcs-py/run-tests.sh crates/spruce-vcs-py/tests/test_path_owners.py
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


def run(cwd, *args, program=SPRUCE):
    env = {**os.environ, **GIT_ENV}
    done = subprocess.run([program, *args], cwd=cwd, env=env, check=True, capture_output=True, text=True)
    return done.stdout.strip()


def refs(root):
    return run(root, "for-each-ref", "--format=%(refname) %(objectname)", program="git")


@pytest.fixture(params=[False, True], ids=["plain", "safe"])
def repo(request, tmp_path, monkeypatch):
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    run(tmp_path, "init", "app", "--local-main")
    repo = spruce.Repo(tmp_path / "app", name="Py Test", email="py@example.com", safe=request.param)
    task(repo, "rules", ".spruce/owners", "/pay/ ann@example.com\n")
    assert repo.merge("rules")["path_owners"] is None
    return repo


def task(repo, name, file, text="1\n", on=None):
    repo.start(f"Task {name}", name=name, on=on)
    path = Path(repo.root) / file
    path.parent.mkdir(exist_ok=True)
    path.write_text(text)
    repo.finish(f"Task {name}")


def approve(repo, name, who="Ann"):
    """`spruce review --approve` by someone else: git's variables for the author would win over the config."""
    env = {k: v for k, v in {**os.environ, **GIT_ENV}.items() if not k.startswith(("GIT_AUTHOR", "GIT_COMMITTER"))}
    email = f"{who.lower()}@example.com"
    env |= {"GIT_CONFIG_COUNT": "2", "GIT_CONFIG_KEY_0": "user.name", "GIT_CONFIG_VALUE_0": who}
    env |= {"GIT_CONFIG_KEY_1": "user.email", "GIT_CONFIG_VALUE_1": email}
    subprocess.run([SPRUCE, "review", name, "--approve"], cwd=repo.root, env=env, check=True, capture_output=True)


def refused(repo, **kw):
    before = refs(repo.root)
    with pytest.raises(spruce.SpruceError) as e:
        repo.merge(**kw)
    assert refs(repo.root) == before, "a refusal moves nothing"
    assert (e.value.kind, e.value.code) == ("merge_policy", 9)
    [b] = e.value.data["blockers"]
    assert b["kind"] == "missing_owner_approvals"
    return b


def test_refused_then_landed(repo):
    task(repo, "t1", "pay/a.txt")
    approve(repo, "t1", "Eve")
    for kw in ({}, {"dry_run": True}, {"override_reason": "now"}, {"stack": True}):
        b = refused(repo, branch="t1", **kw)
        [p] = b["path_owners"]["paths"]
        assert (p["path"], p["remaining"], p["possible_approvers"]) == ("pay/a.txt", 1, ["ann@example.com"])
        assert b["next"] == ["spruce review t1 --approve   # by an owner"]
        assert repo.status()["path_owners"] == b["path_owners"]
    approve(repo, "t1")
    before = refs(repo.root)
    assert repo.merge("t1", dry_run=True)["path_owners"]["satisfied"]
    assert refs(repo.root) == before, "a preview writes nothing"
    m = repo.merge("t1")
    assert m["path_owners"]["paths"][0]["approved_by"] == ["Ann <ann@example.com>"]
    assert repo.branch("t1")["status"] == "merged"
    assert repo.verify()["violations"] == 0


def test_stack_waits_for_the_owners_of_its_top(repo):
    task(repo, "p", "free.txt")
    task(repo, "c", "pay/a.txt", on="p")
    assert refused(repo, branch="c", stack=True)["branch"] == "c"
    assert refused(repo, branch="c", stack=True, override_reason="now")["branch"] == "c"
    assert repo.branch("p")["status"] == "open"
    approve(repo, "c")
    m = repo.merge("c", stack=True)
    assert m["merged"] == ["p", "c"]
    assert [len(x["path_owners"]["paths"]) for x in m["landings"]] == [0, 1]


def test_unusable_rules(repo):
    task(repo, "t1", ".spruce/owners", "\n/pay/ @org/team\n")
    with pytest.raises(spruce.SpruceError) as e:
        repo.merge("t1", override_reason="now")
    assert [b["kind"] for b in e.value.data["blockers"]] == ["invalid_owner_rules"]
    assert ".spruce/owners:2" in e.value.message


def test_stub_says_so():
    stub = (Path(__file__).parent.parent / "spruce.pyi").read_text()
    for word in (".spruce/owners", "path_owners", "missing_owner_approvals", "invalid_owner_rules"):
        assert word in stub, word
