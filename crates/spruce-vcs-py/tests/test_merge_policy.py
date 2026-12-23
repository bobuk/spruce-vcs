"""The merge policy from Python: what `Repo.merge` refuses, an override, stacks and the type hints.

Run (from the repository root): crates/spruce-vcs-py/run-tests.sh crates/spruce-vcs-py/tests/test_merge_policy.py
"""

import ast
import inspect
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


def run(cwd, *args, program=SPRUCE, who=None):
    env = {**os.environ, **GIT_ENV}
    if who:
        env |= {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "user.name", "GIT_CONFIG_VALUE_0": who}
    done = subprocess.run([program, *args], cwd=cwd, env=env, check=True, capture_output=True, text=True)
    return done.stdout.strip()


def refs(root):
    return run(root, "for-each-ref", "--format=%(refname) %(objectname)", program="git")


@pytest.fixture(params=[False, True], ids=["plain", "safe"])
def repo(request, tmp_path, monkeypatch):
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    run(tmp_path, "init", "app", "--local-main")
    return spruce.Repo(tmp_path / "app", name="Py Test", email="py@example.com", safe=request.param)


def task(repo, name, on=None):
    """A branch with one commit, not marked ready."""
    repo.start(f"Task {name}", name=name, on=on)
    (Path(repo.root) / f"{name}.txt").write_text("1\n")
    return repo.commit()["commit"]


def test_dry_runs_say_what_would_be_sent_and_change_nothing(tmp_path, monkeypatch):
    for k, v in GIT_ENV.items():
        monkeypatch.setenv(k, v)
    run(tmp_path, "init", "app", "--create-remote", str(tmp_path / "origin.git"))
    repo = spruce.Repo(tmp_path / "app", name="Py Test", email="py@example.com")
    head = task(repo, "t1")
    before = refs(repo.root)
    (to,) = repo.push(dry_run=True)["would_send"]["destinations"]
    assert [(b["ref"], b["to"]) for b in to["branches"]] == [("refs/heads/t1", head)]
    done = repo.finish("Done", dry_run=True)
    assert done["description"] == "Done" and done["would_commit"] is False
    assert refs(repo.root) == before
    assert repo.push()["pushed"]
    assert repo.push(dry_run=True)["would_send"]["destinations"] == []


def refused(repo, **kw):
    before = refs(repo.root)
    with pytest.raises(spruce.SpruceError) as e:
        repo.merge(**kw)
    assert refs(repo.root) == before, "a refusal moves nothing"
    return e.value


def test_refused_then_landed(repo):
    head = task(repo, "t1")
    for dry_run in (False, True):
        e = refused(repo, branch="t1", dry_run=dry_run)
        assert (e.kind, e.code, e.slug) == ("merge_policy", 9, "merge_policy")
        [b] = e.data["blockers"]
        assert (b["kind"], b["branch"], b["head"], b["ready_head"]) == ("not_ready", "t1", head, None)
        assert (b["approvals"], b["required_approvals"]) == (0, 0)
        assert b["next"] == ["spruce ready   # on t1"] and b["message"] in e.message
    run(repo.root, "review", "t1", "--request-changes", "-m", "no", who="Ann")
    repo.ready()
    assert [b["kind"] for b in refused(repo, branch="t1").data["blockers"]] == ["changes_requested"]
    run(repo.root, "review", "t1", "--approve", who="Ann")
    assert repo.merge("t1", dry_run=True)["policy_override"] is None
    m = repo.merge()  # the current branch
    assert m["merged"] == "t1" and m["was_ready"] and m["policy_override"] is None
    assert repo.branch("t1")["status"] == "merged"


def test_required_approvals(repo):
    config = Path(repo.root) / ".git/spruce/config.toml"
    kept = config.read_text() if config.exists() else ""
    config.write_text(kept + "\n[merge]\nrequired_approvals = 2\n")
    repo = spruce.Repo(repo.root, name="Py Test", email="py@example.com")
    task(repo, "t1")
    repo.finish("Task t1")
    for who, approvals in (("Ann", 0), ("Ann", 1), ("Bob", 1)):
        [b] = refused(repo, branch="t1").data["blockers"]
        assert (b["kind"], b["approvals"], b["required_approvals"]) == ("missing_approvals", approvals, 2)
        run(repo.root, "review", "t1", "--approve", who=who)
    assert repo.merge("t1")["merged"] == "t1"


def test_override(repo):
    task(repo, "t1")
    for bad in ("", "  ", "one\ntwo"):
        e = refused(repo, branch="t1", override_reason=bad)
        assert (e.slug, e.code) == ("bad_override", 2), bad
    want = {"reason": "hotfix", "bypassed": ["not_ready"]}
    before = refs(repo.root)
    assert repo.merge("t1", dry_run=True, override_reason="hotfix")["policy_override"] == want
    assert refs(repo.root) == before, "a preview writes nothing"
    assert repo.merge("t1", override_reason="hotfix")["policy_override"] == want
    assert repo.branch("t1")["policy_override"] == want
    assert repo.op_log()[0]["args"] == ["merge", "--override", "hotfix", "t1"]


def test_stack(repo):
    task(repo, "p")
    repo.ready()
    task(repo, "c", on="p")
    # there is no dry run of a stack: it must not land for real
    before = refs(repo.root)
    with pytest.raises(ValueError):
        repo.merge("c", stack=True, dry_run=True)
    with pytest.raises(ValueError):
        repo.merge("c", stack=True, dry_run=True, override_reason="now")
    assert refs(repo.root) == before
    [b] = refused(repo, branch="c", stack=True).data["blockers"]
    assert (b["kind"], b["branch"]) == ("not_ready", "c")
    assert repo.branch("p")["status"] == "open"
    m = repo.merge("c", stack=True, override_reason="release")
    assert m["merged"] == ["p", "c"]
    assert [x["policy_override"] and x["policy_override"]["reason"] for x in m["landings"]] == [None, "release"]
    assert "policy_override" not in repo.branch("p")
    assert repo.branch("c")["policy_override"]["bypassed"] == ["not_ready"]
    # with nothing in its way
    repo.switch(detach=True)
    task(repo, "q")
    repo.ready()
    task(repo, "d", on="q")
    repo.ready()
    assert repo.merge("d", stack=True)["merged"] == ["q", "d"]


def test_type_hints():
    stub = Path(__file__).parent.parent / "spruce.pyi"
    repo = next(n for n in ast.parse(stub.read_text()).body if isinstance(n, ast.ClassDef) and n.name == "Repo")
    merge = next(n for n in repo.body if isinstance(n, ast.FunctionDef) and n.name == "merge")
    hints = {a.arg: ast.unparse(a.annotation) for a in merge.args.args if a.annotation}
    assert hints == {
        "branch": "Optional[str]",
        "dry_run": "bool",
        "offline": "bool",
        "stack": "bool",
        "override_reason": "Optional[str]",
    }
    assert list(inspect.signature(spruce.Repo.merge).parameters) == ["self", *hints], "as the module has it"
    assert ast.unparse(merge.args.defaults[-1]) == "None"
